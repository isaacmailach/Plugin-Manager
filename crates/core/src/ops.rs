//! The only things this app ever does to your files, and how to reverse each one.

use crate::folders::{disabled_root, may_remove};
use crate::format::Format;
use crate::perms::{self, AclBackup};
use crate::recycle;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Component, Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Op {
    /// Enable or disable: move between a folder and its disabled twin.
    Move { root: PathBuf, from: PathBuf, to: PathBuf },
    RepairPlugin { root: PathBuf, path: PathBuf },
    RepairFolder { root: PathBuf },
    RestorePermissions { root: PathBuf, backups: Vec<AclBackup> },
    /// Move one of a plugin's two copies to the Recycle Bin. `kept` is the other one, and
    /// `kept_root` its folder if that's another one.
    Recycle {
        root: PathBuf,
        path: PathBuf,
        kept: PathBuf,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        kept_root: Option<PathBuf>,
    },
    /// Bring a copy back from the Recycle Bin.
    Restore {
        root: PathBuf,
        path: PathBuf,
        kept: PathBuf,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        kept_root: Option<PathBuf>,
    },
    /// All of these in order. If one fails, the earlier ones are reversed.
    Steps(Vec<Op>),
    /// From a newer version of the app. It's kept in the history as it is, but never carried out.
    #[serde(untagged)]
    Unknown(serde_json::Value),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ErrorKind {
    AccessDenied,
    InUse,
    AlreadyExists,
    NotFound,
    /// The user said no to the administrator prompt.
    Cancelled,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpError {
    pub kind: ErrorKind,
    pub message: String,
}

impl OpError {
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        OpError { kind, message: message.into() }
    }

    pub fn from_io(e: std::io::Error, path: &Path) -> Self {
        // 32 and 33 are Windows' "another program has this open".
        if cfg!(windows) && matches!(e.raw_os_error(), Some(32 | 33)) {
            return Self::new(ErrorKind::InUse, "It is in use. Close your DAW and try again.");
        }
        match e.kind() {
            std::io::ErrorKind::PermissionDenied => Self::new(
                ErrorKind::AccessDenied,
                "Access was denied. If a DAW is open, close it and try again.",
            ),
            std::io::ErrorKind::NotFound => {
                Self::new(ErrorKind::NotFound, "It is no longer there. Rescan to refresh the list.")
            }
            _ => Self::new(ErrorKind::Other, format!("{}: {e}", path.display())),
        }
    }
}

/// On success, the operation that would reverse it.
pub type OpResult = Result<Op, OpError>;

/// The same, when the plugin has a second copy on the other side: that one makes way.
pub fn toggle_replacing(path: &Path, root: &Path, enabled: bool, other: &Path) -> Option<Op> {
    let recycle = Op::Recycle { root: root.into(), path: other.into(), kept: path.into(), kept_root: None };
    Some(Op::Steps(vec![recycle, toggle(path, root, enabled)?]))
}

/// Moving a plugin to the other side: disabled if it's enabled, and the reverse.
pub fn toggle(path: &Path, root: &Path, enabled: bool) -> Option<Op> {
    let off = disabled_root(root);
    let (from, to) = if enabled { (root, &*off) } else { (&*off, root) };
    let inside = path.strip_prefix(from).ok()?;
    Some(Op::Move { root: root.into(), from: path.into(), to: to.join(inside) })
}

impl Op {
    /// Permission repairs go straight to the administrator step. Starting without it could
    /// remove the user's own access halfway through.
    pub fn always_needs_admin(&self) -> bool {
        match self {
            Op::Move { .. } | Op::Recycle { .. } | Op::Restore { .. } | Op::Unknown(_) => false,
            Op::Steps(steps) => steps.iter().any(Op::always_needs_admin),
            _ => cfg!(windows),
        }
    }

    /// Refuses anything outside the plugin folder it claims to be about. This matters
    /// because operations may run as administrator.
    fn validate(&self) -> Result<(), OpError> {
        let bad = || OpError::new(ErrorKind::Other, "This is not a plugin in a known folder.");
        let clean = |p: &Path| {
            p.is_absolute() && !p.components().any(|c| matches!(c, Component::ParentDir | Component::CurDir))
        };
        let within = |root: &Path, path: &Path| {
            let off = disabled_root(root);
            let base = if path.starts_with(&off) { &*off } else { root };
            clean(path)
                && path.starts_with(base)
                && path != base
                && !passes_through_link(base, path)
        };
        let ok = match self {
            Op::Move { root, from, to } => {
                clean(root)
                    && Format::of(from).is_some()
                    && from.file_name() == to.file_name()
                    && within(root, from)
                    && within(root, to)
            }
            Op::RepairPlugin { root, path } => clean(root) && Format::of(path).is_some() && within(root, path),
            Op::RepairFolder { root } => clean(root) && root.file_name().is_some(),
            Op::RestorePermissions { root, backups } => {
                clean(root) && backups.iter().all(|b| b.path == *root || within(root, &b.path))
            }
            // Only ever removes a plugin that has another copy: on the other side, or enabled in
            // another folder.
            Op::Recycle { root, path, kept, kept_root } | Op::Restore { root, path, kept, kept_root } => {
                let off = |root: &Path, path: &Path| path.starts_with(disabled_root(root));
                clean(root)
                    && Format::of(path).is_some()
                    && same_name(path, kept)
                    && within(root, path)
                    && match kept_root {
                        None => within(root, kept) && off(root, path) != off(root, kept),
                        Some(other) => {
                            clean(other)
                                && within(other, kept)
                                && !off(root, path)
                                && !off(other, kept)
                                && !root.starts_with(other)
                                && !other.starts_with(root)
                        }
                    }
            }
            Op::Steps(_) => true, // each step is checked when its turn comes
            Op::Unknown(_) => return Err(newer()),
        };
        if ok { Ok(()) } else { Err(bad()) }
    }

    pub fn execute(&self) -> OpResult {
        self.validate()?;
        match self {
            Op::Move { root, from, to } => {
                move_plugin(root, from, to)?;
                Ok(Op::Move { root: root.clone(), from: to.clone(), to: from.clone() })
            }
            Op::RepairPlugin { root, path } => perms::repair_plugin(path)
                .map(|backups| Op::RestorePermissions { root: root.clone(), backups }),
            Op::RepairFolder { root } => perms::repair_folder(root)
                .map(|backups| Op::RestorePermissions { root: root.clone(), backups }),
            Op::RestorePermissions { root, backups } => {
                perms::restore(backups)?;
                // Reversing an undo is just repairing again.
                Ok(match backups.first() {
                    Some(b) if b.path != *root => {
                        Op::RepairPlugin { root: root.clone(), path: b.path.clone() }
                    }
                    _ => Op::RepairFolder { root: root.clone() },
                })
            }
            Op::Recycle { root, path, kept, kept_root } => {
                fs::symlink_metadata(kept).map_err(|e| OpError::from_io(e, kept))?;
                // If one is a link to the other, there's only one copy.
                let real = |p: &Path| p.canonicalize().map_err(|e| OpError::from_io(e, p));
                if kept_root.is_some() && real(path)? == real(kept)? {
                    return Err(OpError::new(ErrorKind::Other, "Both are the same file, so it was not removed."));
                }
                recycle::remove(path)?;
                tidy(root, path);
                Ok(Op::Restore {
                    root: root.clone(),
                    path: path.clone(),
                    kept: kept.clone(),
                    kept_root: kept_root.clone(),
                })
            }
            Op::Restore { root, path, kept, kept_root } => {
                refuse_existing(path)?;
                let restored = recycle::restore(path);
                tidy(root, path); // the folder made for it, if it didn't come back
                restored?;
                Ok(Op::Recycle {
                    root: root.clone(),
                    path: path.clone(),
                    kept: kept.clone(),
                    kept_root: kept_root.clone(),
                })
            }
            Op::Steps(steps) => run_steps(steps),
            Op::Unknown(_) => Err(newer()),
        }
    }
}

fn newer() -> OpError {
    OpError::new(ErrorKind::Other, "A newer version of Plugin Manager made this change. Update the app to undo it.")
}

/// Compares file names the way the system does.
pub fn same_name(a: &Path, b: &Path) -> bool {
    match (a.file_name(), b.file_name()) {
        (Some(a), Some(b)) if cfg!(any(windows, target_os = "macos")) => {
            a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
        }
        (a, b) => a.is_some() && a == b,
    }
}

fn run_steps(steps: &[Op]) -> OpResult {
    let mut undo = Vec::new();
    for step in steps {
        match step.execute() {
            Ok(reverse) => undo.insert(0, reverse),
            Err(mut e) => {
                for op in &undo {
                    if let Err(left) = op.execute() {
                        // Trying again as administrator would only confuse matters now.
                        e.kind = ErrorKind::Other;
                        e.message = format!("{} The first part could not be reversed: {}", e.message, left.message);
                        break;
                    }
                }
                return Err(e);
            }
        }
    }
    Ok(Op::Steps(undo))
}

/// True if a folder between `base` and `path` is a link leading somewhere else.
fn passes_through_link(base: &Path, path: &Path) -> bool {
    path.ancestors()
        .skip(1)
        .take_while(|p| *p != base)
        .any(|p| fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink()))
}

