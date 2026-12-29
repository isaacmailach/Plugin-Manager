//! Moves a plugin to the Recycle Bin (the Trash on Mac and Linux) and back.
//! Nothing is ever deleted for good: if it can't go to the bin, it stays where it is.

use crate::ops::{ErrorKind, OpError};
use std::fs;
use std::path::Path;

pub const NAME: &str = if cfg!(windows) { "Recycle Bin" } else { "Trash" };
/// Macs don't let an app look inside the Trash, so there it has to be done by hand.
pub const CAN_RESTORE: bool = !cfg!(target_os = "macos");

fn other(message: impl Into<String>) -> OpError {
    OpError::new(ErrorKind::Other, message)
}

pub(crate) fn remove(path: &Path) -> Result<(), OpError> {
    // The bin's own errors are vague. Renaming it and back shows whether it's in use or needs
    // an administrator, before anything really changes.
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".moving");
    let aside = path.with_file_name(name);
    if fs::symlink_metadata(&aside).is_ok() {
        return Err(other(format!("{} is in the way. Remove it first.", aside.display())));
    }
    let renamed = fs::rename(path, &aside).and_then(|()| fs::rename(&aside, path));
    if let Err(e) = renamed {
        let mut e = OpError::from_io(e, path);
        // As an administrator it would land in a Trash the user can't open.
        if cfg!(target_os = "macos") && e.kind == ErrorKind::AccessDenied {
            e = other("macOS does not let the app remove this copy. Move it to the Trash in Finder, then rescan.");
        }
        return Err(e);
    }

    #[allow(unused_mut)]
    let mut bin = trash::TrashContext::new();
    #[cfg(target_os = "macos")]
    {
        use trash::macos::{DeleteMethod, TrashContextExtMacos};
        bin.set_delete_method(DeleteMethod::NsFileManager);
    }
    bin.delete(path).map_err(|e| other(format!("The duplicate could not be moved to the {NAME}, so it was not removed. {e}")))
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn restore(path: &Path) -> Result<(), OpError> {
    use trash::os_limited::{list, restore_all};

    // Each account has its own bin, so an administrator may have better luck.
    let failed = |message: String| {
        let kind = if crate::perms::is_elevated() { ErrorKind::Other } else { ErrorKind::AccessDenied };
        OpError::new(kind, message)
    };
    let parent = path.parent().unwrap_or(path);
    fs::create_dir_all(parent).map_err(|e| OpError::from_io(e, parent))?;
    // The bin may spell the same folder in another way.
    let real = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let folder = real(parent);
    let item = list()
        .map_err(|e| failed(format!("The {NAME} could not be read. {e}")))?
        .into_iter()
        .filter(|i| {
            crate::ops::same_name(Path::new(&i.name), path)
                && (i.original_parent == parent || real(&i.original_parent) == folder)
        })
        .max_by_key(|i| i.time_deleted)
        .ok_or_else(|| failed(format!("The removed copy is no longer in the {NAME}, so this cannot be undone.")))?;
    restore_all([item]).map_err(|e| failed(format!("The removed copy could not be restored from the {NAME}. {e}")))
}

#[cfg(target_os = "macos")]
pub(crate) fn restore(_: &Path) -> Result<(), OpError> {
    Err(other("The removed copy is in the Trash. Open the Trash and drag it back to its folder."))
}

/// A temporary folder on the same drive as the user's own files, so its bin can be used.
#[cfg(test)]
pub(crate) fn test_folder() -> tempfile::TempDir {
    let home = directories::BaseDirs::new().unwrap().home_dir().to_path_buf();
    tempfile::Builder::new().prefix("plugin-manager-test").tempdir_in(home).unwrap()
}
