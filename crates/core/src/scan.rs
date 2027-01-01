//! Finds plugins on disk.

use crate::folders::{disabled_root, link_target};
use crate::format::{Format, is_32bit_folder};
use crate::lv2;
use crate::metadata;
use crate::model::*;
use crate::ops::{Op, same_name, toggle};
use crate::perms;
use crate::store::MetaCache;
use rayon::prelude::*;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

#[derive(Default, Debug)]
pub struct ScanResult {
    pub plugins: Vec<Plugin>,
    pub folder_issues: Vec<FolderIssue>,
    /// Problems worth telling the user about, such as unreadable subfolders.
    pub warnings: Vec<String>,
    /// The plugin folders that exist.
    pub folders: HashSet<PathBuf>,
    /// Folders elsewhere that a link inside a plugin folder leads to.
    pub linked: Vec<PluginFolder>,
    /// Whether the cache has something new to save.
    pub changed: bool,
}

/// Lists one format's plugins without looking inside bundles of any format.
/// A missing folder is normal and simply has no plugins. Links to other folders go in `links`.
fn find(root: &Path, format: Format, links: &mut Vec<PathBuf>, warnings: &mut Vec<String>) -> Vec<PathBuf> {
    let mut found = Vec::new();
    if !root.is_dir() {
        return found;
    }
    let mut walk = WalkDir::new(root).min_depth(1).into_iter();
    while let Some(next) = walk.next() {
        match next {
            Ok(entry) => {
                let Some(this) = Format::of(entry.path()) else {
                    if entry.path_is_symlink() && entry.path().is_dir() {
                        links.push(entry.into_path());
                    }
                    continue;
                };
                if entry.file_type().is_dir() {
                    walk.skip_current_dir();
                }
                if this == format && (format != Format::Lv2 || lv2::has_plugin(entry.path())) {
                    found.push(entry.into_path());
                }
            }
            Err(e) => {
                let path = e.path().unwrap_or(root).display().to_string();
                warnings.push(format!("{path} could not be read."));
            }
        }
    }
    found
}

fn is_link(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|m| m.is_symlink())
}

/// Every plugin in these folders, with its folder and whether it's enabled.
///
/// DAWs follow links to folders elsewhere, such as on another drive. Each of those becomes a
/// plugin folder of its own, so its disabled plugins go beside it and stay on the same drive.
/// That goes for a plugin folder that is a link itself, too.
fn find_all(folders: &[PluginFolder], result: &mut ScanResult) -> Vec<(PathBuf, PluginFolder, bool)> {
    let real = |p: &Path| link_target(p).unwrap_or_else(|_| p.to_path_buf());
    let mut known: Vec<(Format, PathBuf)> = 
        folders.iter().filter(|f| !is_link(&f.path)).map(|f| (f.format, real(&f.path))).collect();
    let mut all = folders.to_vec();
    let mut found = Vec::new();
    let mut next = 0;
    while let Some(folder) = all.get(next).cloned() {
        next += 1;
        let mut links = Vec::new();
        let mut itself = is_link(&folder.path);
        if itself {
            // One that can't be a folder of its own, such as a whole drive, is read as it is.
            let target = real(&folder.path);
            let inside = |k: &(Format, PathBuf)| k.0 == folder.format && k.1 != target && k.1.starts_with(&target);
            if target.file_name().is_none() || known.iter().any(inside) {
                known.push((folder.format, target));
                itself = false;
            }
        }
        if itself {
            links.push(folder.path.clone());
        } else {
            for path in find(&folder.path, folder.format, &mut links, &mut result.warnings) {
                found.push((path, folder.clone(), true));
            }
        }
        // DAWs don't look on this side, so its links don't matter.
        for path in find(&disabled_root(&folder.path), folder.format, &mut Vec::new(), &mut result.warnings) {
            found.push((path, folder.clone(), false));
        }
        for link in links {
            let Ok(target) = link_target(&link) else {
                result.warnings.push(format!("{} could not be read.", link.display()));
                continue;
            };
            let mut others = known.iter().filter(|k| k.0 == folder.format).map(|k| &k.1);
            if others.clone().any(|k| target.starts_with(k)) {
                continue; // already covered
            }
            if target.file_name().is_none() || others.any(|k| k.starts_with(&target)) {
                result.warnings.push(format!(
                    "Plugins in {} are not listed, because it links to {}, which is a whole drive or contains another plugin folder.",
                    link.display(),
                    target.display()
                ));
                continue;
            }
            // Only the address of a 32-bit folder shows what it is, so what it links to isn't
            // taken for one that every account's 64-bit DAWs use.
            let kind = if is_32bit_folder(&folder.path) { FolderKind::Custom } else { folder.kind };
            known.push((folder.format, target.clone()));
            let linked = PluginFolder { path: target, kind, format: folder.format };
            result.linked.push(linked.clone());
            all.push(linked);
        }
    }
    found
}

