//! Finds plugins on disk.

use crate::folders::disabled_root;
use crate::metadata;
use crate::model::*;
use crate::perms;
use crate::store::MetaCache;
use rayon::prelude::*;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

#[derive(Default, Debug)]
pub struct ScanResult {
    pub plugins: Vec<Plugin>,
    pub folder_issues: Vec<FolderIssue>,
    /// Problems worth telling the user about, such as unreadable subfolders.
    pub warnings: Vec<String>,
}

pub fn is_vst3(path: &Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case("vst3"))
}

/// Lists `.vst3` files and bundles without looking inside bundles.
/// A missing folder is normal and simply has no plugins.
fn find(root: &Path, warnings: &mut Vec<String>) -> Vec<PathBuf> {
    let mut found = Vec::new();
    if !root.is_dir() {
        return found;
    }
    let mut walk = WalkDir::new(root).min_depth(1).into_iter();
    while let Some(next) = walk.next() {
        match next {
            Ok(entry) if is_vst3(entry.path()) => {
                if entry.file_type().is_dir() {
                    walk.skip_current_dir();
                }
                found.push(entry.into_path());
            }
            Ok(_) => {}
            Err(e) => {
                let path = e.path().unwrap_or(root).display().to_string();
                warnings.push(format!("Couldn't look inside {path}."));
            }
        }
    }
    found
}

/// Many installers use a folder named after the maker, such as `VST3/Acme`. That only counts
/// when another plugin names the same maker, because people also sort plugins into folders of
/// their own. The other plugin's full spelling is used, so "Acme" joins "Acme, Inc.".
fn fill_vendors_from_folders(plugins: &mut [Plugin]) {
    let words = |s: &str| -> Vec<String> {
        s.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase).collect()
    };
    let mut known: BTreeMap<String, usize> = BTreeMap::new();
    for vendor in plugins.iter().filter_map(|p| p.meta.vendor.as_ref()) {
        *known.entry(vendor.value.clone()).or_default() += 1;
    }
    // The most common spelling comes first.
    let mut known: Vec<(String, Vec<String>, usize)> =
        known.into_iter().map(|(name, n)| (name.clone(), words(&name), n)).collect();
    known.sort_by_key(|k| std::cmp::Reverse(k.2));

    for p in plugins.iter_mut().filter(|p| p.meta.vendor.is_none()) {
        let base = if p.enabled { p.root.clone() } else { disabled_root(&p.root) };
        let inside = p.path.parent().and_then(|d| d.strip_prefix(&base).ok());
        let Some(folder) = inside.and_then(|d| d.components().next()) else { continue };
        let folder = words(&folder.as_os_str().to_string_lossy());
        if folder.is_empty() {
            continue;
        }
        if let Some((name, ..)) = known.iter().find(|(_, vendor, _)| vendor.starts_with(&folder)) {
            p.meta.vendor = Field::new(name.as_str(), Source::Folder);
        }
    }
}

pub fn scan(folders: &[PluginFolder], cache: &mut MetaCache) -> ScanResult {
    let mut result = ScanResult::default();
    let mut jobs = Vec::new();
    for folder in folders {
        for (dir, enabled) in [(folder.path.clone(), true), (disabled_root(&folder.path), false)] {
            for path in find(&dir, &mut result.warnings) {
                jobs.push((path, folder, enabled));
            }
        }
        if folder.kind != FolderKind::PerUser {
            result.folder_issues.extend(perms::check_folder(&folder.path));
        }
    }

    let known = &*cache;
    let scanned: Vec<(Plugin, Option<(String, metadata::CacheEntry)>)> = jobs
        .into_par_iter()
        .map(|(path, folder, enabled)| {
            let (meta, fresh) = metadata::read_cached(&path, known);
            let perm = perms::check_plugin(&path, &folder.path, folder.kind);
            let plugin = Plugin {
                path,
                root: folder.path.clone(),
                folder_kind: folder.kind,
                enabled,
                meta,
                perm,
            };
            (plugin, fresh)
        })
        .collect();

    for (plugin, fresh) in scanned {
        if let Some((key, entry)) = fresh {
            cache.insert(key, entry);
        }
        result.plugins.push(plugin);
    }
    fill_vendors_from_folders(&mut result.plugins);
    result.plugins.sort_by_key(|p| p.name().to_lowercase());
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn maker_folders_fill_gaps_but_other_folders_do_not() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("VST3");
        let add = |path: &str, vendor: &str| {
            let res = root.join(path).join("Contents/Resources");
            fs::create_dir_all(&res).unwrap();
            let info = format!(r#"{{"Factory Info":{{"Vendor":"{vendor}"}}}}"#);
            fs::write(res.join("moduleinfo.json"), info).unwrap();
        };
        add("New.vst3", "Acme Audio, Inc.");
        add("Acme Audio/Old.vst3", "");
        add("Reverbs/Mine.vst3", "");
        add("Loose.vst3", "");

        let folder = PluginFolder { path: root, kind: FolderKind::Shared };
        let mut cache = MetaCache::default();
        // Twice, because the second time comes from the cache.
        for _ in 0..2 {
            let found = scan(std::slice::from_ref(&folder), &mut cache).plugins;
            let vendor = |name: &str| found.iter().find(|p| p.name() == name).unwrap().meta.vendor.clone();
            assert_eq!(vendor("Old"), Field::new("Acme Audio, Inc.", Source::Folder));
            assert_eq!(vendor("Mine"), None);
            assert_eq!(vendor("Loose"), None);
        }
    }
}
