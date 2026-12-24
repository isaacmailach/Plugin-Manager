//! Made-up plugins for checking the interface on any system. Debug builds only:
//! `cargo run -- --demo` (add a page number, 0 to 3, to open that page).

use crate::app::State;
use pm_core::store::HistoryEntry;
use pm_core::{Field, FolderIssue, FolderKind, Metadata, PermStatus, Plugin, Source};
use std::path::PathBuf;

pub fn requested() -> Option<i32> {
    let args: Vec<String> = std::env::args().collect();
    let at = args.iter().position(|a| a == "--demo")?;
    Some(args.get(at + 1).and_then(|p| p.parse().ok()).unwrap_or(0))
}

pub fn fill(s: &mut State) {
    s.permissions_supported = true;
    let root = PathBuf::from(r"C:\Program Files\Common Files\VST3");
    let locked = || PermStatus::Locked("Only SYSTEM, Administrators and sam can use it.".into());
    let rows = [
        ("Amber Tape", "Northlight Audio", "Fx|Distortion", "2.1.0", "3.7.9", PermStatus::Ok, true),
        ("Basin Reverb", "Northlight Audio", "Fx|Reverb", "1.8.3", "3.7.9", PermStatus::Ok, true),
        ("Cobalt Synth", "Ferrous", "Instrument|Synth", "4.0.12", "3.7.11", PermStatus::Ok, true),
        ("Ferrous Comp 76", "Ferrous", "Fx|Dynamics", "1.2.0", "3.6.14", locked(), true),
        ("Glasswing EQ", "Tessellate", "Fx|EQ", "3.10.2", "3.7.4", PermStatus::Ok, true),
        ("Halftone Delay", "Tessellate", "Fx|Delay", "2.0.1", "", PermStatus::Custom, true),
        ("Ironwood Drums", "Ferrous", "Instrument|Drum", "5.3.0", "3.7.8", PermStatus::Ok, false),
        ("lantern_vocal_tune", "Lantern Sound, Inc.", "", "1.0.4", "", locked(), true),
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
    s.original = s.plugins.iter().map(|p| (p.path.clone(), p.meta.clone())).collect();
    s.issues = vec![FolderIssue {
        path: root.clone(),
        summary: "Everyone can change or replace your plugins without an administrator's approval.".into(),
        fixable: true,
    }];
    s.pending = [root.join("Moraine.vst3"), root.join("Ironwood Drums.vst3")].into();
    s.selection.replace([root.join("Ferrous Comp 76.vst3")]);
    s.history = [("Disabled Old Mill Limiter", false), ("Repaired permissions for Basin Reverb and Paperclip", false), ("Disabled Quarry Bass", true)]
        .into_iter()
        .enumerate()
        .map(|(i, (label, undone))| HistoryEntry {
            when: 1_797_900_000 + i as u64 * 4000,
            label: label.into(),
            undo: Vec::new(),
            undone,
        })
        .collect();
}
