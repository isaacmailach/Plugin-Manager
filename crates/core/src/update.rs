//! Updates of this app: asks GitHub for the newest release, then downloads, checks and opens its
//! installer.
//!
//! The installer runs as administrator, so where it comes from isn't enough to trust it. It's only
//! opened if it's signed for its version with the key that belongs to `KEY`. This has nothing to do
//! with Windows code signing. `packaging/sign.sh` makes the signature.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;

/// The public half of the key that installers are signed with, in base64. The private half is a
/// secret in the repository's settings on GitHub.
const KEY: &str = "JbnukI5CI93FFUgxwoCmDjelaycrQ4cKdAbQcEFtgUs=";

const LATEST: &str = "https://api.github.com/repos/isaacmailach/Plugin-Manager/releases/latest";
const PAGE: &str = "https://github.com/isaacmailach/Plugin-Manager/releases/tag/v";

/// No installer comes near this. It's held in memory while it's checked.
const MOST: u64 = 300_000_000;

/// The installer has this from the moment it has been approved until it closes.
#[cfg(windows)]
const INSTALLER_MUTEX: &str = "PluginManagerSetup";

// These are for test builds, and are read while building.
fn key() -> &'static str {
    option_env!("UPDATE_KEY").unwrap_or(KEY)
}
fn latest_address() -> &'static str {
    option_env!("UPDATE_ADDRESS").unwrap_or(LATEST)
}

/// A newer version of the app.
#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: String,
    /// Without it, the user has to download the new version from its page.
    pub installer: Option<Installer>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Installer {
    address: String,
    signature: String,
}

