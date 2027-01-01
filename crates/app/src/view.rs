//! Turns the app's state into the words and rows on screen.

use crate::app::{Keep, STATUSES, State, update_model};
use crate::{Api, AskItem, Details, FolderRow, FormatRow, HistoryRow, Group, InfoLine, IssueRow, PluginRow, RepairRow, VendorRow};
use chrono::{Local, TimeZone};
use pm_core::format::is_32bit_folder;
use pm_core::ops::Op;
use pm_core::{Field, FolderKind, Format, PermStatus, Plugin, pretty_category};
use slint::{Model, ModelRc, SharedString, VecModel};
use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::path::Path;

const ALL_VENDORS: &str = "All manufacturers";
const NO_VENDOR: &str = "No manufacturer";

pub fn text(field: &Option<Field>) -> String {
    field.as_ref().map(|f| f.value.clone()).unwrap_or_default()
}

pub fn category(p: &Plugin) -> String {
    pretty_category(&text(&p.meta.category))
}

/// "1.2.1.14" of "1.2.1.14 (c3a5fb8a34)", for the list. The details and the export have all of it.
fn short_version(all: &str) -> &str {
    let first = all.split_whitespace().next().unwrap_or_default();
    if first.starts_with(|c: char| c.is_ascii_digit()) { first } else { all }
}

/// Compares text the way people do: ignoring case, and with "10" after "9".
pub fn natural(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a.chars().peekable(), b.chars().peekable());
    let number = |it: &mut std::iter::Peekable<std::str::Chars>| {
        let mut n = 0u64;
        while let Some(d) = it.peek().and_then(|c| c.to_digit(10)) {
            n = n.saturating_mul(10).saturating_add(d as u64);
            it.next();
        }
        n
    };
    loop {
        let order = match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, _) => return Ordering::Less,
            (_, None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                number(&mut a).cmp(&number(&mut b))
            }
            (Some(x), Some(y)) => {
                a.next();
                b.next();
                if x.is_ascii() && y.is_ascii() {
                    x.to_ascii_lowercase().cmp(&y.to_ascii_lowercase())
                } else {
                    x.to_lowercase().cmp(y.to_lowercase())
                }
            }
        };
        if order != Ordering::Equal {
            return order;
        }
    }
}

/// "A", "A and B", or "A, B and 4 more".
pub fn list(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [a] => a.clone(),
        [a, b] => format!("{a} and {b}"),
        [a, b, c] => format!("{a}, {b} and {c}"),
        [a, b, rest @ ..] => format!("{a}, {b} and {} more", rest.len()),
    }
}

pub fn op_name(op: &Op) -> String {
    let path = match op {
        Op::Move { from, .. } => from,
        Op::RepairPlugin { path, .. } => path,
        Op::RepairFolder { root } => return root.display().to_string(),
        Op::RestorePermissions { root, backups } => backups.first().map_or(root, |b| &b.path),
        Op::Recycle { path, .. } | Op::Restore { path, .. } => path,
        Op::Steps(steps) => return steps.first().map(op_name).unwrap_or_default(),
        Op::Unknown(_) => return "Unknown change".into(),
    };
    path.file_stem().unwrap_or_default().to_string_lossy().into_owned()
}

/// "Keep 2.1 (enabled), remove 2.0 (disabled)", for choosing between two copies. If the kept
/// one also changes sides: "Disable 2.1, remove …". If both are enabled, it says who they're for.
pub fn keeping(kept: &Plugin, removed: &Plugin, switching: bool) -> AskItem {
    let twice = kept.enabled && removed.enabled;
    let say = |p: &Plugin, note: &str| {
        let state = match p.enabled {
            true if twice => whose(p),
            true => "enabled",
            false => "disabled",
        };
        match text(&p.meta.version) {
            v if v.is_empty() && twice => format!("the copy for {state}"),
            v if v.is_empty() => format!("the {state} copy"),
            v => format!("{v} ({state}{note})"),
        }
    };
    let a = text(&kept.meta.version);
    let newer = compare_versions(kept, removed) == Some(Ordering::Less);
    let keep = match (switching, a.is_empty()) {
        (false, _) => format!("Keep {}", say(kept, "")),
        (true, blank) => {
            let verb = if kept.enabled { "Disable" } else { "Enable" };
            let what = if blank { say(kept, "") } else { a };
            format!("{verb} {what}")
        }
    };
    let detail = format!("{keep}, remove {}", say(removed, if newer { ", newer" } else { "" }));
    AskItem { name: kept.name().into(), detail: detail.into() }
}