fn move_plugin(root: &Path, from: &Path, to: &Path) -> Result<(), OpError> {
    fs::symlink_metadata(from).map_err(|e| OpError::from_io(e, from))?;
    refuse_existing(to)?;
    if let Some(parent) = to.parent() {
        fs::create_dir_all(parent).map_err(|e| OpError::from_io(e, parent))?;
    }
    let moved = fs::rename(from, to).map_err(|e| OpError::from_io(e, from));

    tidy(root, from);
    tidy(root, to);
    moved
}

fn refuse_existing(path: &Path) -> Result<(), OpError> {
    if fs::symlink_metadata(path).is_err() {
        return Ok(());
    }
    Err(OpError::new(
        ErrorKind::AlreadyExists,
        format!("There is already a copy at {}. Rescan, then choose which copy to keep.", path.display()),
    ))
}

/// Removes empty folders above `path`, on the disabled side only. `remove_dir` refuses if
/// a folder isn't empty.
fn tidy(root: &Path, path: &Path) {
    let off = disabled_root(root);
    let ours = |dir: &Path| dir.starts_with(&off) && (dir != off || may_remove(&off));
    for dir in path.ancestors().skip(1).take_while(|d| ours(d)) {
        if fs::remove_dir(dir).is_err() {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("VST3");
        let plugin = root.join("Acme").join("Comp.vst3");
        fs::create_dir_all(plugin.join("Contents")).unwrap();
        (tmp, root, plugin)
    }

    #[test]
    fn disable_then_undo_leaves_no_trace() {
        let (_tmp, root, plugin) = setup();
        let undo = toggle(&plugin, &root, true).unwrap().execute().unwrap();
        let off = disabled_root(&root).join("Acme").join("Comp.vst3");
        assert!(off.join("Contents").is_dir() && !plugin.exists());
        undo.execute().unwrap();
        assert!(plugin.join("Contents").is_dir());
        assert!(!disabled_root(&root).exists());
    }

    #[test]
    fn never_overwrites_a_newer_copy() {
        let (_tmp, root, plugin) = setup();
        toggle(&plugin, &root, true).unwrap().execute().unwrap();
        fs::create_dir_all(&plugin).unwrap(); // reinstalled while disabled
        let off = disabled_root(&root).join("Acme").join("Comp.vst3");
        let err = toggle(&off, &root, false).unwrap().execute().unwrap_err();
        assert_eq!(err.kind, ErrorKind::AlreadyExists);
        assert!(off.exists() && plugin.exists());
    }

    #[test]
    fn every_format_can_be_disabled_and_enabled() {
        let tmp = tempfile::tempdir().unwrap();
        for (root, name) in [
            ("CLAP", "A.clap"),
            ("Components", "A.component"),
            ("Avid/Audio/Plug-Ins", "A.aaxplugin"),
            (".lv2", "a.lv2"),
        ] {
            let root = tmp.path().join(root);
            let plugin = root.join(name);
            fs::create_dir_all(&plugin).unwrap();
            let undo = toggle(&plugin, &root, true).unwrap().execute().unwrap();
            assert!(!plugin.exists() && disabled_root(&root).join(name).is_dir(), "{name}");
            undo.execute().unwrap();
            assert!(plugin.is_dir() && !disabled_root(&root).join(name).exists(), "{name}");
        }
    }

    #[test]
    fn pro_tools_unused_folder_is_never_removed() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("Avid/Audio/Plug-Ins");
        let unused = tmp.path().join("Avid/Audio/Plug-Ins (Unused)");
        let off = unused.join("Acme").join("A.aaxplugin");
        fs::create_dir_all(&off).unwrap();
        toggle(&off, &root, false).unwrap().execute().unwrap();
        assert!(root.join("Acme").join("A.aaxplugin").is_dir());
        assert!(unused.is_dir(), "Pro Tools' own folder stays");
        assert!(!unused.join("Acme").exists(), "but an empty folder inside it is tidied up");
    }

    /// Two copies of one AAX plugin, in different subfolders as happens when moved by hand.
    fn two_copies() -> (tempfile::TempDir, PathBuf, PathBuf, PathBuf) {
        let tmp = crate::recycle::test_folder();
        let root = tmp.path().join("Avid/Audio/Plug-Ins");
        let new = root.join("Acme").join("A.aaxplugin");
        let old = disabled_root(&root).join("A.aaxplugin");
        for (path, text) in [(&new, "new"), (&old, "old")] {
            fs::create_dir_all(path.join("Contents")).unwrap();
            fs::write(path.join("Contents/version"), text).unwrap();
        }
        (tmp, root, new, old)
    }

    fn version(plugin: &Path) -> String {
        fs::read_to_string(plugin.join("Contents/version")).unwrap_or_default()
    }

    // Undoing needs a Recycle Bin the app can read, which Macs don't offer.
    #[cfg(not(target_os = "macos"))]
    #[test]
    fn replacing_the_other_copy_can_be_undone() {
        let (_tmp, root, new, old) = two_copies();
        let off = disabled_root(&root).join("Acme").join("A.aaxplugin");
        let undo = toggle_replacing(&new, &root, true, &old).unwrap().execute().unwrap();
        assert_eq!((version(&off).as_str(), new.exists(), old.exists()), ("new", false, false));
        undo.execute().unwrap();
        assert_eq!((version(&new).as_str(), version(&old).as_str()), ("new", "old"));
        assert!(!off.exists());
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn keeping_one_copy_can_be_undone() {
        let (_tmp, root, new, old) = two_copies();
        let op = Op::Recycle { root: root.clone(), path: new.clone(), kept: old.clone(), kept_root: None };
        let undo = op.execute().unwrap();
        assert!(!new.exists() && old.exists());
        undo.execute().unwrap();
        assert_eq!((version(&new).as_str(), version(&old).as_str()), ("new", "old"));
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn a_failed_replacement_puts_the_other_copy_back() {
        let (_tmp, root, new, old) = two_copies();
        let recycle = Op::Recycle { root: root.clone(), path: old.clone(), kept: new.clone(), kept_root: None };
        let missing = toggle(&root.join("Gone.aaxplugin"), &root, true).unwrap();
        let err = Op::Steps(vec![recycle, missing]).execute().unwrap_err();
        assert_eq!(err.kind, ErrorKind::NotFound);
        assert_eq!((version(&new).as_str(), version(&old).as_str()), ("new", "old"));
    }

    #[test]
    fn never_removes_the_only_copy() {
        let (_tmp, root, new, old) = two_copies();
        let other = root.join("B.aaxplugin");
        fs::create_dir_all(&other).unwrap();
        fs::remove_dir_all(&old).unwrap();
        for kept in [&old, &new, &other] {
            let op = Op::Recycle { root: root.clone(), path: new.clone(), kept: kept.clone(), kept_root: None };
            assert!(op.execute().is_err(), "{op:?}");
        }
        assert!(new.exists());
    }

    /// The same plugin, enabled for every account and for just one.
    #[test]
    fn a_copy_in_another_folder_can_go() {
        let tmp = crate::recycle::test_folder();
        let (shared, own) = (tmp.path().join("shared/VST3"), tmp.path().join("own/VST3"));
        let (a, b) = (shared.join("Acme/A.vst3"), own.join("A.vst3"));
        for (path, text) in [(&a, "shared"), (&b, "own")] {
            fs::create_dir_all(path.join("Contents")).unwrap();
            fs::write(path.join("Contents/version"), text).unwrap();
        }
        let op = |kept: &Path, kept_root: &Path| Op::Recycle {
            root: own.clone(),
            path: b.clone(),
            kept: kept.into(),
            kept_root: Some(kept_root.into()),
        };
        // Not if the one that stays is missing, disabled, the same one, or outside its folder.
        for (kept, root) in [
            (shared.join("Gone/A.vst3"), &shared),
            (disabled_root(&shared).join("A.vst3"), &shared),
            (b.clone(), &own),
            (b.clone(), &shared),
        ] {
            assert!(op(&kept, root).execute().is_err(), "{kept:?}");
        }
        assert!(a.exists() && b.exists());

        let done = op(&a, &shared).execute();
        assert_eq!((version(&a).as_str(), b.exists()), ("shared", false));
        if crate::recycle::CAN_RESTORE {
            done.unwrap().execute().unwrap();
            assert_eq!(version(&b), "own");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_the_only_copy_does_not_count_as_another() {
        let (tmp, root, plugin) = setup();
        let own = tmp.path().join("own");
        std::os::unix::fs::symlink(&root, &own).unwrap();
        let op = Op::Recycle {
            root: own.clone(),
            path: own.join("Acme/Comp.vst3"),
            kept: plugin.clone(),
            kept_root: Some(root),
        };
        assert!(op.execute().unwrap_err().message.contains("same file"));
        assert!(plugin.exists());
    }

    #[test]
    fn missing_plugin_is_reported() {
        let (_tmp, root, _) = setup();
        let err = toggle(&root.join("Gone.vst3"), &root, true).unwrap().execute().unwrap_err();
        assert_eq!(err.kind, ErrorKind::NotFound);
        assert!(!disabled_root(&root).exists());
    }

    #[test]
    fn refuses_paths_outside_the_folder() {
        let (tmp, root, plugin) = setup();
        let outside = tmp.path().join("Other.vst3");
        fs::write(&outside, "x").unwrap();
        for (from, to) in [
            (outside.clone(), root.join("a.vst3")),
            (plugin.clone(), outside.clone()),
            (plugin.clone(), root.join("..").join("b.vst3")),
            (plugin.clone(), root.join("Comp.txt")),
        ] {
            let op = Op::Move { root: root.clone(), from, to };
            assert!(op.execute().is_err(), "{op:?}");
        }
        assert!(plugin.exists() && outside.exists());
    }

    #[cfg(unix)]
    #[test]
    fn refuses_to_go_through_links() {
        let (tmp, root, _) = setup();
        let elsewhere = tmp.path().join("elsewhere");
        fs::create_dir_all(elsewhere.join("X.vst3")).unwrap();
        std::os::unix::fs::symlink(&elsewhere, root.join("link")).unwrap();
        let op = toggle(&root.join("link").join("X.vst3"), &root, true).unwrap();
        assert!(op.execute().is_err());
        assert!(elsewhere.join("X.vst3").exists());
    }
}