impl Release {
    pub fn page(&self) -> String {
        format!("{PAGE}{}", self.version)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Progress {
    /// In percent.
    Downloading(u64),
    /// Windows asks whether the installer may run.
    Asking,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    /// The installer is open, and waits for this app to close.
    Open,
    /// The user said no to Windows, or closed the installer right away.
    Declined,
    Cancelled,
    /// In words for the user.
    Failed(&'static str),
}

/// Lets the user cancel an update until its installer is about to be opened.
#[derive(Default)]
pub struct Cancel(AtomicU8);

impl Cancel {
    const CANCELLED: u8 = 1;
    const OPENING: u8 = 2;

    fn move_to(&self, state: u8) -> bool {
        self.0.compare_exchange(0, state, Ordering::SeqCst, Ordering::SeqCst).is_ok()
    }
    /// Returns false if it's too late.
    pub fn cancel(&self) -> bool {
        self.move_to(Self::CANCELLED) || self.is_cancelled()
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst) == Self::CANCELLED
    }
}

/// The newest version, if it's newer than this one. Any problem counts as no news.
pub fn check() -> Option<Release> {
    let answer = agent(latest_address())
        .get(latest_address())
        .header("accept", "application/vnd.github+json")
        .call()
        .ok()?
        .body_mut()
        .with_config()
        .limit(5_000_000)
        .read_to_vec()
        .ok()?;
    newer(&serde_json::from_slice(&answer).ok()?, env!("CARGO_PKG_VERSION"), is_installed())
}

/// Whether this copy was installed on Windows, rather than being the portable one.
fn is_installed() -> bool {
    let beside = |exe: PathBuf| exe.with_file_name("unins000.exe").exists();
    cfg!(windows) && std::env::current_exe().is_ok_and(beside)
}

/// Reads GitHub's answer. `installs` is whether this copy can be updated by an installer. It then
/// needs to be there with its signature.
fn newer(release: &serde_json::Value, current: &str, installs: bool) -> Option<Release> {
    if release["draft"] == true || release["prerelease"] == true {
        return None;
    }
    let version = release["tag_name"].as_str()?.strip_prefix('v')?;
    if parts(version)? <= parts(current)? {
        return None;
    }
    let installer = if installs {
        let name = installer_name(version);
        let address = |name: &str| {
            let file = release["assets"].as_array()?.iter().find(|a| a["name"] == name)?;
            Some(file["browser_download_url"].as_str()?.to_string())
        };
        Some(Installer { address: address(&name)?, signature: address(&format!("{name}.sig"))? })
    } else {
        None
    };
    Some(Release { version: version.into(), installer })
}

fn installer_name(version: &str) -> String {
    format!("Plugin-Manager-{version}-Windows-Setup.exe")
}

fn parts(version: &str) -> Option<[u32; 3]> {
    let digits = |p: &str| p.bytes().all(|b| b.is_ascii_digit()).then(|| p.parse().ok())?;
    version.split('.').map(digits).collect::<Option<Vec<u32>>>()?.try_into().ok()
}

fn agent(address: &str) -> ureq::Agent {
    ureq::Agent::config_builder()
        .https_only(address.starts_with("https:"))
        .user_agent("Plugin-Manager")
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        .timeout_recv_body(Some(Duration::from_secs(3600)))
        .build()
        .into()
}

/// Downloads the installer into a folder of its own in `base`, checks it and opens it.
pub fn install(version: &str, from: &Installer, base: &Path, cancel: &Cancel, say: impl Fn(Progress)) -> Outcome {
    let mut last = None;
    let downloaded = download(from, cancel, |percent| {
        if last.replace(percent) != Some(percent) {
            say(Progress::Downloading(percent));
        }
    });
    if cancel.is_cancelled() {
        return Outcome::Cancelled;
    }
    let Ok((installer, signature)) = downloaded else {
        return Outcome::Failed("The download failed. Try again later.");
    };
    if !is_genuine(&installer, &signature, version, key()) {
        return Outcome::Failed("The installer could not be verified and was not opened.");
    }
    clean_up(base);
    let Ok((path, held)) = save(base, version, &installer) else {
        return Outcome::Failed("The installer could not be saved on this PC.");
    };
    // From here on it can't be cancelled, so nothing opens after the user has said no.
    if !cancel.move_to(Cancel::OPENING) {
        return Outcome::Cancelled;
    }
    say(Progress::Asking);
    match open(&path) {
        Ok(true) => {
            // Stays locked against changes until this app closes.
            std::mem::forget(held);
            Outcome::Open
        }
        Ok(false) => Outcome::Declined,
        Err(_) => Outcome::Failed("The installer could not be opened."),
    }
}

fn download(from: &Installer, cancel: &Cancel, mut say: impl FnMut(u64)) -> Result<(Vec<u8>, String), ureq::Error> {
    let agent = agent(&from.address);
    say(0);
    let signature = agent.get(&from.signature).call()?.body_mut().with_config().limit(1000).read_to_string()?;
    let mut answer = agent.get(&from.address).call()?;
    let size = answer.body().content_length().unwrap_or(0);
    let mut reader = answer.body_mut().with_config().limit(MOST).reader();
    let (mut file, mut block) = (Vec::new(), vec![0; 64 * 1024]);
    while !cancel.is_cancelled() {
        let n = reader.read(&mut block)?;
        if n == 0 {
            break;
        }
        file.extend_from_slice(&block[..n]);
        say((file.len() as u64 * 100).checked_div(size).unwrap_or(0).min(100));
    }
    Ok((file, signature))
}

/// Whether the file was signed for this version with the private half of `key`.
fn is_genuine(file: &[u8], signature: &str, version: &str, key: &str) -> bool {
    let (Ok(signature), Ok(key)) = (STANDARD.decode(signature.trim()), STANDARD.decode(key)) else { return false };
    let digest: String = Sha256::digest(file).iter().map(|b| format!("{b:02x}")).collect();
    let message = format!("Plugin Manager update\n{version}\n{digest}\n");
    aws_lc_rs::signature::UnparsedPublicKey::new(&aws_lc_rs::signature::ED25519, key).verify(message.as_bytes(), &signature).is_ok()
}

/// Removes what earlier updates left behind, except for an installer that's still open.
pub fn clean_up(base: &Path) {
    for old in std::fs::read_dir(base).into_iter().flatten().flatten() {
        let _ = std::fs::remove_dir_all(old.path());
    }
}

/// Writes the installer to a new folder, because Windows programs also load libraries that lie
/// beside them. Nobody can change it while the second result is there.
fn save(base: &Path, version: &str, installer: &[u8]) -> std::io::Result<(PathBuf, std::fs::File)> {
    std::fs::create_dir_all(base)?;
    let folder = tempfile::Builder::new().prefix("update-").tempdir_in(base)?.keep();
    let path = folder.join(installer_name(version));
    let mut file = std::fs::File::create_new(&path)?;
    file.write_all(installer)?;
    file.sync_all()?;
    drop(file);
    // It can't be opened while this app could still write to it. So check that it's still the same.
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    std::os::windows::fs::OpenOptionsExt::share_mode(&mut options, 1); // others can only read it
    let mut held = options.open(&path)?;
    let mut now = Vec::with_capacity(installer.len());
    held.read_to_end(&mut now)?;
    if now != installer {
        return Err(std::io::Error::other("the file was changed"));
    }
    Ok((path, held))
}

/// Starts the installer and waits until the user has answered Windows. Returns whether it's open.
///
/// It isn't started as administrator, but asks for that itself. That way it knows the user's own
/// account, and can open the new version without administrator rights at the end. The first copy
/// stays for as long as the approved one runs, and leaves if there's none.
#[cfg(windows)]
fn open(installer: &Path) -> std::io::Result<bool> {
    let mut asking = std::process::Command::new(installer).spawn()?;
    loop {
        if installer_is_open() {
            return Ok(true);
        }
        if asking.try_wait()?.is_some() {
            return Ok(false);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[cfg(windows)]
fn installer_is_open() -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ACCESS_DENIED, GetLastError};
    use windows_sys::Win32::System::Threading::{OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE};
    let name: Vec<u16> = INSTALLER_MUTEX.encode_utf16().chain([0]).collect();
    unsafe {
        let mutex = OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, 0, name.as_ptr());
        if mutex.is_null() {
            return GetLastError() == ERROR_ACCESS_DENIED; // there, but only for administrators
        }
        CloseHandle(mutex);
        true
    }
}

#[cfg(not(windows))]
fn open(_: &Path) -> std::io::Result<bool> {
    Err(std::io::ErrorKind::Unsupported.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use aws_lc_rs::signature::{Ed25519KeyPair, KeyPair};
    use serde_json::json;
    use std::net::TcpListener;

    fn release(tag: &str, files: &[&str]) -> serde_json::Value {
        let files: Vec<_> =
            files.iter().map(|f| json!({ "name": f, "browser_download_url": format!("https://x/{f}") })).collect();
        json!({ "tag_name": tag, "draft": false, "prerelease": false, "assets": files })
    }

    #[test]
    fn offers_only_newer_finished_releases() {
        let version = |tag| newer(&release(tag, &[]), "1.0.9", false).map(|r| r.version);
        assert_eq!(version("v1.0.10").as_deref(), Some("1.0.10"));
        assert_eq!(version("v2.0.0").as_deref(), Some("2.0.0"));
        for not in ["v1.0.9", "v1.0.8", "v0.9.99", "1.1.0", "v1.1", "v1.1.0.1", "v1.1.0-beta", "v1.+1.0", "v1..0", ""] {
            assert_eq!(version(not), None, "{not}");
        }
        for kind in ["draft", "prerelease"] {
            let mut r = release("v2.0.0", &[]);
            r[kind] = true.into();
            assert_eq!(newer(&r, "1.0.9", false), None, "{kind}");
        }
        assert_eq!(newer(&json!({ "message": "API rate limit exceeded" }), "1.0.9", false), None);
    }

    #[test]
    fn an_installer_needs_its_signature() {
        let (setup, sig) = ("Plugin-Manager-1.1.0-Windows-Setup.exe", "Plugin-Manager-1.1.0-Windows-Setup.exe.sig");
        let found = newer(&release("v1.1.0", &["Other.zip", sig, setup]), "1.0.9", true).unwrap().installer.unwrap();
        assert_eq!((found.address, found.signature), (format!("https://x/{setup}"), format!("https://x/{sig}")));
        assert_eq!(newer(&release("v1.1.0", &[setup]), "1.0.9", true), None);
        assert_eq!(newer(&release("v1.2.0", &[setup, sig]), "1.0.9", true), None, "for another version");
        assert!(newer(&release("v1.1.0", &[setup]), "1.0.9", false).unwrap().installer.is_none());
    }

    fn sign(pair: &Ed25519KeyPair, version: &str, file: &[u8]) -> String {
        let digest: String = Sha256::digest(file).iter().map(|b| format!("{b:02x}")).collect();
        STANDARD.encode(pair.sign(format!("Plugin Manager update\n{version}\n{digest}\n").as_bytes()))
    }

    #[test]
    fn the_public_key_is_usable() {
        assert_eq!(STANDARD.decode(KEY).unwrap().len(), 32);
    }

    #[test]
    fn trusts_only_what_is_signed_for_this_version() {
        let pair = Ed25519KeyPair::from_seed_unchecked(&[7; 32]).unwrap();
        let other = Ed25519KeyPair::from_seed_unchecked(&[8; 32]).unwrap();
        let key = STANDARD.encode(pair.public_key());
        let good = b"the installer";
        let signature = sign(&pair, "1.0.8", good);
        assert!(is_genuine(good, &format!("{signature}\n"), "1.0.8", &key));
        assert!(!is_genuine(good, &signature, "1.0.9", &key), "an old one under a newer number");
        assert!(!is_genuine(b"another installer", &signature, "1.0.8", &key));
        assert!(!is_genuine(good, &sign(&other, "1.0.8", good), "1.0.8", &key));
        for bad in ["", "AAAA", "not base64"] {
            assert!(!is_genuine(good, bad, "1.0.8", &key));
            assert!(!is_genuine(good, &signature, "1.0.8", bad));
        }
    }

    /// Answers one request after another, each with the next of these.
    fn serve(answers: Vec<(&'static str, Vec<u8>)>) -> Installer {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/file", server.local_addr().unwrap());
        std::thread::spawn(move || {
            for (status, body) in answers {
                let (mut to, _) = server.accept().unwrap();
                let _ = to.read(&mut [0; 4096]);
                let head = format!("HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n", body.len());
                let _ = to.write_all(head.as_bytes()).and_then(|_| to.write_all(&body));
            }
        });
        Installer { address: address.clone(), signature: address }
    }

    #[test]
    fn a_bad_download_is_never_saved() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().join("update");
        let run = |from: &Installer, cancel: &Cancel| install("1.0.8", from, &base, cancel, |_| {});
        let failed = Outcome::Failed("The download failed. Try again later.");
        assert_eq!(run(&serve(vec![("404 Not Found", vec![])]), &Cancel::default()), failed);
        assert_eq!(run(&serve(vec![("200 OK", b"AAAA".into()), ("500 No", vec![])]), &Cancel::default()), failed);
        let gone = Installer { address: "http://127.0.0.1:1/".into(), signature: "http://127.0.0.1:1/".into() };
        assert_eq!(run(&gone, &Cancel::default()), failed);
        let unsigned = serve(vec![("200 OK", b"AAAA".into()), ("200 OK", vec![1; 200_000])]);
        let refused = Outcome::Failed("The installer could not be verified and was not opened.");
        assert_eq!(run(&unsigned, &Cancel::default()), refused);
        let cancel = Cancel::default();
        assert!(cancel.cancel());
        let any = serve(vec![("200 OK", b"AAAA".into()), ("200 OK", vec![1; 200_000])]);
        assert_eq!(run(&any, &cancel), Outcome::Cancelled);
        assert!(!base.exists());
    }

    #[test]
    fn each_installer_gets_a_new_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let (one, _held) = save(tmp.path(), "1.0.8", b"one").unwrap();
        let (two, _held) = save(tmp.path(), "1.0.8", b"two").unwrap();
        assert_ne!(one.parent(), two.parent());
        assert_eq!(std::fs::read(&one).unwrap(), b"one");
        drop(_held);
        clean_up(tmp.path());
        assert!(!two.exists());
    }

    #[test]
    fn it_cannot_be_cancelled_once_it_opens() {
        let cancel = Cancel::default();
        assert!(cancel.move_to(Cancel::OPENING));
        assert!(!cancel.cancel());
    }
}