/// Who can use a plugin, going by its folder.
fn whose(p: &Plugin) -> &'static str {
    if p.folder_kind == FolderKind::PerUser { "your account" } else { "all accounts" }
}

/// Whether the first is older or newer, or nothing if either version is missing.
pub fn compare_versions(a: &Plugin, b: &Plugin) -> Option<Ordering> {
    // "2.0" and "2.0.0" are the same version.
    let short = |p: &Plugin| {
        let mut v = text(&p.meta.version);
        while let Some(rest) = v.strip_suffix(".0") {
            v = rest.to_string();
        }
        v
    };
    let (a, b) = (short(a), short(b));
    (!a.is_empty() && !b.is_empty()).then(|| natural(&a, &b))
}

/// What happens to each pair with the current choice.
pub fn resolving(s: &State) -> Vec<AskItem> {
    let mut items: Vec<AskItem> = s
        .resolved()
        .into_iter()
        .map(|(kept, removed)| {
            let mut item = keeping(kept, removed, false);
            let twice = kept.enabled && removed.enabled;
            if (s.keep == Keep::Newer || twice) && compare_versions(kept, removed) == Some(Ordering::Equal) {
                let which = if twice { format!("copy for {}", whose(kept)) } else { "enabled copy".into() };
                item.detail = format!("Same version ({}), keep the {which}", text(&kept.meta.version)).into();
            }
            item
        })
        .collect();
    items.sort_by(|a, b| natural(&a.name, &b.name));
    items
}

/// The changes that haven't been applied.
pub fn waiting(s: &State) -> Vec<AskItem> {
    let mut items: Vec<AskItem> = s
        .plugins
        .iter()
        .filter(|p| s.pending.contains(&p.path))
        .map(|p| AskItem { name: p.name().into(), detail: if p.enabled { "Disable" } else { "Enable" }.into() })
        .collect();
    items.sort_by(|a, b| natural(&a.name, &b.name));
    if items.len() > MOST {
        let more = items.len() - MOST;
        items.truncate(MOST);
        items.push(AskItem { name: format!("and {more} more").into(), detail: Default::default() });
    }
    items
}

/// The plugin list as a spreadsheet file.
pub fn csv(plugins: &[&Plugin]) -> String {
    let cell = |s: &str| {
        if s.contains([',', '"', '\n', '\r']) { format!("\"{}\"", s.replace('"', "\"\"")) } else { s.to_string() }
    };
    let head = ["Name", "Manufacturer", "Category", "Version", "VST version", "Format", "Enabled", "File"];
    // Excel only reads accents correctly when the file starts with this mark.
    let mut out = format!("\u{feff}{}\r\n", head.join(","));
    for p in plugins {
        let row = [
            p.name(),
            text(&p.meta.vendor),
            category(p),
            text(&p.meta.version),
            text(&p.meta.sdk_version),
            p.format.label().to_string(),
            if p.enabled { "Yes" } else { "No" }.to_string(),
            p.path.display().to_string(),
        ];
        out += &row.iter().map(|s| cell(s)).collect::<Vec<_>>().join(",");
        out += "\r\n";
    }
    out
}

fn model<T: Clone + 'static>(rows: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(rows))
}

pub fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// The manufacturer menu, narrowed down by its search box.
fn vendor_rows(s: &State) -> Vec<VendorRow> {
    let mut counts: BTreeMap<String, i32> = BTreeMap::new();
    for p in &s.plugins {
        *counts.entry(text(&p.meta.vendor)).or_default() += 1;
    }
    let blank = counts.remove("").unwrap_or(0);
    let row = |label: &str, name: &str, kind, count| VendorRow {
        label: label.into(),
        name: name.into(),
        kind,
        count,
        active: match kind {
            0 => s.vendor.is_none(),
            _ => s.vendor.as_deref() == Some(name),
        },
    };
    let query = s.vendor_search.trim().to_lowercase();
    let mut names: Vec<(String, i32)> =
        counts.into_iter().filter(|(name, _)| name.to_lowercase().contains(&query)).collect();
    // Names that begin with what was typed come first.
    names.sort_by(|a, b| {
        let later = |n: &str| !n.to_lowercase().starts_with(&query);
        later(&a.0).cmp(&later(&b.0)).then_with(|| natural(&a.0, &b.0))
    });
    let mut rows = Vec::new();
    if query.is_empty() {
        rows.push(row(ALL_VENDORS, "", 0, s.plugins.len() as i32));
        if blank > 0 {
            rows.push(row(NO_VENDOR, "", 1, blank));
        }
    }
    rows.extend(names.iter().map(|(name, count)| row(name, name, 2, *count)));
    rows
}

