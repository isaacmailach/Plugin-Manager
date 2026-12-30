//! Settings, the undo history and the metadata cache, saved as JSON.

use crate::format::Format;
use crate::metadata::CacheEntry;
use crate::ops::Op;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub type MetaCache = BTreeMap<String, CacheEntry>;

const HISTORY_LIMIT: usize = 200;
/// Bump this when metadata reading improves, so old results are read again.
const CACHE_FILE: &str = "metadata-cache-9.json";

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// The formats to scan, or nothing if the user hasn't been asked yet.
    pub formats: Option<Vec<Format>>,
    pub folders: Vec<ExtraFolder>,
    /// How version 0.2 saved added folders, when every plugin was a VST3.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    extra_folders: Vec<PathBuf>,
    pub include_32bit: bool,
    /// How wide the columns of the list are, or nothing if they haven't been changed.
    pub columns: Option<ColumnWidths>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct ColumnWidths {
    pub name: f32,
    pub manufacturer: f32,
    pub category: f32,
    /// Left empty after the last column.
    pub spare: f32,
    /// How far the list may scroll sideways before columns become narrower to prevent it.
    #[serde(default)]
    pub scroll: f32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtraFolder {
    pub format: Format,
    pub path: PathBuf,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub when: u64,
    pub label: String,
    /// What to do to reverse it, already in the right order.
    pub undo: Vec<Op>,
    pub undone: bool,
}

pub struct Store {
    dir: PathBuf,
    /// Files that exist but could not be read, so they must not be replaced.
    unread: RefCell<BTreeSet<String>>,
}

impl Store {
    pub fn open_default() -> Store {
        let dir = std::env::var_os("PLUGIN_MANAGER_DATA").map(PathBuf::from).unwrap_or_else(|| {
            directories::ProjectDirs::from("", "", "Plugin Manager")
                .map(|d| d.data_local_dir().to_path_buf())
                .unwrap_or_else(|| std::env::temp_dir().join("Plugin Manager"))
        });
        Store::at(dir)
    }

    pub fn at(dir: PathBuf) -> Store {
        Store { dir, unread: RefCell::default() }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn load<T: DeserializeOwned + Default>(&self, file: &str) -> T {
        let path = self.dir.join(file);
        let mut tries = 0;
        let bytes = loop {
            match std::fs::read(&path) {
                Ok(bytes) => break bytes,
                Err(e) if e.kind() == ErrorKind::NotFound => return T::default(),
                // Another program, such as a virus scanner, can have it open for a moment.
                Err(_) if tries < 3 => {
                    tries += 1;
                    std::thread::sleep(Duration::from_millis(100));
                }
                Err(_) => {
                    self.unread.borrow_mut().insert(file.into());
                    return T::default();
                }
            }
        };
        serde_json::from_slice(&bytes).unwrap_or_else(|_| {
            // Keep a damaged file rather than overwriting it on the next save.
            let _ = std::fs::rename(&path, path.with_extension("damaged.json"));
            T::default()
        })
    }

    /// Writes a new file and swaps it in, so a crash can't leave half a file behind.
    fn save<T: Serialize>(&self, file: &str, value: &T) -> Result<(), String> {
        if self.unread.borrow().contains(file) {
            return Err(format!("{file} could not be read when the app started, so it was not replaced. Restart the app to try again."));
        }
        let write = || -> std::io::Result<()> {
            std::fs::create_dir_all(&self.dir)?;
            let mut tmp = tempfile::NamedTempFile::new_in(&self.dir)?;
            tmp.write_all(&serde_json::to_vec_pretty(value)?)?;
            tmp.persist(self.dir.join(file))?;
            Ok(())
        };
        write().map_err(|e| format!("{file} could not be saved: {e}"))
    }

    pub fn settings(&self) -> Settings {
        let mut settings: Settings = self.load("settings.json");
        let old = std::mem::take(&mut settings.extra_folders);
        settings.folders.extend(old.into_iter().map(|path| ExtraFolder { format: Format::Vst3, path }));
        settings
    }
    pub fn save_settings(&self, v: &Settings) -> Result<(), String> {
        self.save("settings.json", v)
    }
    pub fn cache(&self) -> MetaCache {
        self.load(CACHE_FILE)
    }
    pub fn save_cache(&self, v: &MetaCache) -> Result<(), String> {
        self.save(CACHE_FILE, v)
    }
    pub fn history(&self) -> Vec<HistoryEntry> {
        // Version 0.4 and older set the history aside as damaged when it has changes they don't
        // know, such as removed duplicates. It's fine here, so bring it back.
        let aside = self.dir.join("history.damaged.json");
        let bytes = std::fs::read(&aside).unwrap_or_default();
        let old: Vec<HistoryEntry> = serde_json::from_slice(&bytes).unwrap_or_default();
        let mut all: Vec<HistoryEntry> = self.load("history.json");
        if old.is_empty() {
            return all;
        }
        let missing: Vec<_> =
            old.into_iter().filter(|o| !all.iter().any(|h| h.when == o.when && h.label == o.label)).collect();
        all.splice(0..0, missing);
        all.sort_by_key(|h| h.when);
        // Unless another damaged file has just taken its place.
        if self.save_history(&all).is_ok() && std::fs::read(&aside).is_ok_and(|now| now == bytes) {
            let _ = std::fs::remove_file(&aside);
        }
        all
    }
    pub fn save_history(&self, v: &[HistoryEntry]) -> Result<(), String> {
        let start = v.len().saturating_sub(HISTORY_LIMIT);
        self.save("history.json", &&v[start..])
    }
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn damaged_files_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::at(dir.path().into());
        std::fs::write(dir.path().join("settings.json"), "{oops").unwrap();
        assert!(store.settings().folders.is_empty());
        assert!(dir.path().join("settings.damaged.json").exists());
        let folder = ExtraFolder { format: Format::Clap, path: "/x".into() };
        let columns = Some(ColumnWidths { name: 140.0, manufacturer: 212.5, category: 90.0, spare: 0.0, scroll: 40.0 });
        let s = Settings { folders: vec![folder], columns, ..Default::default() };
        store.save_settings(&s).unwrap();
        assert_eq!(store.settings().columns, columns);
        assert_eq!(store.settings().folders, s.folders);
    }

    #[test]
    fn history_set_aside_by_an_older_version_comes_back() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::at(dir.path().into());
        let entry = |when, label: &str| HistoryEntry { when, label: label.into(), undo: Vec::new(), undone: false };
        let labels = |s: &Store| s.history().into_iter().map(|h| h.label).collect::<Vec<_>>();
        store.save_history(&[entry(1, "a"), entry(2, "b")]).unwrap();
        std::fs::rename(dir.path().join("history.json"), dir.path().join("history.damaged.json")).unwrap();
        store.save_history(&[entry(2, "b"), entry(3, "c")]).unwrap();
        assert_eq!(labels(&store), ["a", "b", "c"]);
        assert!(!dir.path().join("history.damaged.json").exists());
        assert_eq!(labels(&store), ["a", "b", "c"]);

        // One that really is damaged stays where it is.
        std::fs::write(dir.path().join("history.damaged.json"), "{oops").unwrap();
        assert_eq!(labels(&store), ["a", "b", "c"]);
        assert!(dir.path().join("history.damaged.json").exists());
    }

    #[test]
    fn changes_from_a_newer_version_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::at(dir.path().into());
        let text = r#"[{"when":1,"label":"a","undo":[{"RepairFolder":{"root":"/x"}}],"undone":false},
            {"when":2,"label":"b","undo":[{"Steps":[{"Invented":{"n":1}}]},{"Invented":{"n":2}}],"undone":false}]"#;
        std::fs::write(dir.path().join("history.json"), text).unwrap();
        let all = store.history();
        assert_eq!(all[0].undo, [Op::RepairFolder { root: "/x".into() }]);
        assert!(all[1].undo.iter().all(|op| op.execute().unwrap_err().message.contains("newer version")));
        store.save_history(&all).unwrap();
        let read = |t: &str| serde_json::from_str::<serde_json::Value>(t).unwrap();
        assert_eq!(read(&std::fs::read_to_string(dir.path().join("history.json")).unwrap()), read(text));
    }

    #[test]
    fn unreadable_files_are_not_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::at(dir.path().into());
        std::fs::create_dir(dir.path().join("history.json")).unwrap(); // reading a folder fails everywhere
        assert!(store.history().is_empty());
        assert!(store.save_history(&[]).unwrap_err().contains("could not be read"));
    }

    #[test]
    fn settings_from_version_0_2_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::at(dir.path().into());
        let old = r#"{"extra_folders":["/old"],"include_32bit":true}"#;
        std::fs::write(dir.path().join("settings.json"), old).unwrap();
        for _ in 0..2 {
            let s = store.settings();
            assert_eq!(s.folders, [ExtraFolder { format: Format::Vst3, path: "/old".into() }]);
            assert!(s.include_32bit && s.formats.is_none());
            store.save_settings(&s).unwrap(); // must not be added again next time
        }
    }
}
