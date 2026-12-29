//! Starts the real program the way Windows does after the user approves a change.
//! GitHub's Windows machines run without a prompt, so this covers everything but the click.
#![cfg(windows)]

use pm_core::elevate::run_as_admin;
use pm_core::ops::{ErrorKind, Op, toggle, toggle_replacing};
use pm_core::{FolderKind, PermStatus, perms};
use std::path::Path;
use std::process::Command;

fn icacls(path: &Path, args: &[&str]) {
    let out = Command::new("icacls").arg(path).args(args).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stdout));
}

#[test]
fn administrator_step_moves_repairs_and_undoes() {
    let exe = Path::new(env!("CARGO_BIN_EXE_plugin-manager"));
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("VST3 test");
    let plugin = root.join("uaudio locked.vst3");
    std::fs::create_dir_all(plugin.join("Contents")).unwrap();
    std::fs::write(plugin.join("Contents").join("a.txt"), "x").unwrap();
    icacls(&root, &["/grant", "*S-1-5-32-545:(OI)(CI)(RX)"]);
    // The same permissions as the plugin this was reported with.
    let me = format!("{}:(OI)(CI)F", std::env::var("USERNAME").unwrap());
    icacls(
        &plugin,
        &["/inheritance:r", "/grant:r", "*S-1-5-18:(OI)(CI)F", "*S-1-5-32-544:(OI)(CI)F", &me],
    );
    let status = |p: &Path| perms::check_plugin(p, &root, FolderKind::Custom);
    assert!(status(&plugin).needs_repair());

    let work = tmp.path().join("jobs");
    let ops = [
        Op::RepairPlugin { root: root.clone(), path: plugin.clone() },
        toggle(&plugin, &root, true).unwrap(),
        toggle(&root.join("Missing.vst3"), &root, true).unwrap(),
    ];
    let mut results = run_as_admin(&ops, &work, exe).unwrap();
    assert_eq!(results.pop().unwrap().unwrap_err().kind, ErrorKind::NotFound);
    assert!(!plugin.exists());

    // Undo one at a time, newest first, checking each stage.
    let back = results.pop().unwrap().unwrap();
    run_as_admin(&[back], &work, exe).unwrap().remove(0).unwrap();
    assert_eq!(status(&plugin), PermStatus::Ok);
    let relock = results.pop().unwrap().unwrap();
    run_as_admin(&[relock], &work, exe).unwrap().remove(0).unwrap();
    assert!(status(&plugin).needs_repair());

    assert_eq!(std::fs::read_dir(&work).unwrap().count(), 0, "job files left behind");
}

#[test]
fn administrator_step_replaces_the_other_copy_and_undoes() {
    let exe = Path::new(env!("CARGO_BIN_EXE_plugin-manager"));
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("Avid").join("Audio").join("Plug-Ins");
    let off = pm_core::folders::disabled_root(&root);
    let (new, old) = (root.join("Acme").join("A.aaxplugin"), off.join("A.aaxplugin"));
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&off).unwrap();
    for folder in [&root, &off] {
        icacls(folder, &["/grant", "*S-1-5-32-545:(OI)(CI)(RX)"]);
    }
    for (path, text) in [(&new, "new"), (&old, "old")] {
        std::fs::create_dir_all(path.join("Contents")).unwrap();
        std::fs::write(path.join("Contents").join("version"), text).unwrap();
    }
    let version = |p: &Path| std::fs::read_to_string(p.join("Contents").join("version")).unwrap_or_default();
    let work = tmp.path().join("jobs");

    let op = toggle_replacing(&new, &root, true, &old).unwrap();
    let undo = run_as_admin(&[op], &work, exe).unwrap().remove(0).unwrap();
    assert_eq!(version(&off.join("Acme").join("A.aaxplugin")), "new");
    assert!(!new.exists() && !old.exists());

    run_as_admin(&[undo], &work, exe).unwrap().remove(0).unwrap();
    assert_eq!((version(&new).as_str(), version(&old).as_str()), ("new", "old"));
    // Coming back from the Recycle Bin mustn't leave it locked to one account.
    assert_eq!(perms::check_plugin(&old, &root, FolderKind::Custom), PermStatus::Ok);
}