/// How many names are worth listing. More would take a while to show.
const MOST: usize = 100;

/// What the panel says when several plugins are selected.
pub fn group(s: &State) -> Group {
    let chosen: Vec<&Plugin> = s.on_show(|p| s.selection.contains(p));
    let mut names: Vec<String> = chosen.iter().take(MOST).map(|p| p.name()).collect();
    if chosen.len() > MOST {
        names.push(format!("and {} more", chosen.len() - MOST));
    }
    Group {
        count: s.selection.len() as i32,
        names: names.join("\n").into(),
        can_enable: chosen.iter().any(|p| {
            !s.will_be_enabled(p) && !s.in_the_way(p).is_some_and(|c| s.selection.contains(&c.path))
        }),
        can_disable: chosen.iter().any(|p| s.will_be_enabled(p)),
        locked: chosen.iter().filter(|p| p.perm.needs_repair()).count() as i32,
        keepable: s.keepable().len() as i32,
    }
}

/// What follows "Locked" in the Status column, or stands there alone: "Duplicate, 32-bit", or
/// whichever of those apply.
fn status(s: &State, p: &Plugin) -> String {
    let notes = [
        (s.copies.contains_key(&p.path), "duplicate"),
        (is_32bit_folder(&p.root), "32-bit"),
    ];
    let text = notes.iter().filter(|n| n.0).map(|n| n.1).collect::<Vec<_>>().join(", ");
    if p.perm.needs_repair() && !text.is_empty() {
        return format!(", {text}");
    }
    let mut letters = text.chars();
    letters.next().map(|c| c.to_uppercase().chain(letters).collect()).unwrap_or_default()
}

fn refresh_panel(api: &Api, s: &State) {
    api.set_group(group(s));
    if let Some(p) = s.selection.single().and_then(|p| s.find(p)) {
        api.set_details(details(p, s.other_copy(p)));
    }
}

/// After only the selection changed. Much quicker than `refresh`, so the list keeps up while an
/// arrow key is held down.
pub fn refresh_selection(api: &Api, s: &State) {
    let current = s.selection.current(&s.shown);
    let rows = api.get_plugins();
    for (i, path) in s.shown.iter().enumerate() {
        let marks = (s.selection.contains(path), current == Some(i));
        if let Some(row) = rows.row_data(i).filter(|r| (r.selected, r.current) != marks) {
            rows.set_row_data(i, PluginRow { selected: marks.0, current: marks.1, ..row });
        }
    }
    refresh_panel(api, s);
}

