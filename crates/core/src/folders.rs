//! Standard VST3 folders for each system, and the matching "disabled" folders.

use crate::model::{FolderKind, PluginFolder};
use std::path::{Path, PathBuf};

const DISABLED_SUFFIX: &str = "_DISABLED";

/// Where Windows keeps 32-bit plugins. Most current DAWs can't use them, and many
/// installers add both kinds, so this folder is only scanned if the user asks.
pub fn folder_32bit() -> Option<PathBuf> {
    let common = std::env::var_os("CommonProgramFiles(x86)").filter(|_| cfg!(windows))?;
    Some(PathBuf::from(common).join("VST3"))
}

pub fn default_folders(include_32bit: bool) -> Vec<PluginFolder> {
    let mut out: Vec<PluginFolder> = Vec::new();
    let mut add = |path: PathBuf, kind| {
        if !out.iter().any(|f: &PluginFolder| f.path == path) {
            out.push(PluginFolder { path, kind });
        }
    };

    #[cfg(windows)]
    {
        let var = |name: &str| std::env::var_os(name).map(PathBuf::from);
        let common = var("CommonProgramW6432")
            .or_else(|| var("CommonProgramFiles"))
            .unwrap_or_else(|| PathBuf::from(r"C:\Program Files\Common Files"));
        add(common.join("VST3"), FolderKind::Shared);
        if let Some(x86) = folder_32bit().filter(|_| include_32bit) {
            add(x86, FolderKind::Shared);
        }
        if let Some(local) = var("LOCALAPPDATA") {
            add(local.join(r"Programs\Common\VST3"), FolderKind::PerUser);
        }
    }
    #[cfg(not(windows))]
    {
        let _ = include_32bit;
        let home = directories::BaseDirs::new().map(|b| b.home_dir().to_path_buf());
        #[cfg(target_os = "macos")]
        {
            add("/Library/Audio/Plug-Ins/VST3".into(), FolderKind::Shared);
            if let Some(home) = home {
                add(home.join("Library/Audio/Plug-Ins/VST3"), FolderKind::PerUser);
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            add("/usr/lib/vst3".into(), FolderKind::Shared);
            add("/usr/local/lib/vst3".into(), FolderKind::Shared);
            if let Some(home) = home {
                add(home.join(".vst3"), FolderKind::PerUser);
            }
        }
    }
    out
}

/// `…/VST3` becomes `…/VST3_DISABLED`. It sits beside the real folder, so DAWs
/// don't look in it, and moving a plugin there is instant.
pub fn disabled_root(root: &Path) -> PathBuf {
    let mut name = root.file_name().unwrap_or_default().to_os_string();
    name.push(DISABLED_SUFFIX);
    root.with_file_name(name)
}

/// Folders the user may not add: a drive root has no name to build a disabled folder
/// from, and a disabled folder would list its plugins twice.
pub fn check_custom_folder(path: &Path, existing: &[PluginFolder]) -> Result<(), String> {
    if !path.is_absolute() || path.file_name().is_none() {
        return Err("Choose a folder, not a whole drive.".into());
    }
    if path.file_name().unwrap_or_default().to_string_lossy().ends_with(DISABLED_SUFFIX) {
        return Err("That folder holds disabled plugins, so it's already included.".into());
    }
    for f in existing {
        if path.starts_with(&f.path) || f.path.starts_with(path) {
            return Err(format!("That overlaps with {}, which the app already covers.", f.path.display()));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_folder_sits_beside_the_real_one() {
        assert_eq!(disabled_root(Path::new("/a/VST3")), Path::new("/a/VST3_DISABLED"));
    }

    #[cfg(windows)]
    #[test]
    fn the_32bit_folder_is_optional() {
        let x86 = folder_32bit().unwrap();
        assert!(x86.to_string_lossy().contains("(x86)"));
        assert!(!default_folders(false).iter().any(|f| f.path == x86));
        assert!(default_folders(true).iter().any(|f| f.path == x86));
        assert!(!default_folders(false).is_empty());
    }

    #[test]
    fn overlapping_folders_are_refused() {
        let base = std::env::temp_dir();
        let have = [PluginFolder { path: base.join("VST3"), kind: FolderKind::Shared }];
        assert!(check_custom_folder(&base.join("VST3").join("Vendor"), &have).is_err());
        assert!(check_custom_folder(&base, &have).is_err());
        assert!(check_custom_folder(&base.join("VST3_DISABLED"), &have).is_err());
        assert!(check_custom_folder(&base.join("Other"), &have).is_ok());
    }
}
