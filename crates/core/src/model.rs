use crate::format::Format;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FolderKind {
    /// Used by every account on the computer.
    Shared,
    /// Belongs to one account, so other people are not expected to have access.
    PerUser,
    /// Added by the user.
    Custom,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginFolder {
    pub path: PathBuf,
    pub kind: FolderKind,
    pub format: Format,
}

/// Where a piece of metadata came from, so the app can be honest about it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Source {
    /// `moduleinfo.json`, written by the manufacturer for exactly this purpose.
    ModuleInfo,
    /// The description every LV2 plugin and most Audio Units come with.
    Description,
    /// Windows version details or a Mac `Info.plist`.
    FileDetails,
    /// Another information file that came with the plugin.
    Manifest,
    /// Who signed the plugin.
    Signature,
    /// Whoever its copyright notice names.
    Copyright,
    /// The folder it was installed in, when that matches a known manufacturer.
    Folder,
    /// Text found inside the plugin file. Usually right, but not guaranteed.
    FileText,
}

impl Source {
    pub fn label(self) -> &'static str {
        match self {
            Source::ModuleInfo => "from the plugin's module info",
            Source::Description => "from the plugin's own description",
            Source::FileDetails => "from the file's details",
            Source::Manifest => "from the plugin's own files",
            Source::Signature => "from its digital signature",
            Source::Copyright => "from its copyright notice",
            Source::Folder => "from the folder it's in",
            Source::FileText => "found in the plugin file",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Field {
    pub value: String,
    pub source: Source,
}

impl Field {
    pub fn new(value: impl Into<String>, source: Source) -> Option<Field> {
        let value = value.into().trim().to_string();
        (!value.is_empty()).then_some(Field { value, source })
    }
}

/// The value they all share. For a group of plugins, only that describes the whole group.
pub fn agreed(values: impl IntoIterator<Item = String>, source: Source) -> Option<Field> {
    let all: BTreeSet<String> = values.into_iter().collect();
    if all.len() == 1 { Field::new(all.into_iter().next()?, source) } else { None }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Metadata {
    /// A display name, when the plugin gives a trustworthy one.
    pub name: Option<Field>,
    pub vendor: Option<Field>,
    pub version: Option<Field>,
    /// Raw VST3 sub-categories, such as `Fx|Dynamics`.
    pub category: Option<Field>,
    pub sdk_version: Option<Field>,
    /// Names of the plugins inside this file when there is more than one.
    pub contains: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PermStatus {
    /// Every account can read and run it, and it follows its folder's permissions.
    Ok,
    /// Other accounts can't use it.
    Locked(String),
    /// Every account can use it, but it doesn't follow its folder's permissions.
    Custom,
    /// Not applicable: not Windows, or a folder that belongs to one account.
    NotChecked,
}

impl PermStatus {
    pub fn needs_repair(&self) -> bool {
        matches!(self, PermStatus::Locked(_))
    }
}

#[derive(Clone, Debug)]
pub struct Plugin {
    pub path: PathBuf,
    pub format: Format,
    /// The folder it belongs to when enabled, even if it is disabled now.
    pub root: PathBuf,
    pub folder_kind: FolderKind,
    pub enabled: bool,
    pub meta: Metadata,
    pub perm: PermStatus,
}

impl Plugin {
    pub fn file_name(&self) -> String {
        self.path.file_name().unwrap_or_default().to_string_lossy().into_owned()
    }

    pub fn name(&self) -> String {
        match &self.meta.name {
            Some(f) => f.value.clone(),
            None => self.path.file_stem().unwrap_or_default().to_string_lossy().into_owned(),
        }
    }
}

/// Something wrong with a plugin folder itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FolderIssue {
    pub path: PathBuf,
    pub summary: String,
    /// False when the cause is a parent folder, which the app leaves alone.
    pub fixable: bool,
}

/// Turns raw sub-categories into something readable.
pub fn pretty_category(raw: &str) -> String {
    const HIDDEN: [&str; 9] = [
        "Mono", "Stereo", "Surround", "Ambisonics", "OnlyRT", "OnlyOfflineProcess",
        "NoOfflineProcess", "OnlyARA", "Up-Downmix",
    ];
    let mut parts: Vec<&str> = Vec::new();
    for part in raw.split('|').map(str::trim) {
        if !part.is_empty() && !HIDDEN.contains(&part) && !parts.contains(&part) {
            parts.push(part);
        }
    }
    if parts.len() > 1 {
        parts.retain(|p| *p != "Fx");
    }
    if parts == ["Fx"] {
        return "Effect".into();
    }
    parts.join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn categories_are_readable() {
        assert_eq!(pretty_category("Fx|Dynamics"), "Dynamics");
        assert_eq!(pretty_category("Fx"), "Effect");
        assert_eq!(pretty_category("Instrument|Synth|Stereo"), "Instrument, Synth");
        assert_eq!(pretty_category("Fx|EQ|EQ"), "EQ");
        assert_eq!(pretty_category(""), "");
    }
}