pub fn refresh(api: &Api, s: &State) {
    let current = s.selection.current(&s.shown);
    let rows = s
        .on_show(|_| true)
        .into_iter()
        .enumerate()
        .map(|(i, p)| {
            let changed = s.pending.contains(&p.path);
            PluginRow {
                path: p.path.to_string_lossy().as_ref().into(),
                name: p.name().into(),
                file: p.file_name().into(),
                vendor: text(&p.meta.vendor).into(),
                category: category(p).into(),
                version: short_version(&text(&p.meta.version)).into(),
                version_all: text(&p.meta.version).into(),
                vst: text(&p.meta.sdk_version).into(),
                format: p.format.short_label().into(),
                enabled: s.will_be_enabled(p),
                changed,
                locked: p.perm.needs_repair(),
                status: status(s, p).into(),
                selected: s.selection.contains(&p.path),
                current: current == Some(i),
            }
        })
        .collect::<Vec<_>>();
    let shown = rows.len();
    if let Some(m) = update_model(api.get_plugins(), rows) {
        api.set_plugins(m);
    }

    let total = s.plugins.len();
    let off = s.plugins.iter().filter(|p| !p.enabled).count();
    let mut summary = format!("{total} installed, {off} disabled");
    if shown != total {
        summary = format!("{shown} shown of {summary}");
    }
    api.set_summary(summary.into());
    api.set_nothing_installed(total == 0);
    api.set_sort_column(s.sort.0);
    api.set_sort_down(s.sort.1);

    let enabling = s.plugins.iter().filter(|p| !p.enabled && s.pending.contains(&p.path)).count();
    let disabling = s.pending.len() - enabling;
    let mut parts = Vec::new();
    if enabling > 0 {
        parts.push(format!("Enable {}", count(enabling, "plugin", "plugins")));
    }
    if disabling > 0 {
        parts.push(format!("Disable {}", count(disabling, "plugin", "plugins")));
    }
    api.set_pending(s.pending.len() as i32);
    api.set_pending_text(parts.join(", ").replace(", Disable", ", disable").into());

    refresh_panel(api, s);
    if let Some(m) = update_model(api.get_vendors(), vendor_rows(s)) {
        api.set_vendors(m);
    }
    let label = match s.vendor.as_deref() {
        None => ALL_VENDORS,
        Some("") => NO_VENDOR,
        Some(name) => name,
    };
    api.set_vendor_label(label.into());
    // Like the manufacturer menu's, these count every plugin, whatever the other filters are.
    let statuses = (0..STATUSES).map(|i| s.plugins.iter().filter(|p| s.has_status(p, i)).count() as i32).collect();
    if let Some(m) = update_model(api.get_status_counts(), statuses) {
        api.set_status_counts(m);
    }
    api.set_duplicated(s.duplicated().len() as i32);

    let row = |p: &Plugin, detail: &str| RepairRow {
        path: p.path.to_string_lossy().as_ref().into(),
        name: p.name().into(),
        detail: detail.into(),
    };
    let (mut locked, mut custom) = (Vec::new(), Vec::new());
    for p in &s.plugins {
        match &p.perm {
            PermStatus::Locked(why) => locked.push(row(p, why)),
            PermStatus::Custom => custom.push(row(p, "")),
            _ => {}
        }
    }
    api.set_permissions_supported(s.permissions_supported);
    api.set_include_32bit(s.settings.include_32bit);
    api.set_attention(if s.scanned { (locked.len() + s.issues.len()) as i32 } else { -1 });
    api.set_locked_plugins(model(locked));
    api.set_custom_plugins(model(custom));
    api.set_issues(model(
        s.issues
            .iter()
            .map(|i| IssueRow {
                path: i.path.to_string_lossy().as_ref().into(),
                parent: split_path(&i.path).0,
                last: split_path(&i.path).1,
                summary: i.summary.as_str().into(),
                fixable: i.fixable,
            })
            .collect(),
    ));

    let latest = s.history.iter().rposition(|h| !h.undone);
    api.set_history(model(
        s.history
            .iter()
            .enumerate()
            .rev()
            .map(|(i, h)| HistoryRow {
                index: i as i32,
                label: h.label.as_str().into(),
                date: when(h.when, "%d %b %Y"),
                time: when(h.when, "%H:%M"),
                can_undo: latest == Some(i),
                undone: h.undone,
            })
            .collect(),
    ));

    refresh_formats(api, s);
}

fn refresh_formats(api: &Api, s: &State) {
    let on = s.choosing.as_ref().map_or_else(|| s.formats(), |c| c.on.clone());
    api.set_choosing(s.choosing.is_some());
    api.set_can_continue(!on.is_empty());
    let rows = s
        .available
        .iter()
        .map(|format| FormatRow {
            id: Format::ALL.iter().position(|f| f == format).unwrap_or(0) as i32,
            name: format.label().into(),
            about: format.about().into(),
            on: on.contains(format),
            found: s
                .choosing
                .as_ref()
                .and_then(|c| c.found.get(format))
                .map_or(String::new(), |n| if *n == 0 { "None found".into() } else { format!("{n} found") })
                .into(),
            folders: model(folder_rows(s, *format)),
        })
        .collect();
    if let Some(m) = update_model(api.get_formats(), rows) {
        api.set_formats(m);
    }

    let formats = s.formats();
    api.set_many_formats(formats.len() > 1);
    let mut options: Vec<SharedString> = vec!["All formats".into()];
    options.extend(formats.iter().map(|f| SharedString::from(f.label())));
    if !api.get_format_options().iter().eq(options.iter().cloned()) {
        api.set_format_options(model(options));
    }
    let mut counts = vec![s.plugins.len() as i32];
    counts.extend(formats.iter().map(|f| s.plugins.iter().filter(|p| p.format == *f).count() as i32));
    if let Some(m) = update_model(api.get_format_counts(), counts) {
        api.set_format_counts(m);
    }
    let index = s.format.and_then(|f| formats.iter().position(|x| *x == f)).map_or(0, |i| i + 1);
    api.set_format_index(index as i32);
}

