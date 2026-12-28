//! Scans plugins that the account running the app has no access to, such as ones that
//! only work for the account that installed them.
#![cfg(windows)]

use pm_core::scan::scan;
use pm_core::store::MetaCache;
use pm_core::{FolderKind, Format, PermStatus, Plugin, PluginFolder};
use std::fs;
use std::path::Path;
use std::process::Command;

fn icacls(path: &Path, args: &[&str]) {
    let out = Command::new("icacls").arg(path).args(args).output().unwrap();
    assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

/// Leaves only Windows itself and Guests, which the account running the test isn't in.
/// The test account is an administrator, so that group is left out too.
fn shut_out(path: &Path) {
    let inherit = if path.is_dir() { "(OI)(CI)" } else { "" };
    let system = format!("*S-1-5-18:{inherit}F");
    let other = format!("*S-1-5-32-546:{inherit}F");
    icacls(path, &["/inheritance:r", "/grant:r", &system, &other]);
}

#[test]
fn plugins_this_account_cannot_open_are_still_listed() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("Plugins");
    let bundle = |name: &str| {
        let contents = root.join(name).join("Contents");
        fs::create_dir_all(contents.join("Resources")).unwrap();
        fs::create_dir_all(contents.join("x86_64-win")).unwrap();
        fs::write(contents.join("x86_64-win").join(name), "x").unwrap();
        fs::write(contents.join("Resources/moduleinfo.json"), r#"{"Factory Info":{"Vendor":"Acme"}}"#).unwrap();
        root.join(name)
    };
    let whole = bundle("Whole.vst3");
    let part = bundle("Part.vst3");
    let single = root.join("Single.clap");
    fs::write(&single, "x").unwrap();
    let lv2 = root.join("Old.lv2");
    fs::create_dir_all(&lv2).unwrap();
    fs::write(lv2.join("manifest.ttl"), "<urn:a> a <http://lv2plug.in/ns/lv2core#Plugin> .").unwrap();
    icacls(&root, &["/grant", "*S-1-5-32-545:(OI)(CI)(RX)"]);

    let folders = [Format::Vst3, Format::Clap, Format::Lv2]
        .map(|format| PluginFolder { path: root.clone(), kind: FolderKind::Shared, format });
    let mut cache = MetaCache::default();
    let locked = [whole.clone(), part.join(r"Contents\x86_64-win\Part.vst3"), single, lv2];
    locked.iter().for_each(|p| shut_out(p));
    assert!(fs::read_dir(&whole).is_err() && fs::read(&locked[1]).is_err(), "not shut out");

    let found = scan(&folders, &mut cache);
    let summary = |plugins: &[Plugin]| -> Vec<(String, bool, Option<String>)> {
        plugins
            .iter()
            .map(|p| {
                let vendor = p.meta.vendor.as_ref().map(|v| v.value.clone());
                (p.path.file_name().unwrap().to_string_lossy().into(), p.perm.needs_repair(), vendor)
            })
            .collect()
    };
    let acme = || Some("Acme".to_string());
    println!("{:?}", found.plugins.iter().map(|p| (p.name(), &p.perm)).collect::<Vec<_>>());
    assert!(found.warnings.is_empty(), "{:?}", found.warnings);
    assert_eq!(
        summary(&found.plugins),
        [
            ("Old.lv2".into(), true, None),
            ("Part.vst3".into(), true, acme()),
            ("Single.clap".into(), true, None),
            ("Whole.vst3".into(), true, None),
        ]
    );

    // Once repaired, the missing details appear, even though the files themselves are unchanged.
    locked.iter().for_each(|p| icacls(p, &["/reset"]));
    let found = scan(&folders, &mut cache);
    assert!(found.plugins.iter().all(|p| p.perm == PermStatus::Ok), "{:?}", summary(&found.plugins));
    assert_eq!(summary(&found.plugins)[3], ("Whole.vst3".into(), false, acme()));
}
