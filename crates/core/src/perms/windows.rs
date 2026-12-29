//! The Windows calls behind permission checks and repairs.

use super::AclBackup;
use super::rules::{self, Ace, Acl, Verdict};
use crate::model::{FolderIssue, PermStatus};
use crate::ops::{ErrorKind, OpError};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use walkdir::WalkDir;
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, ERROR_SUCCESS, GetLastError, HANDLE, INVALID_HANDLE_VALUE,
    LUID, LocalFree,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, ConvertStringSidToSidW,
    GetNamedSecurityInfoW, GetSecurityInfo, SDDL_REVISION_1, SE_FILE_OBJECT, SetNamedSecurityInfoW,
};
use windows_sys::Win32::Security::{
    ACE_HEADER, ACCESS_ALLOWED_ACE, ACL, AdjustTokenPrivileges, DACL_SECURITY_INFORMATION, GetAce,
    GetSecurityDescriptorControl, GetSecurityDescriptorDacl, GetTokenInformation,
    LUID_AND_ATTRIBUTES, LookupAccountSidW, LookupPrivilegeValueW,
    PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SE_DACL_PROTECTED,
    SE_PRIVILEGE_ENABLED, SetKernelObjectSecurity, TOKEN_ADJUST_PRIVILEGES, TOKEN_ELEVATION,
    TOKEN_PRIVILEGES, TOKEN_QUERY, TokenElevation, UNPROTECTED_DACL_SECURITY_INFORMATION,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE,
    FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, READ_CONTROL, WRITE_DAC,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

const ALLOW_TYPE: u8 = 0;
const DENY_TYPE: u8 = 1;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn wide_path(path: &Path) -> Vec<u16> {
    let mut w: Vec<u16> = path.as_os_str().encode_wide().collect();
    // Very long paths need this prefix, which only works on plain absolute ones.
    if w.len() > 240 && w.get(1) == Some(&(b':' as u16)) {
        w.splice(0..0, r"\\?\".encode_utf16());
    }
    w.push(0);
    w
}

/// Memory Windows allocated for us.
struct Local(*mut core::ffi::c_void);
impl Drop for Local {
    fn drop(&mut self) {
        unsafe { LocalFree(self.0 as _) };
    }
}

struct Handle(HANDLE);
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

fn win_error(code: u32, path: &Path) -> OpError {
    OpError::from_io(std::io::Error::from_raw_os_error(code as i32), path)
}

/// Opens a file just to read or change its permissions. For an administrator with
/// `enable_admin_privileges` this works even when the permissions shut them out.
fn open_for_permissions(path: &Path, access: u32) -> Result<Handle, u32> {
    let handle = unsafe {
        CreateFileW(
            wide_path(path).as_ptr(),
            access,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE { Err(unsafe { GetLastError() }) } else { Ok(Handle(handle)) }
}

struct Read {
    acl: Acl,
    /// Contains entry types this app does not understand and so must not rewrite.
    unusual: bool,
}

fn read_acl(path: &Path) -> Result<Read, u32> {
    let mut sd: PSECURITY_DESCRIPTOR = null_mut();
    let mut dacl: *mut ACL = null_mut();
    let mut code = unsafe {
        GetNamedSecurityInfoW(
            wide_path(path).as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            &mut dacl,
            null_mut(),
            &mut sd,
        )
    };
    if code == ERROR_ACCESS_DENIED {
        let handle = open_for_permissions(path, READ_CONTROL)?;
        code = unsafe {
            GetSecurityInfo(
                handle.0,
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                null_mut(),
                null_mut(),
                &mut dacl,
                null_mut(),
                &mut sd,
            )
        };
    }
    if code != ERROR_SUCCESS {
        return Err(code);
    }
    let _sd_memory = Local(sd as _);

    let (mut control, mut revision) = (0u16, 0u32);
    if unsafe { GetSecurityDescriptorControl(sd, &mut control, &mut revision) } == 0 {
        return Err(unsafe { GetLastError() });
    }
    let mut read = Read {
        acl: Acl { protected: control & SE_DACL_PROTECTED != 0, aces: Vec::new() },
        unusual: false,
    };
    if dacl.is_null() {
        // No list at all means no restrictions at all.
        read.unusual = true;
        read.acl.aces.push(Ace {
            allow: true,
            flags: rules::OBJECT_INHERIT | rules::CONTAINER_INHERIT,
            mask: 0x001F_01FF,
            sid: rules::EVERYONE.into(),
        });
        return Ok(read);
    }
    for i in 0..unsafe { (*dacl).AceCount } as u32 {
        let mut raw = null_mut();
        if unsafe { GetAce(dacl, i, &mut raw) } == 0 {
            return Err(unsafe { GetLastError() });
        }
        let header = unsafe { &*(raw as *const ACE_HEADER) };
        if header.AceType != ALLOW_TYPE && header.AceType != DENY_TYPE {
            read.unusual = true;
            continue;
        }
        // Allow and deny entries share the same layout.
        let ace = raw as *const ACCESS_ALLOWED_ACE;
        read.acl.aces.push(Ace {
            allow: header.AceType == ALLOW_TYPE,
            flags: header.AceFlags,
            mask: unsafe { (*ace).Mask },
            sid: unsafe { sid_text(&raw const (*ace).SidStart as *const u8) },
        });
    }
    Ok(read)
}

/// Formats a SID as `S-1-…`. The caller guarantees `sid` points at a valid SID.
unsafe fn sid_text(sid: *const u8) -> String {
    unsafe {
        let count = *sid.add(1) as usize;
        let authority = (2..8).fold(0u64, |acc, i| (acc << 8) | *sid.add(i) as u64);
        let mut s = format!("S-{}-{authority}", *sid);
        for i in 0..count {
            let part = (sid.add(8 + i * 4) as *const u32).read_unaligned();
            s.push_str(&format!("-{part}"));
        }
        s
    }
}

fn set_from_sddl(path: &Path, sddl: &str) -> Result<(), u32> {
    let mut sd: PSECURITY_DESCRIPTOR = null_mut();
    let ok = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            wide(sddl).as_ptr(),
            SDDL_REVISION_1,
            &mut sd,
            null_mut(),
        )
    };
    if ok == 0 {
        return Err(unsafe { GetLastError() });
    }
    let _sd_memory = Local(sd as _);
    let (mut present, mut defaulted, mut dacl) = (0, 0, null_mut());
    let ok = unsafe { GetSecurityDescriptorDacl(sd, &mut present, &mut dacl, &mut defaulted) };
    if ok == 0 || present == 0 || dacl.is_null() {
        // Applying a missing list would give everyone full access. Never do that.
        return Err(windows_sys::Win32::Foundation::ERROR_INVALID_ACL);
    }
    let inheritance = if sddl.starts_with("D:P") {
        PROTECTED_DACL_SECURITY_INFORMATION
    } else {
        UNPROTECTED_DACL_SECURITY_INFORMATION
    };
    let apply = || unsafe {
        SetNamedSecurityInfoW(
            wide_path(path).as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | inheritance,
            null_mut(),
            null_mut(),
            dacl,
            null(),
        )
    };
    let mut code = apply();
    if code == ERROR_ACCESS_DENIED && let_administrators_in(path).is_ok() {
        code = apply();
    }
    if code == ERROR_SUCCESS { Ok(()) } else { Err(code) }
}

/// Briefly gives administrators access to a file that shuts them out, so its real
/// permissions can be set straight afterwards.
fn let_administrators_in(path: &Path) -> Result<(), u32> {
    let handle = open_for_permissions(path, WRITE_DAC)?;
    let mut sd: PSECURITY_DESCRIPTOR = null_mut();
    unsafe {
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            wide("D:P(A;;FA;;;BA)").as_ptr(),
            SDDL_REVISION_1,
            &mut sd,
            null_mut(),
        ) == 0
        {
            return Err(GetLastError());
        }
        let _sd_memory = Local(sd as _);
        if SetKernelObjectSecurity(handle.0, DACL_SECURITY_INFORMATION, sd) == 0 {
            return Err(GetLastError());
        }
    }
    Ok(())
}

fn account_name(sid: &str) -> String {
    let mut psid: PSID = null_mut();
    if unsafe { ConvertStringSidToSidW(wide(sid).as_ptr(), &mut psid) } == 0 {
        return sid.into();
    }
    let _sid_memory = Local(psid as _);
    let (mut name, mut domain) = ([0u16; 256], [0u16; 256]);
    let (mut name_len, mut domain_len, mut kind) = (256u32, 256u32, 0);
    let ok = unsafe {
        LookupAccountSidW(
            null(),
            psid,
            name.as_mut_ptr(),
            &mut name_len,
            domain.as_mut_ptr(),
            &mut domain_len,
            &mut kind,
        )
    };
    if ok == 0 {
        return "a deleted account".into();
    }
    String::from_utf16_lossy(&name[..name_len as usize])
}

fn names(sids: impl IntoIterator<Item = String>) -> String {
    let mut all: Vec<String> = Vec::new();
    for name in sids.into_iter().map(|s| account_name(&s)) {
        if !all.contains(&name) {
            all.push(name);
        }
    }
    match all.as_slice() {
        [] => "nobody".into(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// The plugin and everything in it, outermost first. Links are left alone.
fn contents(path: &Path) -> Result<Vec<(PathBuf, bool)>, walkdir::Error> {
    let mut out = Vec::new();
    for entry in WalkDir::new(path) {
        let entry = entry?;
        if !entry.path_is_symlink() {
            let runs = entry.file_type().is_dir() || crate::format::Format::of(entry.path()).is_some();
            out.push((entry.into_path(), runs));
        }
    }
    Ok(out)
}

pub fn check_plugin(path: &Path) -> PermStatus {
    let unreadable = || PermStatus::Locked("This account is not allowed to open it, so some details are missing.".into());
    let Ok(items) = contents(path) else { return unreadable() };
    let mut custom = false;
    for (item, runs) in items {
        let Ok(read) = read_acl(&item) else { return unreadable() };
        match rules::judge(&read.acl, runs) {
            Verdict::Ok => {}
            Verdict::Custom => custom = true,
            Verdict::Locked => {
                let who = names(read.acl.aces.into_iter().filter(|a| a.allow).map(|a| a.sid));
                return PermStatus::Locked(format!("Only {who} can use it."));
            }
            Verdict::Denied => {
                let who = names(read.acl.aces.into_iter().filter(|a| !a.allow).map(|a| a.sid));
                return PermStatus::Locked(format!("Access is blocked for {who}."));
            }
        }
    }
    if custom { PermStatus::Custom } else { PermStatus::Ok }
}

pub fn folder_is_shared(path: &Path) -> bool {
    read_acl(path).is_ok_and(|r| !rules::judge_folder(&r.acl).blocks_users)
}

pub fn is_in_program_files(path: &Path) -> bool {
    ["ProgramW6432", "ProgramFiles", "ProgramFiles(x86)"]
        .iter()
        .filter_map(std::env::var_os)
        .any(|p| path.starts_with(PathBuf::from(p)))
}

pub fn check_folder(path: &Path) -> Option<FolderIssue> {
    let read = read_acl(path).ok()?;
    let v = rules::judge_folder(&read.acl);
    let mut summary = Vec::new();
    if !v.open_to.is_empty() {
        summary.push(format!(
            "{} can change or replace your plugins without approval from an administrator.",
            names(v.open_to)
        ));
    }
    if v.blocks_users {
        summary.push("Other accounts on this PC cannot use plugins in this folder.".to_string());
    }
    if summary.is_empty() {
        return None;
    }
    if v.from_parent {
        summary.push("This comes from the folder above it, so it cannot be repaired here.".into());
    }
    Some(FolderIssue {
        path: path.to_path_buf(),
        summary: summary.join(" "),
        fixable: !v.from_parent && !read.unusual,
    })
}

const UNUSUAL: &str = "It has unusual permissions that this app does not understand, so nothing was changed.";

/// Clears a plugin's own permissions so that it follows its folder's.
/// Either everything is repaired or everything is put back.
pub fn repair_plugin(path: &Path) -> Result<Vec<AclBackup>, OpError> {
    let items = contents(path).map_err(|e| {
        OpError::from_io(e.into_io_error().unwrap_or_else(|| std::io::Error::other("link loop")), path)
    })?;
    let mut backups = Vec::new();
    for (item, _) in &items {
        let read = read_acl(item).map_err(|c| win_error(c, item))?;
        if read.unusual {
            return Err(OpError::new(ErrorKind::Other, UNUSUAL));
        }
        backups.push(AclBackup { path: item.clone(), sddl: rules::to_sddl(&read.acl) });
    }
    let follow_folder = rules::to_sddl(&Acl::default());
    for (i, backup) in backups.iter().enumerate() {
        if let Err(code) = set_from_sddl(&backup.path, &follow_folder) {
            let _ = restore(&backups[..=i]);
            return Err(win_error(code, &backup.path));
        }
    }
    Ok(backups)
}

pub fn repair_folder(path: &Path) -> Result<Vec<AclBackup>, OpError> {
    let read = read_acl(path).map_err(|c| win_error(c, path))?;
    if read.unusual {
        return Err(OpError::new(ErrorKind::Other, UNUSUAL));
    }
    let backup = AclBackup { path: path.to_path_buf(), sddl: rules::to_sddl(&read.acl) };
    set_from_sddl(path, &rules::to_sddl(&rules::repaired_folder(&read.acl)))
        .map_err(|c| win_error(c, path))?;
    Ok(vec![backup])
}

/// Puts saved permissions back, outermost first. Tries every item before reporting.
pub fn restore(backups: &[AclBackup]) -> Result<(), OpError> {
    let mut first_error = None;
    for b in backups {
        if let Err(code) = set_from_sddl(&b.path, &b.sddl) {
            first_error.get_or_insert(win_error(code, &b.path));
        }
    }
    first_error.map_or(Ok(()), Err)
}

pub fn is_elevated() -> bool {
    let mut token: HANDLE = null_mut();
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return false;
    }
    let token = Handle(token);
    let mut info = TOKEN_ELEVATION { TokenIsElevated: 0 };
    let mut len = 0;
    let ok = unsafe {
        GetTokenInformation(
            token.0,
            TokenElevation,
            &raw mut info as _,
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut len,
        )
    };
    ok != 0 && info.TokenIsElevated != 0
}

/// Switches on rights administrators have but that Windows leaves off, so that files
/// which shut administrators out can still be repaired. Does nothing for normal accounts.
pub fn enable_admin_privileges() {
    let mut token: HANDLE = null_mut();
    let access = TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY;
    if unsafe { OpenProcessToken(GetCurrentProcess(), access, &mut token) } == 0 {
        return;
    }
    let token = Handle(token);
    for name in ["SeBackupPrivilege", "SeRestorePrivilege"] {
        let mut luid = LUID { LowPart: 0, HighPart: 0 };
        unsafe {
            if LookupPrivilegeValueW(null(), wide(name).as_ptr(), &mut luid) != 0 {
                let wanted = TOKEN_PRIVILEGES {
                    PrivilegeCount: 1,
                    Privileges: [LUID_AND_ATTRIBUTES { Luid: luid, Attributes: SE_PRIVILEGE_ENABLED }],
                };
                AdjustTokenPrivileges(token.0, 0, &wanted, 0, null_mut(), null_mut());
            }
        }
    }
}

/// These run on GitHub's Windows machines, against real files.
#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const SHARED: &str = "D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1200a9;;;BU)";
    /// What the UAD installer leaves behind, with the test account standing in for the user.
    const PRIVATE: &str = "D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FA;;;S-1-5-21-1-2-3-1001)";

    fn folder_with_plugin(folder: &str, plugin: &str) -> (tempfile::TempDir, PathBuf, PathBuf) {
        enable_admin_privileges();
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("VST3");
        let bundle = root.join("uaudio test.vst3");
        let bin = bundle.join(r"Contents\x86_64-win");
        fs::create_dir_all(&bin).unwrap();
        fs::write(bin.join("uaudio test.vst3"), "x").unwrap();
        fs::write(bundle.join(r"Contents\readme.txt"), "x").unwrap();
        set_from_sddl(&root, folder).unwrap();
        set_from_sddl(&bundle, plugin).unwrap();
        (tmp, root, bundle)
    }

    fn sddls(path: &Path) -> Vec<String> {
        contents(path)
            .unwrap()
            .iter()
            .map(|(p, _)| rules::to_sddl(&read_acl(p).unwrap().acl))
            .collect()
    }

    #[test]
    fn locked_plugin_is_found_repaired_and_undone() {
        let (_tmp, _root, plugin) = folder_with_plugin(SHARED, PRIVATE);
        let before = sddls(&plugin);
        let PermStatus::Locked(why) = check_plugin(&plugin) else { panic!("not noticed") };
        assert!(why.contains("SYSTEM") && why.contains("Administrators"), "{why}");

        let backup = repair_plugin(&plugin).unwrap();
        assert_eq!(check_plugin(&plugin), PermStatus::Ok);
        assert!(sddls(&plugin).iter().all(|s| s == "D:"), "{:?}", sddls(&plugin));

        restore(&backup).unwrap();
        assert_eq!(sddls(&plugin), before);
        assert!(check_plugin(&plugin).needs_repair());
    }

    #[test]
    fn plugin_that_shuts_out_administrators_can_be_repaired() {
        let (_tmp, _root, plugin) = folder_with_plugin(SHARED, "D:P(A;OICI;FA;;;SY)");
        let before = sddls(&plugin);
        let backup = repair_plugin(&plugin).unwrap();
        assert_eq!(check_plugin(&plugin), PermStatus::Ok);
        restore(&backup).unwrap();
        assert_eq!(sddls(&plugin), before);
        repair_plugin(&plugin).unwrap(); // so the temporary folder can be removed
    }

    #[test]
    fn locked_file_deep_inside_a_plugin_is_found() {
        let (_tmp, _root, plugin) = folder_with_plugin(SHARED, "D:");
        assert_eq!(check_plugin(&plugin), PermStatus::Ok);
        set_from_sddl(&plugin.join(r"Contents\x86_64-win\uaudio test.vst3"), PRIVATE).unwrap();
        assert!(check_plugin(&plugin).needs_repair());
        repair_plugin(&plugin).unwrap();
        assert_eq!(check_plugin(&plugin), PermStatus::Ok);
    }

    #[test]
    fn blocked_account_is_found_and_repaired() {
        let (_tmp, _root, plugin) =
            folder_with_plugin(SHARED, "D:(D;OICI;FR;;;S-1-5-21-1-2-3-1001)");
        assert!(check_plugin(&plugin).needs_repair());
        repair_plugin(&plugin).unwrap();
        assert_eq!(check_plugin(&plugin), PermStatus::Ok);
    }

    #[test]
    fn open_folder_is_closed_and_plugins_still_work() {
        let open = format!("{SHARED}(A;OICI;FA;;;WD)");
        let (_tmp, root, plugin) = folder_with_plugin(&open, "D:");
        let issue = check_folder(&root).expect("not noticed");
        assert!(issue.fixable && issue.summary.contains("Everyone"), "{}", issue.summary);

        let backup = repair_folder(&root).unwrap();
        assert_eq!(check_folder(&root), None);
        assert_eq!(check_plugin(&plugin), PermStatus::Ok);
        // The change must reach plugins already in the folder.
        assert!(read_acl(&plugin).unwrap().acl.aces.iter().all(|a| a.sid != rules::EVERYONE));

        restore(&backup).unwrap();
        assert_eq!(check_folder(&root), Some(issue));
    }

    #[test]
    fn real_program_files_folder_is_healthy_by_default() {
        let common = PathBuf::from(std::env::var_os("CommonProgramFiles").unwrap());
        assert!(is_in_program_files(&common));
        assert_eq!(check_folder(&common), None);
    }
}