/// `C:\Audio` and `\VST3`, so the last folder stays readable when a long path is cut short.
fn split_path(path: &Path) -> (SharedString, SharedString) {
    let path = path.to_string_lossy();
    let (parent, last) = path.split_at(path.trim_end_matches(['\\', '/']).rfind(['\\', '/']).unwrap_or(0));
    (parent.into(), last.into())
}

/// The first folders of a path, as many as fit in this share of its width, then "…". Goes by the
/// number of letters, so it leaves some room for wide ones. The drive always stays.
pub fn short_path(path: &str, share: f32) -> String {
    let fits = (path.chars().count() as f32 * share * 0.9) as usize;
    let ends: Vec<usize> = path.match_indices(['\\', '/']).map(|(i, _)| i + 1).filter(|i| *i > 1).collect();
    let end = ends.iter().rev().find(|i| path[..**i].chars().count() < fits).or(ends.first());
    end.map_or_else(|| path.to_string(), |i| format!("{}…", &path[..*i]))
}

fn folder_rows(s: &State, format: Format) -> Vec<FolderRow> {
    let linked = s.linked.iter().filter(|f| f.format == format && s.formats().contains(&format));
    let own = s.folders_of(format, s.settings.include_32bit);
    own.iter()
        .map(|f| (f, false))
        .chain(linked.map(|f| (f, true)))
        .map(|(f, linked)| {
            let found = s.plugins.iter().filter(|p| p.root == f.path && p.format == format).count();
            let state = if found > 0 || s.existing.contains(&f.path) {
                count(found, "plugin", "plugins")
            } else {
                "folder missing".into()
            };
            let note = match f.kind {
                _ if linked => format!("Linked folder, {state}"),
                FolderKind::Shared => format!("All accounts, {state}"),
                FolderKind::PerUser => format!("Your account, {state}"),
                // Its remove button already says that it was added.
                FolderKind::Custom => state.replacen("folder", "Folder", 1),
            };
            FolderRow {
                path: f.path.to_string_lossy().as_ref().into(),
                parent: split_path(&f.path).0,
                last: split_path(&f.path).1,
                note: note.into(),
                removable: f.kind == FolderKind::Custom && !linked,
            }
        })
        .collect()
}

fn when(seconds: u64, format: &str) -> SharedString {
    let time = Local.timestamp_opt(seconds as i64, 0).single();
    time.map(|t| t.format(format).to_string()).unwrap_or_default().into()
}

/// Makes a long path wrap after its separators instead of in the middle of a name.
fn breakable(path: &str) -> String {
    let part = |part: &str| match part.chars().count() {
        0..=36 => part.replace(' ', "\u{a0}") + "\u{200b}",
        _ => part.to_string(), // longer than a line, so it has to break somewhere
    };
    path.split_inclusive(['\\', '/']).map(part).collect()
}

