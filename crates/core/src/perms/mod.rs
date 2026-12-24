//! Windows permission checks and repairs.
//!
//! The typical fault: an installer builds a plugin in a private temporary folder and
//! moves it into place, permissions and all. The plugin then works for one account only.
//! The repair clears its own permissions so it follows the VST3 folder's again.

pub mod rules;
#[cfg(windows)]
mod windows;

use crate::model::{FolderIssue, FolderKind, PermStatus};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The permissions one file or folder had before a repair.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AclBackup {
    pub path: PathBuf,
    /// Windows' own text format for permissions (SDDL).
    pub sddl: String,
}

#[cfg(windows)]
pub use windows::{
    enable_admin_privileges, is_elevated, repair_folder, repair_plugin, restore,
};

#[cfg(windows)]
pub fn check_plugin(path: &Path, root: &Path, kind: FolderKind) -> PermStatus {
    if kind == FolderKind::PerUser {
        return PermStatus::NotChecked;
    }
    // A private custom folder isn't meant for everyone, so its plugins aren't faulty.
    if kind == FolderKind::Custom && !windows::folder_is_shared(root) {
        return PermStatus::NotChecked;
    }
    windows::check_plugin(path)
}

#[cfg(windows)]
pub fn check_folder(path: &Path) -> Option<FolderIssue> {
    // Drives other than C: are normally writable by everyone, so only the standard
    // folders are held to this. Callers pass custom folders too; Windows' defaults differ.
    if !path.is_dir() || !windows::is_in_program_files(path) {
        return None;
    }
    windows::check_folder(path)
}

#[cfg(not(windows))]
pub fn check_plugin(_: &Path, _: &Path, _: FolderKind) -> PermStatus {
    PermStatus::NotChecked
}
#[cfg(not(windows))]
pub fn check_folder(_: &Path) -> Option<FolderIssue> {
    None
}
#[cfg(not(windows))]
pub fn is_elevated() -> bool {
    false
}
#[cfg(not(windows))]
pub fn enable_admin_privileges() {}

#[cfg(not(windows))]
mod other {
    use super::*;
    use crate::ops::{ErrorKind, OpError};

    fn no<T>() -> Result<T, OpError> {
        Err(OpError::new(ErrorKind::Other, "Permission repair is only available on Windows."))
    }
    pub fn repair_plugin(_: &Path) -> Result<Vec<AclBackup>, OpError> {
        no()
    }
    pub fn repair_folder(_: &Path) -> Result<Vec<AclBackup>, OpError> {
        no()
    }
    pub fn restore(_: &[AclBackup]) -> Result<(), OpError> {
        no()
    }
}
#[cfg(not(windows))]
pub use other::{repair_folder, repair_plugin, restore};
