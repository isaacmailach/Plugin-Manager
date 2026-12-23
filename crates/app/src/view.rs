//! Turns the app's state into the words and rows on screen.

use crate::app::{State, update_model};
use crate::{Api, Details, FolderRow, HistoryRow, InfoLine, IssueRow, PluginRow, RepairRow};
use chrono::{Local, TimeZone};
use pm_core::ops::Op;
use pm_core::{Field, FolderKind, PermStatus, Plugin, pretty_category};
use slint::{Model, ModelRc, SharedString, VecModel};
use std::cmp::Ordering;

pub const ALL_VENDORS: &str = "All manufacturers";

pub fn text(field: &Option<Field>) -> String {
    field.as_ref().map(|f| f.value.clone()).unwrap_or_default()
}

pub fn category(p: &Plugin) -> String {
    pretty_category(&text(&p.meta.category))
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
                x.to_lowercase().cmp(y.to_lowercase())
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
    };
    path.file_stem().unwrap_or_default().to_string_lossy().into_owned()
}

fn model<T: Clone + 'static>(rows: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(rows))
}

fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

fn permission_words(status: &PermStatus) -> (&'static str, String) {
    match status {
        PermStatus::Ok => ("Permissions are fine", "Works for every account on this PC.".into()),
        PermStatus::Locked(why) => (
            "Locked",
            format!("{why} Other accounts can't, unless their DAW runs as administrator."),
        ),
        PermStatus::Custom => (
            "Has its own permissions",
            "Works for every account, but won't follow changes to your VST3 folder's permissions.".into(),
        ),
        PermStatus::NotChecked => ("", String::new()),
    }
}

/// Updates the manufacturer menu. Returns true if it changed, which also resets the
/// menu to its first option, so the caller must clear the filter to match.
pub fn refresh_vendors(api: &Api, s: &State) -> bool {
    let mut vendors: Vec<String> =
        s.plugins.iter().map(|p| text(&p.meta.vendor)).filter(|v| !v.is_empty()).collect();
    vendors.sort_by(|a, b| natural(a, b).then_with(|| a.cmp(b)));
    vendors.dedup();
    let mut options: Vec<SharedString> = vec![ALL_VENDORS.into()];
    options.extend(vendors.into_iter().map(SharedString::from));
    let changed = !api.get_vendors().iter().eq(options.iter().cloned());
    if changed {
        api.set_vendors(model(options));
    }
    changed
}

pub fn refresh(api: &Api, s: &State) {
    let rows = s
        .visible()
        .into_iter()
        .map(|p| {
            let changed = s.pending.contains(&p.path);
            PluginRow {
                path: p.path.to_string_lossy().as_ref().into(),
                name: p.name().into(),
                file: p.file_name().into(),
                vendor: text(&p.meta.vendor).into(),
                category: category(p).into(),
                version: text(&p.meta.version).into(),
                vst: text(&p.meta.sdk_version).into(),
                enabled: p.enabled != changed,
                changed,
                locked: p.perm.needs_repair(),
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
    api.set_pending_text(parts.join("   ·   ").into());

    let selected = s.selected.as_ref().and_then(|p| s.find(p));
    api.set_has_details(selected.is_some());
    if let Some(p) = selected {
        api.set_details(details(p));
    }

    let mut repairs: Vec<RepairRow> = s
        .plugins
        .iter()
        .filter(|p| matches!(p.perm, PermStatus::Locked(_) | PermStatus::Custom))
        .map(|p| RepairRow {
            path: p.path.to_string_lossy().as_ref().into(),
            name: p.name().into(),
            detail: match &p.perm {
                PermStatus::Locked(why) => why.into(),
                other => permission_words(other).1.into(),
            },
            locked: p.perm.needs_repair(),
        })
        .collect();
    repairs.sort_by_key(|r| !r.locked);
    let locked = repairs.iter().filter(|r| r.locked).count();
    api.set_permissions_supported(s.permissions_supported);
    api.set_locked_count(locked as i32);
    api.set_attention((locked + s.issues.len()) as i32);
    api.set_repairs(model(repairs));
    api.set_issues(model(
        s.issues
            .iter()
            .map(|i| IssueRow {
                path: i.path.to_string_lossy().as_ref().into(),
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
                when: when(h.when).into(),
                can_undo: latest == Some(i),
                undone: h.undone,
            })
            .collect(),
    ));

    api.set_folders(model(
        s.folders()
            .iter()
            .map(|f| {
                let found = s.plugins.iter().filter(|p| p.root == f.path).count();
                let kind = match f.kind {
                    FolderKind::Shared => "Shared by every account",
                    FolderKind::PerUser => "Only for your account",
                    FolderKind::Custom => "Added by you",
                };
                let state = if f.path.is_dir() || found > 0 {
                    count(found, "plugin", "plugins")
                } else {
                    "doesn't exist, which is fine".into()
                };
                FolderRow {
                    path: f.path.to_string_lossy().as_ref().into(),
                    note: format!("{kind} · {state}").into(),
                    removable: f.kind == FolderKind::Custom,
                }
            })
            .collect(),
    ));
}

fn when(seconds: u64) -> String {
    Local
        .timestamp_opt(seconds as i64, 0)
        .single()
        .map(|t| t.format("%-d %b %Y, %H:%M").to_string())
        .unwrap_or_default()
}

fn details(p: &Plugin) -> Details {
    let line = |label: &str, value: String, field: &Option<Field>| InfoLine {
        label: label.into(),
        value: value.into(),
        source: field.as_ref().map_or("", |f| f.source.label()).into(),
    };
    let m = &p.meta;
    let mut lines = vec![
        line("Manufacturer", text(&m.vendor), &m.vendor),
        line("Category", category(p), &m.category),
        line("Plugin version", text(&m.version), &m.version),
        line("VST version", text(&m.sdk_version), &m.sdk_version),
        line("Location", p.path.display().to_string(), &None),
    ];
    if !m.contains.is_empty() && m.category.is_none() {
        lines.remove(1);
    }
    let (permission, detail) = permission_words(&p.perm);
    Details {
        path: p.path.to_string_lossy().as_ref().into(),
        name: p.name().into(),
        subtitle: format!("VST3, {}", if p.enabled { "enabled" } else { "disabled" }).into(),
        lines: model(lines),
        contains: m.contains.join(", ").into(),
        permission: permission.into(),
        permission_detail: detail.into(),
        can_repair: matches!(p.perm, PermStatus::Locked(_) | PermStatus::Custom),
        locked: p.perm.needs_repair(),
        edit_name: p.name().into(),
        edit_vendor: text(&m.vendor).into(),
        edit_category: category(p).into(),
        edit_vst: text(&m.sdk_version).into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_sort_like_numbers() {
        assert_eq!(natural("3.10", "3.9"), Ordering::Greater);
        assert_eq!(natural("pro-q", "Pro-Q"), Ordering::Equal);
        assert_eq!(natural("a", "ab"), Ordering::Less);
    }

    #[test]
    fn long_lists_are_shortened() {
        let names: Vec<String> = ["A", "B", "C", "D"].map(String::from).to_vec();
        assert_eq!(list(&names[..2]), "A and B");
        assert_eq!(list(&names[..3]), "A, B and C");
        assert_eq!(list(&names), "A, B and 2 more");
    }
}