fn details(p: &Plugin, other: Option<&Plugin>) -> Details {
    let line = |label: &str, value: String| InfoLine { label: label.into(), value: value.into() };
    let m = &p.meta;
    let mut lines = vec![
        line("Manufacturer", text(&m.vendor)),
        line("Category", category(p)),
        line("Plugin version", text(&m.version)),
    ];
    if p.format == Format::Vst3 {
        lines.insert(3, line("VST version", text(&m.sdk_version)));
    }
    if !m.contains.is_empty() && m.category.is_none() {
        lines.remove(1);
    }
    // Only worth mentioning when something is wrong.
    let problem = match &p.perm {
        PermStatus::Locked(why) => why.clone(),
        _ => String::new(),
    };
    let copy = other.map_or(String::new(), |o| {
        let state = if o.enabled { "enabled" } else { "disabled" };
        match text(&o.meta.version) {
            v if o.enabled && p.enabled => {
                let version = if v.is_empty() { "Its version is unknown.".into() } else { format!("That copy is version {v}.") };
                format!("Also enabled for {}. {version}", whose(o))
            }
            v if v.is_empty() => format!("The other copy is {state}. Its version is unknown."),
            v => format!("The other copy is version {v}, {state}."),
        }
    });
    Details {
        path: p.path.to_string_lossy().as_ref().into(),
        name: p.name().into(),
        subtitle: format!("{}, {}", p.format.label(), if p.enabled { "enabled" } else { "disabled" }).into(),
        lines: model(lines),
        file: breakable(&p.path.display().to_string()).into(),
        contains: m.contains.join(", ").into(),
        problem: problem.into(),
        copy: copy.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_shows_the_number_of_a_version() {
        assert_eq!(short_version("1.2.1.14 (c3a5fb8a34)"), "1.2.1.14");
        for whole in ["2.117.20240328", "1.7.2+12", "1.0.0RC5", "Release 7 b", ""] {
            assert_eq!(short_version(whole), whole);
        }
    }

    #[test]
    fn versions_sort_like_numbers() {
        assert_eq!(natural("3.10", "3.9"), Ordering::Greater);
        assert_eq!(natural("pro-q", "Pro-Q"), Ordering::Equal);
        assert_eq!(natural("a", "ab"), Ordering::Less);
    }

    #[test]
    fn choosing_a_copy_is_spelled_out() {
        let add = |enabled, version: &str| Plugin {
            path: "/VST3/A.vst3".into(),
            format: Format::Vst3,
            root: "/VST3".into(),
            folder_kind: FolderKind::Shared,
            enabled,
            meta: pm_core::Metadata {
                version: Field::new(version, pm_core::Source::FileText),
                ..Default::default()
            },
            perm: PermStatus::Ok,
        };
        let (on, off) = (add(true, "3.10"), add(false, "3.9"));
        let say = |a: &Plugin, b: &Plugin, switching| keeping(a, b, switching).detail.to_string();
        assert_eq!(say(&on, &off, true), "Disable 3.10, remove 3.9 (disabled)");
        assert_eq!(say(&off, &on, false), "Keep 3.9 (disabled), remove 3.10 (enabled, newer)");
        // Both enabled, in different folders.
        let own = |version| Plugin { folder_kind: FolderKind::PerUser, ..add(true, version) };
        assert_eq!(say(&on, &own("3.9"), false), "Keep 3.10 (all accounts), remove 3.9 (your account)");
        assert_eq!(say(&own(""), &on, false), "Keep the copy for your account, remove 3.10 (all accounts)");
        assert_eq!(say(&add(false, ""), &on, true), "Enable the disabled copy, remove 3.10 (enabled)");
    }

    #[test]
    fn spreadsheet_survives_awkward_names() {
        let p = Plugin {
            path: "/VST3/A.vst3".into(),
            format: Format::Vst3,
            root: "/VST3".into(),
            folder_kind: FolderKind::Shared,
            enabled: true,
            meta: pm_core::Metadata {
                name: Field::new("The \"Big\" One", pm_core::Source::FileText),
                vendor: Field::new("Acme, Inc.", pm_core::Source::FileText),
                ..Default::default()
            },
            perm: PermStatus::Ok,
        };
        let text = csv(&[&p]);
        let row = text.lines().nth(1).unwrap();
        assert_eq!(row, r#""The ""Big"" One","Acme, Inc.",,,,VST3,Yes,/VST3/A.vst3"#);
    }

    #[test]
    fn paths_keep_their_last_folder() {
        let split = |p: &str| split_path(Path::new(p));
        assert_eq!(split(r"C:\Audio\VST3"), (r"C:\Audio".into(), r"\VST3".into()));
        assert_eq!(split("/usr/lib/vst3/"), ("/usr/lib".into(), "/vst3/".into()));
        assert_eq!(split("VST3"), ("".into(), "VST3".into()));
        assert_eq!(split(r"C:\"), ("".into(), r"C:\".into()));
    }

    #[test]
    fn long_paths_lose_whole_folders() {
        let path = r"D:\Studio Drive\Shared Software\Plugins";
        assert_eq!(short_path(path, 0.95), r"D:\Studio Drive\Shared Software\…");
        assert_eq!(short_path(path, 0.6), r"D:\Studio Drive\…");
        assert_eq!(short_path(path, 0.0), r"D:\…");
        assert_eq!(short_path("/Volumes/Drive/VST3", 0.7), "/Volumes/…");
        assert_eq!(short_path("Folder", 0.5), "Folder");
    }

    #[test]
    fn long_lists_are_shortened() {
        let names: Vec<String> = ["A", "B", "C", "D"].map(String::from).to_vec();
        assert_eq!(list(&names[..2]), "A and B");
        assert_eq!(list(&names[..3]), "A, B and C");
        assert_eq!(list(&names), "A, B and 2 more");
    }
}