/// How many plugins there are, without reading them.
pub fn count(folders: &[PluginFolder]) -> usize {
    find_all(folders, &mut ScanResult::default()).len()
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
///
/// A plugin can also be enabled twice: in the folder for every account and in the user's own.
pub fn copies(plugins: &[Plugin]) -> HashMap<PathBuf, PathBuf> {
    let same = |a: &Path, b: &Path| a.parent() == b.parent() && same_name(a, b);
    let makers_differ = |a: &Plugin, b: &Plugin| match (&a.meta.vendor, &b.meta.vendor) {
        (Some(a), Some(b)) => a.value != b.value,
        _ => false,
    };
    let mut groups: HashMap<(&Path, Format, String), Vec<&Plugin>> = HashMap::new();
    let mut everywhere: HashMap<(Format, String), Vec<&Plugin>> = HashMap::new();
    for p in plugins {
        let mut name = p.file_name();
        if cfg!(any(windows, target_os = "macos")) {
            name = name.to_lowercase();
        }
        if p.enabled && p.folder_kind != FolderKind::Custom && !is_32bit_folder(&p.root) {
            everywhere.entry((p.format, name.clone())).or_default().push(p);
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
            let twin = off.iter().find(|b| same(&place, &b.path)).or_else(|| {
                off.first().filter(|b| on.len() == 1 && off.len() == 1 && !makers_differ(a, b))
            });
            if let Some(b) = twin {
                out.insert(a.path.clone(), b.path.clone());
                out.insert(b.path.clone(), a.path.clone());
            }
        }
    }
    for group in everywhere.values() {
        let [a, b] = group[..] else { continue };
        // A copy that also has a disabled one comes first. This pair shows up once that's resolved.
        let taken = out.contains_key(&a.path) || out.contains_key(&b.path);
        // One may be a link to the other, or be in a folder that is.
        let one = || a.path.canonicalize().is_ok_and(|a| b.path.canonicalize().is_ok_and(|b| a == b));
        if a.folder_kind != b.folder_kind && !taken && !makers_differ(a, b) && !one() {
            out.insert(a.path.clone(), b.path.clone());
            out.insert(b.path.clone(), a.path.clone());
        }
    }
    out
}

pub fn scan(folders: &[PluginFolder], cache: &mut MetaCache) -> ScanResult {
    let mut result = ScanResult::default();
    let jobs = find_all(folders, &mut result);
    let folders: Vec<PluginFolder> = folders.iter().chain(&result.linked).cloned().collect();
    for folder in &folders {
        if folder.path.is_dir() {
            result.folders.insert(folder.path.clone());
        }
        // Two formats can share a folder, which only needs checking once. So does one that links to another.
        let first = folders.iter().find(|f| f.path == folder.path) == Some(folder)
            && !(is_link(&folder.path)
                && link_target(&folder.path).is_ok_and(|t| folders.iter().any(|f| f.path == t)));
        if first && folder.kind != FolderKind::PerUser {
            result.folder_issues.extend(perms::check_folder(&folder.path));
        }
    }

    let known = &*cache;
    let scanned: Vec<(Plugin, Option<(String, metadata::CacheEntry)>)> = jobs
        .into_par_iter()
        .map(|(path, folder, enabled)| {
            // Where it was if it has just been enabled or disabled, so it isn't read again.
            let before = match toggle(&path, &folder.path, enabled) {
                Some(Op::Move { to, .. }) => Some(to),
                _ => None,
            };
            let (meta, fresh) = metadata::read_cached(&path, before.as_deref(), known);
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
            result.changed = true;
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
    fn a_plugin_that_only_moved_is_not_read_again() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("VST3");
        let (on, off) = (root.join("Acme/A.vst3"), disabled_root(&root).join("Acme/A.vst3"));
        fs::create_dir_all(on.parent().unwrap()).unwrap();
        fs::create_dir_all(off.parent().unwrap()).unwrap();
        fs::write(&on, "\0VST 3.7.9\0").unwrap();
        let folder = PluginFolder { path: root.clone(), kind: FolderKind::Shared, format: Format::Vst3 };
        let mut cache = MetaCache::default();
        let mut version = || {
            let result = scan(std::slice::from_ref(&folder), &mut cache);
            assert_eq!(result.folders, HashSet::from([root.clone()]));
            // Marks what's in the cache, to see whether it's used.
            cache.values_mut().for_each(|e| e.meta.sdk_version = Field::new("cached", Source::FileText));
            (result.plugins[0].meta.sdk_version.clone().unwrap().value, result.changed)
        };
        assert_eq!(version(), ("3.7.9".into(), true));
        assert_eq!(version(), ("cached".into(), false), "nothing to save");
        fs::rename(&on, &off).unwrap();
        assert_eq!(version(), ("cached".into(), true));
        assert_eq!(version(), ("cached".into(), false));
        fs::write(&off, "\0VST 3.8.0 \0VST 3.8.0\0").unwrap();
        assert_eq!(version(), ("3.8.0".into(), true), "an update is read");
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

    /// A link to a folder, as people make them to keep plugins on another drive.
    #[cfg(unix)]
    fn link(target: &Path, at: &Path) {
        std::os::unix::fs::symlink(target, at).unwrap();
    }
    /// A junction, which needs no administrator.
    #[cfg(windows)]
    fn link(target: &Path, at: &Path) {
        // It takes what follows a forward slash for an option.
        let plain = |p: &Path| p.to_string_lossy().replace('/', "\\");
        let done = std::process::Command::new("cmd").args(["/c", "mklink", "/J", &plain(at), &plain(target)]).output().unwrap();
        assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
    }

    #[test]
    fn linked_folders_are_plugin_folders_too() {
        let tmp = tempfile::tempdir().unwrap();
        let base = link_target(tmp.path()).unwrap();
        let (root, drive) = (base.join("VST3"), base.join("Drive"));
        for dir in [root.join("Here/A.vst3"), drive.join("Maker/B.vst3"), drive.join("More/C.vst3")] {
            fs::create_dir_all(dir).unwrap();
        }
        link(&drive.join("Maker"), &root.join("Maker"));
        link(&drive.join("More"), &drive.join("Maker").join("More")); // a link behind a link
        link(&root.join("Here"), &root.join("Again")); // already covered
        link(&root, &drive.join("Maker").join("Loop"));

        let folder = PluginFolder { path: root.clone(), kind: FolderKind::Shared, format: Format::Vst3 };
        let look = || scan(std::slice::from_ref(&folder), &mut MetaCache::default());
        let result = look();
        let names = |r: &ScanResult| r.plugins.iter().map(Plugin::name).collect::<String>();
        assert_eq!((names(&result).as_str(), &result.warnings), ("ABC", &Vec::new()));
        assert_eq!(result.linked.iter().map(|f| &f.path).collect::<Vec<_>>(), [&drive.join("Maker"), &drive.join("More")]);
        assert_eq!(count(std::slice::from_ref(&folder)), 3);

        // Turned off and on again, it stays on its drive and in the list.
        let b = &result.plugins[1];
        let undo = toggle(&b.path, &b.root, true).unwrap().execute().unwrap();
        assert!(drive.join("Maker_DISABLED").join("B.vst3").is_dir());
        let off = look();
        assert!(names(&off) == "ABC" && !off.plugins[1].enabled);
        undo.execute().unwrap();
        assert!(look().plugins[1].enabled && !drive.join("Maker_DISABLED").exists());

        // One that was also added in Settings isn't listed twice.
        let added = PluginFolder { path: drive.join("Maker"), kind: FolderKind::Custom, format: Format::Vst3 };
        assert_eq!(names(&scan(&[folder.clone(), added], &mut MetaCache::default())), "ABC");

        // This one would take in the plugin folder itself.
        link(&base, &root.join("Everything"));
        let result = look();
        assert_eq!((names(&result).as_str(), result.warnings.len()), ("ABC", 1));
    }

    #[test]
    fn a_plugin_folder_can_be_a_link_itself() {
        let tmp = tempfile::tempdir().unwrap();
        let base = link_target(tmp.path()).unwrap();
        let (root, own, drive) = (base.join("VST3"), base.join("own"), base.join("Drive/Plugins"));
        for dir in [drive.join("A.vst3"), drive.join("Sub/B.vst3"), disabled_root(&root).join("C.vst3")] {
            fs::create_dir_all(dir).unwrap();
        }
        link(&drive, &root);
        link(&drive, &own); // both lead to the same place, which is listed once
        let folder = |path: &Path, kind| PluginFolder { path: path.into(), kind, format: Format::Vst3 };
        let folders = [folder(&root, FolderKind::Shared), folder(&own, FolderKind::PerUser)];
        let look = |folders: &[PluginFolder]| scan(folders, &mut MetaCache::default());
        let names = |r: &ScanResult| r.plugins.iter().map(Plugin::name).collect::<String>();

        // C was disabled by an earlier version, and is still there.
        let result = look(&folders);
        assert_eq!((names(&result).as_str(), &result.warnings), ("ABC", &Vec::new()));
        assert!(!result.plugins[2].enabled && copies(&result.plugins).is_empty());

        // Disabled plugins stay on the drive.
        let b = &result.plugins[1];
        toggle(&b.path, &b.root, true).unwrap().execute().unwrap();
        assert!(base.join("Drive/Plugins_DISABLED/Sub/B.vst3").is_dir());
        let result = look(&folders);
        assert!(names(&result) == "ABC" && !result.plugins[1].enabled);

        // Never fewer than before, even if part of it was added in Settings too.
        fs::create_dir_all(drive.join("Sub/D.vst3")).unwrap();
        let added = folder(&drive.join("Sub"), FolderKind::Custom);
        let result = look(&[folders[0].clone(), added]);
        assert!(names(&result).contains('A') && names(&result).contains('D') && result.warnings.is_empty());
    }

    #[test]
    fn a_plugin_enabled_in_both_folders_is_a_duplicate() {
        let tmp = tempfile::tempdir().unwrap();
        let (shared, own) = (tmp.path().join("shared"), tmp.path().join("own"));
        for dir in [shared.join("Acme/A.vst3"), own.join("A.vst3"), own.join("B.vst3")] {
            fs::create_dir_all(dir).unwrap();
        }
        let folder = |path: &Path, kind| PluginFolder { path: path.into(), kind, format: Format::Vst3 };
        let look = |kind| {
            let folders = [folder(&shared, kind), folder(&own, FolderKind::PerUser)];
            copies(&scan(&folders, &mut MetaCache::default()).plugins)
        };
        let (a, b) = (shared.join("Acme/A.vst3"), own.join("A.vst3"));
        assert_eq!(look(FolderKind::Shared), HashMap::from([(a.clone(), b.clone()), (b.clone(), a.clone())]));
        assert!(look(FolderKind::Custom).is_empty(), "it may be for other DAWs");

        // With a disabled copy beside it, that pair comes first.
        let old = disabled_root(&shared).join("Acme/A.vst3");
        fs::create_dir_all(&old).unwrap();
        assert_eq!(look(FolderKind::Shared).get(&a), Some(&old));
        fs::remove_dir_all(&old).unwrap();

        // Disabling one of them settles it.
        toggle(&b, &own, true).unwrap().execute().unwrap();
        assert!(look(FolderKind::Shared).is_empty());

        // The same copy twice, because one is a link.
        fs::remove_dir_all(disabled_root(&own)).unwrap();
        link(&a, &b);
        assert!(look(FolderKind::Shared).is_empty());
    }
}
