//! Where disabled plugins go, and which folders the user may add.

use crate::format::Format;
use crate::model::PluginFolder;
use std::path::{Path, PathBuf};

const DISABLED_SUFFIX: &str = "_DISABLED";
/// Pro Tools' own folder for plugins it shouldn't load.
const AAX_UNUSED: &str = "Plug-Ins (Unused)";

/// `…/VST3` becomes `…/VST3_DISABLED`. It sits beside the real folder, so DAWs
/// don't look in it, and moving a plugin there is instant.
pub fn disabled_root(root: &Path) -> PathBuf {
    if root.ends_with("Avid/Audio/Plug-Ins") {
        return root.with_file_name(AAX_UNUSED);
    }
    let mut name = root.file_name().unwrap_or_default().to_os_string();
    name.push(DISABLED_SUFFIX);
    root.with_file_name(name)
}

/// False for Pro Tools' folder, which must stay even when it's empty.
pub fn may_remove(disabled_root: &Path) -> bool {
    disabled_root.file_name().is_none_or(|name| name != AAX_UNUSED)
}

/// Where a link to a folder leads, without the `\\?\` that Windows puts in front.
pub fn link_target(link: &Path) -> std::io::Result<PathBuf> {
    let real = link.canonicalize()?;
    let text = real.to_string_lossy();
    Ok(match text.strip_prefix(r"\\?\") {
        Some(rest) if cfg!(windows) => match rest.strip_prefix(r"UNC\") {
            Some(share) => format!(r"\\{share}").into(),
            None => rest.into(),
        },
        _ => real,
    })
}

/// Folders the user may not add: a drive root has no name to build a disabled folder
/// from, and a disabled folder would list its plugins twice.
/// Two formats may share a folder, because each only looks for its own files.
pub fn check_custom_folder(path: &Path, format: Format, existing: &[PluginFolder]) -> Result<(), String> {
    if !path.is_absolute() || path.file_name().is_none() {
        return Err("Choose a folder, not a whole drive.".into());
    }
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    if name.ends_with(DISABLED_SUFFIX) || name == AAX_UNUSED {
        return Err("That folder holds disabled plugins, so it is already included.".into());
    }
    if let Some(inside) = path.ancestors().find_map(Format::of) {
        return Err(format!("This is a {} plugin. Choose the folder that contains it.", inside.label()));
    }
    for f in existing.iter().filter(|f| f.format == format) {
        if path.starts_with(&f.path) || f.path.starts_with(path) {
            return Err(format!("That overlaps with {}, which the app already covers.", f.path.display()));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::FolderKind;

    #[test]
    fn disabled_folder_sits_beside_the_real_one() {
        assert_eq!(disabled_root(Path::new("/a/VST3")), Path::new("/a/VST3_DISABLED"));
        assert_eq!(disabled_root(Path::new("/home/me/.lv2")), Path::new("/home/me/.lv2_DISABLED"));
        let aax = Path::new("/x/Avid/Audio/Plug-Ins");
        assert_eq!(disabled_root(aax), Path::new("/x/Avid/Audio/Plug-Ins (Unused)"));
    }

    #[test]
    fn overlapping_folders_are_refused() {
        let base = std::env::temp_dir();
        let have =
            [PluginFolder { path: base.join("VST3"), kind: FolderKind::Shared, format: Format::Vst3 }];
        let check = |p: PathBuf| check_custom_folder(&p, Format::Vst3, &have);
        assert!(check(base.join("VST3").join("Vendor")).is_err());
        assert!(check(base.clone()).is_err());
        assert!(check(base.join("VST3_DISABLED")).is_err());
        assert!(check(base.join("Other").join("Synth.vst3")).is_err());
        assert!(check(base.join("Other")).is_ok());
        assert!(check_custom_folder(&base.join("VST3"), Format::Clap, &have).is_ok());
    }
}
