//! Made-up plugins for checking the interface on any system. Debug builds only:
//! `cargo run -- --demo` (add a page number, 0 to 2, to open that page, 3 for Settings, or 4 for
//! the first-start screen). Add `--many` for a big library with long names and missing details,
//! `--notice` with a text to show it as a notice, `--update` with `closed`, `open`, `waiting`,
//! `page`, `downloading`, `asking`, `declined` or `failed` for a new version, and `--issues` with `none`, `locked` or
//! `duplicates` to have only those.

use crate::app::{Choice, State};
use pm_core::store::{ExtraFolder, HistoryEntry};
use pm_core::{Field, FolderIssue, FolderKind, Format, Metadata, PermStatus, Plugin, PluginFolder, Source};
use std::path::PathBuf;

pub fn requested() -> Option<i32> {
    let args: Vec<String> = std::env::args().collect();
    let at = args.iter().position(|a| a == "--demo")?;
    Some(args.get(at + 1).and_then(|p| p.parse().ok()).unwrap_or(0))
}

pub fn notice() -> Option<String> {
    value("--notice")
}

pub fn update() -> Option<String> {
    value("--update")
}

fn value(flag: &str) -> Option<String> {
    std::env::args().skip_while(|a| a != flag).nth(1)
}

pub fn fill(s: &mut State) {
    s.permissions_supported = true;
    s.scanned = requested() != Some(4);
    s.available = vec![Format::Vst3, Format::Clap, Format::Aax, Format::Lv2];
    s.settings.formats = Some(vec![Format::Vst3, Format::Clap, Format::Aax]);
    if requested() == Some(4) {
        let found = [(Format::Vst3, 374), (Format::Clap, 21), (Format::Aax, 0), (Format::Lv2, 0)].into();
        s.choosing = Some(Choice { on: vec![Format::Vst3, Format::Clap], found });
    }
    let root = PathBuf::from(r"C:\Program Files\Common Files\VST3");
    let locked = || PermStatus::Locked("Only SYSTEM, Administrators and sam can use it.".into());
    let unreadable = || PermStatus::Locked("This account is not allowed to open it, so some details are missing.".into());
    let rows = [
        ("Amber Tape", "Northlight Audio", "Fx|Distortion", "2.1.0", "3.7.9", PermStatus::Ok, true),
        ("Basin Reverb", "Northlight Audio", "Fx|Reverb", "1.8.3", "3.7.9", PermStatus::Ok, true),
        ("Cobalt Synth", "Ferrous", "Instrument|Synth", "4.0.12", "3.7.11", PermStatus::Ok, true),
        ("Ferrous Comp 76", "Ferrous", "Fx|Dynamics", "1.2.0", "3.6.14", locked(), true),
        ("Glasswing EQ", "Tessellate", "Fx|EQ", "3.10.2", "3.7.4", PermStatus::Ok, true),
        ("Halftone Delay", "Tessellate", "Fx|Delay", "2.0.1", "", PermStatus::Custom, true),
        ("Ironwood Drums", "Ferrous", "Instrument|Drum", "5.3.0", "3.7.8", PermStatus::Ok, false),
        ("lantern_vocal_tune", "Lantern Sound, Inc.", "", "1.0.4", "", unreadable(), true),
        ("Moraine", "Northlight Audio", "Fx|Modulation", "1.1.0", "3.7.9", PermStatus::Ok, true),
        ("Old Mill Limiter", "", "", "", "", PermStatus::Ok, false),
        ("Paperclip", "Tessellate", "Fx|Tools", "0.9.7", "3.8.0", PermStatus::Ok, true),
        ("Quarry Bass", "Ferrous", "Instrument|Synth", "2.2.2", "3.7.11", PermStatus::Ok, true),
    ];
    s.plugins = rows
        .into_iter()
        .map(|(name, vendor, category, version, sdk, perm, enabled)| Plugin {
            path: root.join(format!("{name}.vst3")),
            root: root.clone(),
            format: match name {
                "Basin Reverb" | "Quarry Bass" => Format::Clap,
                "Glasswing EQ" => Format::Aax,
                _ => Format::Vst3,
            },
            folder_kind: FolderKind::Shared,
            enabled,
            meta: Metadata {
                name: None,
                vendor: Field::new(vendor, Source::FileDetails),
                version: Field::new(version, Source::FileDetails),
                category: Field::new(category, Source::ModuleInfo),
                sdk_version: Field::new(sdk, Source::FileText),
                contains: Vec::new(),
            },
            perm,
        })
        .collect();
    // An installer put these back after they were disabled.
    for (name, version) in [("Glasswing EQ", "3.9.0"), ("Halftone Delay", "2.0.0")] {
        let mut old = s.plugins.iter().find(|p| p.name() == name).unwrap().clone();
        old.path = pm_core::folders::disabled_root(&root).join(old.file_name());
        old.enabled = false;
        old.meta.version = Field::new(version, Source::FileDetails);
        s.plugins.push(old);
    }
    // The same plugin installed for every account and for this one.
    for (name, version) in [("Cobalt Synth", "4.0.9"), ("Paperclip", "0.9.7"), ("Halftone Delay Mini", "")] {
        let from = s.plugins.iter().find(|p| name.starts_with(&p.name())).unwrap().clone();
        let own = PathBuf::from(r"C:\Users\sam\AppData\Local\Programs\Common\VST3");
        let shared = Plugin { path: root.join(format!("{name}.vst3")), ..from.clone() };
        if !s.plugins.iter().any(|p| p.path == shared.path) {
            s.plugins.push(shared.clone());
        }
        let meta = Metadata { version: Field::new(version, Source::FileDetails), ..from.meta };
        let path = own.join(shared.file_name());
        s.plugins.push(Plugin { path, root: own, folder_kind: FolderKind::PerUser, meta, perm: PermStatus::NotChecked, ..shared });
    }
    s.linked = vec![PluginFolder { path: r"E:\Instruments\Ferrous".into(), kind: FolderKind::Shared, format: Format::Vst3 }];
    s.existing = s.linked.iter().map(|f| f.path.clone()).collect();
    if std::env::args().any(|a| a == "--many") {
        add_many(s);
        s.settings.folders = vec![ExtraFolder { format: Format::Vst3, path: long_folder() }];
    }
    let only = value("--issues");
    let wanted = |kind: &str| only.as_deref().is_none_or(|o| o == kind);
    if !wanted("duplicates") {
        let copies = pm_core::scan::copies(&s.plugins);
        s.plugins.retain(|p| (p.enabled && p.folder_kind != FolderKind::PerUser) || !copies.contains_key(&p.path));
    }
    if wanted("locked") {
        s.issues = vec![FolderIssue {
            path: root.clone(),
            summary: "Everyone can change or replace your plugins without approval from an administrator.".into(),
            fixable: true,
        }];
        if std::env::args().any(|a| a == "--many") {
            s.issues.push(FolderIssue {
                path: long_folder(),
                summary: "Other accounts on this PC cannot use plugins in this folder.".into(),
                fixable: true,
            });
        }
    } else {
        s.plugins.iter_mut().for_each(|p| p.perm = PermStatus::Ok);
    }
    s.copies = pm_core::scan::copies(&s.plugins);
    s.pending = [root.join("Moraine.vst3"), root.join("Ironwood Drums.vst3")].into();
    s.selection.replace([root.join("Ferrous Comp 76.vst3")]);
    s.history = [
        (1_772_363_200, "Disabled Old Mill Limiter", false),
        (1_778_324_400, "Repaired permissions for Basin Reverb and Paperclip", false),
        (1_794_395_200, "Removed the duplicates of Glasswing EQ, Halftone Delay, Marlowe & Finch Vintage Channel Strip and Tape Machine Collection and 24 more", false),
        (1_796_814_660, "Disabled Quarry Bass", true),
        (1_798_402_800, "Enabled Moraine", true),
    ]
    .map(|(when, label, undone)| HistoryEntry { when, label: label.into(), undo: Vec::new(), undone })
    .into();
}

