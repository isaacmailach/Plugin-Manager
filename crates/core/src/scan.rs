//! Finds plugins on disk.

use crate::folders::disabled_root;
use crate::format::Format;
use crate::lv2;
use crate::metadata;
use crate::model::*;
use crate::ops::{Op, same_name, toggle};
use crate::perms;
use crate::store::MetaCache;
use rayon::prelude::*;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

#[derive(Default, Debug)]
pub struct ScanResult {
    pub plugins: Vec<Plugin>,
    pub folder_issues: Vec<FolderIssue>,
    /// Problems worth telling the user about, such as unreadable subfolders.
    pub warnings: Vec<String>,
}

/// Lists one format's plugins without looking inside bundles of any format.
/// A missing folder is normal and simply has no plugins.
fn find(root: &Path, format: Format, warnings: &mut Vec<String>) -> Vec<PathBuf> {
    let mut found = Vec::new();
    if !root.is_dir() {
        return found;
    }
    let mut walk = WalkDir::new(root).min_depth(1).into_iter();
    while let Some(next) = walk.next() {
        match next {
            Ok(entry) => {
                let Some(this) = Format::of(entry.path()) else { continue };
                if entry.file_type().is_dir() {
                    walk.skip_current_dir();
                }
                if this == format && (format != Format::Lv2 || lv2::has_plugin(entry.path())) {
                    found.push(entry.into_path());
                }
            }
            Err(e) => {
                let path = e.path().unwrap_or(root).display().to_string();
                warnings.push(format!("Couldn't look inside {path}."));
            }
        }
    }
    found
}

/// How many plugins there are, without reading them.
pub fn count(folders: &[PluginFolder]) -> usize {
    let mut ignored = Vec::new();
    folders
        .iter()
        .flat_map(|f| [(f.path.clone(), f.format), (disabled_root(&f.path), f.format)])
        .map(|(dir, format)| find(&dir, format, &mut ignored).len())
        .sum()
}

