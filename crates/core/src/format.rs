//! The plugin formats the app knows: what they're called, how to recognise them, and
//! where each system keeps them. VST2 is deliberately not here.

use crate::model::{FolderKind, PluginFolder};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Format {
    Vst3,
    Clap,
    /// Apple's Audio Units.
    Au,
    Aax,
    Lv2,
}

impl Format {
    pub const ALL: [Format; 5] = [Format::Vst3, Format::Clap, Format::Au, Format::Aax, Format::Lv2];

    /// The formats that exist on this system.
    pub fn available() -> Vec<Format> {
        let here = |f: &Format| match f {
            Format::Vst3 | Format::Clap | Format::Lv2 => true,
            Format::Au => cfg!(target_os = "macos"),
            Format::Aax => cfg!(any(windows, target_os = "macos")),
        };
        Self::ALL.into_iter().filter(here).collect()
    }

    pub fn label(self) -> &'static str {
        match self {
            Format::Vst3 => "VST3",
            Format::Clap => "CLAP",
            Format::Au => "Audio Units",
            Format::Aax => "AAX",
            Format::Lv2 => "LV2",
        }
    }

    pub fn short_label(self) -> &'static str {
        if self == Format::Au { "AU" } else { self.label() }
    }

    pub fn about(self) -> &'static str {
        match self {
            Format::Vst3 => "The most common format, used by nearly every DAW",
            Format::Clap => "An open format for Bitwig, Reaper and FL Studio",
            Format::Au => "The Apple format, used by most Mac DAWs",
            Format::Aax => "Only used by Pro Tools",
            Format::Lv2 => "An open format, mostly used on Linux",
        }
    }

    fn extension(self) -> &'static str {
        match self {
            Format::Vst3 => "vst3",
            Format::Clap => "clap",
            Format::Au => "component",
            Format::Aax => "aaxplugin",
            Format::Lv2 => "lv2",
        }
    }

    /// The format of a plugin file or bundle, going by its name.
    pub fn of(path: &Path) -> Option<Format> {
        let ext = path.extension()?;
        Self::ALL.into_iter().find(|f| ext.eq_ignore_ascii_case(f.extension()))
    }

    pub fn default_folders(self, include_32bit: bool) -> Vec<PluginFolder> {
        let mut out: Vec<PluginFolder> = Vec::new();
        let mut add = |path: PathBuf, kind| {
            if !out.iter().any(|f: &PluginFolder| f.path == path) {
                out.push(PluginFolder { path, kind, format: self });
            }
        };

        #[cfg(windows)]
        {
            let var = |name: &str| std::env::var_os(name).map(PathBuf::from);
            let common = var("CommonProgramW6432")
                .or_else(|| var("CommonProgramFiles"))
                .unwrap_or_else(|| PathBuf::from(r"C:\Program Files\Common Files"));
            let inside = match self {
                Format::Vst3 => "VST3",
                Format::Clap => "CLAP",
                Format::Aax => r"Avid\Audio\Plug-Ins",
                Format::Lv2 => "LV2",
                Format::Au => return out,
            };
            add(common.join(inside), FolderKind::Shared);
            if let Some(x86) = common_32bit().filter(|_| include_32bit && self != Format::Lv2) {
                add(x86.join(inside), FolderKind::Shared);
            }
            match self {
                Format::Vst3 | Format::Clap => {
                    if let Some(local) = var("LOCALAPPDATA") {
                        add(local.join(r"Programs\Common").join(inside), FolderKind::PerUser);
                    }
                }
                Format::Lv2 => {
                    if let Some(roaming) = var("APPDATA") {
                        add(roaming.join("LV2"), FolderKind::PerUser);
                    }
                }
                Format::Aax | Format::Au => {}
            }
        }
        #[cfg(not(windows))]
        {
            let _ = include_32bit;
            let home = directories::BaseDirs::new().map(|b| b.home_dir().to_path_buf());
            #[cfg(target_os = "macos")]
            {
                if self == Format::Aax {
                    add("/Library/Application Support/Avid/Audio/Plug-Ins".into(), FolderKind::Shared);
                    return out;
                }
                let inside = match self {
                    Format::Vst3 => "VST3",
                    Format::Clap => "CLAP",
                    Format::Lv2 => "LV2",
                    Format::Au | Format::Aax => "Components",
                };
                add(Path::new("/Library/Audio/Plug-Ins").join(inside), FolderKind::Shared);
                if let Some(home) = home {
                    add(home.join("Library/Audio/Plug-Ins").join(inside), FolderKind::PerUser);
                }
            }
            #[cfg(not(target_os = "macos"))]
            {
                let name = match self {
                    Format::Vst3 | Format::Clap | Format::Lv2 => self.extension(),
                    Format::Au | Format::Aax => return out,
                };
                add(Path::new("/usr/lib").join(name), FolderKind::Shared);
                add(Path::new("/usr/local/lib").join(name), FolderKind::Shared);
                if let Some(home) = home {
                    add(home.join(format!(".{name}")), FolderKind::PerUser);
                }
            }
        }
        out
    }
}

/// Where Windows keeps files shared by 32-bit programs. Most current DAWs can't use 32-bit
/// plugins, and many installers add both kinds, so it's only scanned if the user asks.
fn common_32bit() -> Option<&'static Path> {
    // Kept, because the list asks for every plugin each time it's sorted.
    static FOLDER: LazyLock<Option<PathBuf>> =
        LazyLock::new(|| std::env::var_os("CommonProgramFiles(x86)").filter(|_| cfg!(windows)).map(PathBuf::from));
    FOLDER.as_deref()
}

pub fn is_32bit_folder(root: &Path) -> bool {
    common_32bit().is_some_and(|c| root.starts_with(c))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_are_known_by_extension() {
        assert_eq!(Format::of(Path::new("/a/B.VST3")), Some(Format::Vst3));
        assert_eq!(Format::of(Path::new("/a/B.aaxplugin")), Some(Format::Aax));
        assert_eq!(Format::of(Path::new("/a/B.component")), Some(Format::Au));
        assert_eq!(Format::of(Path::new("/a/B.dll")), None, "VST2 isn't supported");
        assert_eq!(Format::of(Path::new("/a/B")), None);
    }

    #[test]
    fn every_available_format_has_its_own_folders() {
        let mut seen = Vec::new();
        for f in Format::available() {
            let folders = f.default_folders(true);
            assert!(!folders.is_empty(), "{f:?}");
            for folder in folders {
                assert_eq!(folder.format, f);
                assert!(!seen.contains(&folder.path), "{:?} is used twice", folder.path);
                seen.push(folder.path);
            }
        }
    }

    #[cfg(windows)]
    #[test]
    fn the_32bit_folders_are_optional() {
        for f in [Format::Vst3, Format::Aax] {
            let has = |on| f.default_folders(on).iter().any(|p| is_32bit_folder(&p.path));
            assert!(!has(false) && has(true), "{f:?}");
        }
    }
}