fn long_folder() -> PathBuf {
    r"D:\Studio Drive\Shared Audio Software\Plugins\Effects and Instruments\Third Party Manufacturers\64-bit\VST3".into()
}

/// About 900 plugins, half of them AAX, with long names, missing details, duplicates and locked files.
fn add_many(s: &mut State) {
    let some: Vec<Plugin> = s.plugins.iter().filter(|p| p.enabled && p.folder_kind != FolderKind::PerUser).cloned().collect();
    let endings = ["", " Pro", " LE", " Vintage Channel Strip and Tape Machine Collection", " 2", " X"];
    let makers = ["Marlowe & Finch Acoustic Instruments Company, Ltd.", "Ferrous", "Ötzi Klangwerkstatt GmbH", ""];
    for i in 0..860 {
        let mut p = some[i / 2 % some.len()].clone();
        let name = format!("{}{}", p.name(), endings[i / 20 % endings.len()]);
        p.format = if i % 2 == 0 { Format::Vst3 } else { Format::Aax };
        p.root = PathBuf::from(r"C:\Program Files\Common Files").join(["VST3", r"Avid\Audio\Plug-Ins"][i % 2]);
        p.path = p.root.join(format!("{name} {}.{}", i / 20, ["vst3", "aaxplugin"][i % 2]));
        if i % 3 == 0 {
            p.meta.vendor = Field::new(makers[i / 3 % makers.len()], Source::FileDetails);
        }
        if i % 11 == 0 {
            p.meta.vendor = Field::new(&format!("Studio {}", i / 11 % 25 + 1), Source::FileDetails);
        }
        if i % 4 == 0 {
            p.meta.version = Field::new("1.2.1.14 (c3a5fb8a34)", Source::FileDetails);
        }
        if i % 9 == 2 {
            p.meta.version = Field::new(["2.117.20240328", "1.7.2+12", "1.0.0RC5", "Release 7 build 12"][i / 9 % 4], Source::FileDetails);
        }
        if i % 5 == 0 {
            p.meta.category = None;
        }
        if i % 7 == 1 {
            let mut old = p.clone();
            old.path = pm_core::folders::disabled_root(&p.root).join(p.file_name());
            old.enabled = false;
            s.plugins.push(old);
        }
        s.plugins.push(p);
    }
}