/// Many installers use a folder named after the maker, such as `VST3/Acme`. That only counts
/// when another plugin names the same maker, because people also sort plugins into folders of
/// their own. The other plugin's full spelling is used, so "Acme" joins "Acme, Inc.". A name
/// from a copyright notice is replaced too, as it's often spelled differently.
fn fill_vendors_from_folders(plugins: &mut [Plugin]) {
    let words = |s: &str| -> Vec<String> {
        s.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase).collect()
    };
    let unsure = |p: &Plugin| p.meta.vendor.as_ref().is_none_or(|v| v.source == Source::Copyright);
    let mut known: BTreeMap<String, usize> = BTreeMap::new();
    for vendor in plugins.iter().filter(|p| !unsure(p)).filter_map(|p| p.meta.vendor.as_ref()) {
        *known.entry(vendor.value.clone()).or_default() += 1;
    }
    // The most common spelling comes first.
    let mut known: Vec<(String, Vec<String>, usize)> =
        known.into_iter().map(|(name, n)| (name.clone(), words(&name), n)).collect();
    known.sort_by_key(|k| std::cmp::Reverse(k.2));

    for p in plugins.iter_mut().filter(|p| unsure(p)) {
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

/// Finds plugins with an enabled and a disabled copy, which happens when an installer puts back
/// a plugin that was disabled. Each path leads to the other copy's.
///
/// People move plugins by hand too, so the two may be in different subfolders. Those only count
/// if there's just one on each side and they don't name different makers.
pub fn copies(plugins: &[Plugin]) -> HashMap<PathBuf, PathBuf> {
    let same = |a: &Path, b: &Path| a.parent() == b.parent() && same_name(a, b);
    let mut groups: HashMap<(&Path, Format, String), Vec<&Plugin>> = HashMap::new();
    for p in plugins {
        let mut name = p.file_name();
        if cfg!(any(windows, target_os = "macos")) {
            name = name.to_lowercase();
        }
        groups.entry((&p.root, p.format, name)).or_default().push(p);
    }
    let mut out = HashMap::new();
    for group in groups.values() {
        let (on, off): (Vec<&Plugin>, Vec<&Plugin>) = group.iter().partition(|p| p.enabled);
        for a in &on {
            let place = match toggle(&a.path, &a.root, true) {
                Some(Op::Move { to, .. }) => to,
                _ => continue,
            };
            let makers_differ = |b: &Plugin| match (&a.meta.vendor, &b.meta.vendor) {
                (Some(a), Some(b)) => a.value != b.value,
                _ => false,
            };
            let twin = off.iter().find(|b| same(&place, &b.path)).or_else(|| {
                off.first().filter(|b| on.len() == 1 && off.len() == 1 && !makers_differ(b))
            });
            if let Some(b) = twin {
                out.insert(a.path.clone(), b.path.clone());
                out.insert(b.path.clone(), a.path.clone());
            }
        }
    }
    out
}

pub fn scan(folders: &[PluginFolder], cache: &mut MetaCache) -> ScanResult {
    let mut result = ScanResult::default();
    let mut jobs = Vec::new();
    for folder in folders {
        for (dir, enabled) in [(folder.path.clone(), true), (disabled_root(&folder.path), false)] {
            for path in find(&dir, folder.format, &mut result.warnings) {
                jobs.push((path, folder, enabled));
            }
        }
        // Two formats can share a folder, which only needs checking once.
        let first = folders.iter().find(|f| f.path == folder.path) == Some(folder);
        if first && folder.kind != FolderKind::PerUser {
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
                format: folder.format,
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

        let folder = PluginFolder { path: root, kind: FolderKind::Shared, format: Format::Vst3 };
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

    #[test]
    fn two_copies_are_matched() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("Avid/Audio/Plug-Ins");
        let off = disabled_root(&root);
        let add = |path: PathBuf| {
            fs::create_dir_all(&path).unwrap();
            path
        };
        let same = (add(root.join("Acme/A.aaxplugin")), add(off.join("Acme/A.aaxplugin")));
        let moved = (add(root.join("Acme/B.aaxplugin")), add(off.join("B.aaxplugin")));
        add(root.join("C.aaxplugin"));
        // Can't tell which of these belongs with the disabled one.
        for path in [root.join("X/D.aaxplugin"), root.join("Y/D.aaxplugin"), off.join("D.aaxplugin")] {
            add(path);
        }
        let folder = PluginFolder { path: root, kind: FolderKind::Shared, format: Format::Aax };
        let mut plugins = scan(&[folder], &mut MetaCache::default()).plugins;
        let found = copies(&plugins);
        assert_eq!(found.len(), 4, "{found:?}");
        for (a, b) in [&same, &moved] {
            assert_eq!((&found[a], &found[b]), (b, a));
        }

        // Different makers can use the same file name.
        for p in &mut plugins {
            p.meta.vendor = Field::new(if p.enabled { "Acme" } else { "Other" }, Source::FileDetails);
        }
        assert_eq!(copies(&plugins).len(), 2, "only the ones in the same place");
    }

    #[test]
    fn each_format_only_finds_its_own() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("Mixed");
        // A bundle's code often has the same extension as the bundle, and must not count twice.
        fs::create_dir_all(root.join("A.vst3/Contents/x86_64-win/A.vst3")).unwrap();
        fs::create_dir_all(root.join("Sub/B.aaxplugin/Contents/x64")).unwrap();
        fs::write(root.join("Sub/B.aaxplugin/Contents/x64/B.aaxplugin"), "x").unwrap();
        fs::write(root.join("C.clap"), "x").unwrap();
        fs::write(root.join("D.dll"), "x").unwrap();
        fs::create_dir_all(root.join("presets.lv2")).unwrap();
        let names = |format| {
            let folder = PluginFolder { path: root.clone(), kind: FolderKind::Shared, format };
            let found = scan(std::slice::from_ref(&folder), &mut MetaCache::default()).plugins;
            assert_eq!(count(&[folder]), found.len());
            found.iter().map(|p| p.name()).collect::<Vec<_>>()
        };
        assert_eq!(names(Format::Vst3), ["A"]);
        assert_eq!(names(Format::Aax), ["B"]);
        assert_eq!(names(Format::Clap), ["C"]);
        assert!(names(Format::Lv2).is_empty());
    }
}
