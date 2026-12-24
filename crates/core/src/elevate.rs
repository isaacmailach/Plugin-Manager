//! Runs operations, asking Windows for administrator rights only when they're needed.
//!
//! The app itself never runs as administrator. Instead it starts a second, hidden copy of
//! itself that does one list of jobs and exits. The list's fingerprint is part of the
//! command the user approves, so another program can't swap the list in between.

use crate::ops::{ErrorKind, Op, OpError, OpResult};
use crate::perms;
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Write;
use std::path::Path;

pub const HELPER_FLAG: &str = "--elevated-job";
const RESULT_FILE: &str = "result.json";

/// Runs every operation, in order, and returns one result for each.
pub fn run(ops: &[Op], work_dir: &Path) -> Vec<OpResult> {
    let elevated = perms::is_elevated();
    if elevated {
        perms::enable_admin_privileges();
    }
    let denied = || OpError::new(ErrorKind::AccessDenied, "This needs administrator rights.");
    let mut results: Vec<OpResult> = ops
        .iter()
        .map(|op| if op.always_needs_admin() && !elevated { Err(denied()) } else { op.execute() })
        .collect();

    let retry: Vec<usize> = (0..ops.len())
        .filter(|i| matches!(&results[*i], Err(e) if e.kind == ErrorKind::AccessDenied))
        .collect();
    if elevated || retry.is_empty() || !cfg!(windows) {
        return results;
    }
    let batch: Vec<Op> = retry.iter().map(|i| ops[*i].clone()).collect();
    let done = std::env::current_exe()
        .map_err(|e| OpError::new(ErrorKind::Other, format!("Couldn't find the app: {e}")))
        .and_then(|exe| run_as_admin(&batch, work_dir, &exe));
    match done {
        Ok(done) => {
            for (i, r) in retry.into_iter().zip(done) {
                results[i] = r;
            }
        }
        Err(e) => {
            for i in retry {
                results[i] = Err(e.clone());
            }
        }
    }
    results
}

fn fingerprint(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// `exe` is this app, passed in so that tests can point at the built program.
#[doc(hidden)]
pub fn run_as_admin(ops: &[Op], work_dir: &Path, exe: &Path) -> Result<Vec<OpResult>, OpError> {
    let fail = |what: &str, e: std::io::Error| OpError::new(ErrorKind::Other, format!("{what}: {e}"));
    fs::create_dir_all(work_dir).map_err(|e| fail("Couldn't prepare the job", e))?;
    let dir = tempfile::Builder::new()
        .prefix("job-")
        .tempdir_in(work_dir)
        .map_err(|e| fail("Couldn't prepare the job", e))?;
    let job = dir.path().join("job.json");
    let bytes = serde_json::to_vec(ops).map_err(|e| fail("Couldn't prepare the job", e.into()))?;
    fs::write(&job, &bytes).map_err(|e| fail("Couldn't prepare the job", e))?;

    launch(exe, &job, &fingerprint(&bytes))?;

    let text = fs::read(dir.path().join(RESULT_FILE))
        .map_err(|_| OpError::new(ErrorKind::Other, "The administrator step didn't finish. Rescan to see what changed."))?;
    let results: Vec<OpResult> =
        serde_json::from_slice(&text).map_err(|e| fail("Unexpected answer", e.into()))?;
    if results.len() != ops.len() {
        return Err(OpError::new(ErrorKind::Other, "The administrator step didn't finish."));
    }
    Ok(results)
}

/// The administrator copy's whole life. Returns the process exit code.
pub fn helper_main(job: &Path, expected: &str) -> i32 {
    let Ok(bytes) = fs::read(job) else { return 2 };
    if fingerprint(&bytes) != expected {
        return 3;
    }
    let Ok(ops) = serde_json::from_slice::<Vec<Op>>(&bytes) else { return 4 };
    perms::enable_admin_privileges();
    let results: Vec<OpResult> = ops.iter().map(Op::execute).collect();

    // `create_new` never follows or overwrites something already there.
    let written = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(job.with_file_name(RESULT_FILE))
        .and_then(|mut f| f.write_all(&serde_json::to_vec(&results)?));
    if written.is_ok() { 0 } else { 5 }
}

#[cfg(windows)]
fn launch(exe: &Path, job: &Path, fingerprint: &str) -> Result<(), OpError> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_CANCELLED, GetLastError};
    use windows_sys::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
    };
    use windows_sys::Win32::System::Threading::{INFINITE, WaitForSingleObject};
    use windows_sys::Win32::UI::Shell::{
        SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;

    let wide = |s: &std::ffi::OsStr| s.encode_wide().chain([0]).collect::<Vec<u16>>();
    let (verb, file) = (wide("runas".as_ref()), wide(exe.as_os_str()));
    let mut args = std::ffi::OsString::from(format!("{HELPER_FLAG} \""));
    args.push(job);
    args.push(format!("\" {fingerprint}"));
    let args = wide(&args);

    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        lpVerb: verb.as_ptr(),
        lpFile: file.as_ptr(),
        lpParameters: args.as_ptr(),
        nShow: SW_HIDE,
        ..Default::default()
    };
    unsafe {
        let com = CoInitializeEx(
            std::ptr::null(),
            (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32,
        );
        let ok = ShellExecuteExW(&mut info);
        let error = GetLastError();
        if com >= 0 {
            CoUninitialize();
        }
        if ok == 0 {
            return Err(if error == ERROR_CANCELLED {
                OpError::new(ErrorKind::Cancelled, "You declined the administrator prompt, so nothing was changed.")
            } else {
                OpError::new(
                    ErrorKind::Other,
                    format!("Windows couldn't start the administrator step: {}", std::io::Error::from_raw_os_error(error as i32)),
                )
            });
        }
        if !info.hProcess.is_null() {
            WaitForSingleObject(info.hProcess, INFINITE);
            CloseHandle(info.hProcess);
        }
    }
    Ok(())
}

#[cfg(not(windows))]
fn launch(_: &Path, _: &Path, _: &str) -> Result<(), OpError> {
    Err(OpError::new(ErrorKind::AccessDenied, "This needs administrator rights."))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::toggle;

    fn job(dir: &Path) -> (std::path::PathBuf, String, std::path::PathBuf) {
        let root = dir.join("VST3");
        let plugin = root.join("A.vst3");
        fs::create_dir_all(&root).unwrap();
        fs::write(&plugin, "x").unwrap();
        let bytes = serde_json::to_vec(&[toggle(&plugin, &root, true).unwrap()]).unwrap();
        let job = dir.join("job.json");
        fs::write(&job, &bytes).unwrap();
        (job, fingerprint(&bytes), plugin)
    }

    #[test]
    fn helper_does_the_job_and_reports_back() {
        let tmp = tempfile::tempdir().unwrap();
        let (job, print, plugin) = job(tmp.path());
        assert_eq!(helper_main(&job, &print), 0);
        assert!(!plugin.exists());
        let text = fs::read(tmp.path().join(RESULT_FILE)).unwrap();
        let results: Vec<OpResult> = serde_json::from_slice(&text).unwrap();
        results[0].as_ref().unwrap().execute().unwrap();
        assert!(plugin.exists());
    }

    #[test]
    fn helper_refuses_a_swapped_job() {
        let tmp = tempfile::tempdir().unwrap();
        let (job, _, plugin) = job(tmp.path());
        assert_eq!(helper_main(&job, &fingerprint(b"something else")), 3);
        assert!(plugin.exists());
    }
}
