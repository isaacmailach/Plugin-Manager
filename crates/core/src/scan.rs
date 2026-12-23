//! Finds plugins on disk.

use crate::folders::disabled_root;
use crate::metadata;
use crate::model::*;
use crate::perms;
use crate::store::MetaCache;
use rayon::prelude::*;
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
    result.plugins.sort_by_key(|p| p.name().to_lowercase());
    result
}
