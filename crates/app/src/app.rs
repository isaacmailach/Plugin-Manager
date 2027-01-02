//! Connects the interface to the core. Slow work runs on another thread, so the window
//! never freezes; everything else happens here on the main thread.

use crate::selection::Selection;
use crate::{Api, App, Ask, AskItem, view};
use futures_channel::oneshot;
use pm_core::elevate;
use pm_core::folders;
use pm_core::format::is_32bit_folder;
use pm_core::ops::{Op, OpResult, toggle, toggle_replacing};
use pm_core::recycle;
use pm_core::scan::{self, ScanResult, scan};
use pm_core::store::{ColumnWidths, ExtraFolder, HistoryEntry, Settings, Store, now};
use pm_core::{FolderIssue, FolderKind, Format, PermStatus, Plugin, PluginFolder};
use slint::{ComponentHandle, Model, ModelRc, VecModel};
use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::rc::Rc;

pub struct State {
    pub store: Store,
    pub settings: Settings,
    pub history: Vec<HistoryEntry>,
    pub plugins: Vec<Plugin>,
    /// Whether a scan has finished, so an empty list means there's nothing.
    pub scanned: bool,
    pub issues: Vec<FolderIssue>,
    /// The plugin folders that exist. Checking takes long on a drive that's asleep, so only a scan does.
    pub existing: HashSet<PathBuf>,
    /// Folders elsewhere that links in the plugin folders lead to.
    pub linked: Vec<PluginFolder>,
    /// For plugins with two copies, where the other one is. One of them is disabled, or they're
    /// both enabled in different folders.
    pub copies: HashMap<PathBuf, PathBuf>,
    /// While resolving duplicates: one copy of each pair, the enabled one, and which copies to keep.
    pub resolving: Vec<PathBuf>,
    pub keep: Keep,
    /// Plugins whose switch has been flipped but not applied.
    pub pending: HashSet<PathBuf>,
    pub selection: Selection,
    pub search: String,
    pub status: i32,
    /// The manufacturer filter. An empty name finds plugins without one.
    pub vendor: Option<String>,
    pub vendor_search: String,
    pub format: Option<Format>,
    /// The formats this system has.
    pub available: Vec<Format>,
    /// On the first start: what's switched on so far, and how many of each there are.
    pub choosing: Option<Choice>,
    pub sort: (i32, bool),
    /// The plugins in the list, in its order. Sorting them takes too long to do for every key press,
    /// so only `tidy` does.
    pub shown: Vec<PathBuf>,
    pub permissions_supported: bool,
    answer: Option<oneshot::Sender<bool>>,
}

/// Which copies stay when all duplicates are resolved at once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Keep {
    Newer,
    Enabled,
    Disabled,
}

impl Keep {
    pub const ALL: [Keep; 3] = [Keep::Newer, Keep::Enabled, Keep::Disabled];

    pub fn label(self) -> &'static str {
        match self {
            Keep::Newer => "Newer",
            Keep::Enabled => "Enabled",
            Keep::Disabled => "Disabled",
        }
    }
}

/// The filters in the first menu.
pub const STATUSES: i32 = 6;

#[derive(Default)]
pub struct Choice {
    pub on: Vec<Format>,
    pub found: HashMap<Format, usize>,
}

impl State {
    fn new(store: Store) -> State {
        State {
            settings: store.settings(),
            history: store.history(),
            store,
            plugins: Vec::new(),
            scanned: false,
            issues: Vec::new(),
            existing: HashSet::new(),
            linked: Vec::new(),
            copies: HashMap::new(),
            resolving: Vec::new(),
            keep: Keep::Newer,
            pending: HashSet::new(),
            selection: Selection::default(),
            search: String::new(),
            status: 0,
            vendor: None,
            vendor_search: String::new(),
            format: None,
            available: Format::available(),
            choosing: None,
            sort: (1, false),
            shown: Vec::new(),
            permissions_supported: cfg!(windows),
            answer: None,
        }
    }

    /// The formats being scanned.
    pub fn formats(&self) -> Vec<Format> {
        let chosen = self.settings.formats.as_deref().unwrap_or(&[Format::Vst3]);
        self.available.iter().copied().filter(|f| chosen.contains(f)).collect()
    }

    pub fn folders(&self) -> Vec<PluginFolder> {
        self.formats().into_iter().flat_map(|f| self.folders_of(f, self.settings.include_32bit)).collect()
    }

    pub fn folders_of(&self, format: Format, include_32bit: bool) -> Vec<PluginFolder> {
        let mut all = format.default_folders(include_32bit);
        for extra in self.settings.folders.iter().filter(|f| f.format == format) {
            all.push(PluginFolder { path: extra.path.clone(), kind: FolderKind::Custom, format });
        }
        all
    }

    pub fn find(&self, path: &Path) -> Option<&Plugin> {
        self.plugins.iter().find(|p| p.path == path)
    }

    fn take_scan(&mut self, result: ScanResult) {
        self.plugins = result.plugins;
        self.scanned = true;
        self.issues = result.folder_issues;
        self.existing = result.folders;
        self.linked = result.linked;
        self.copies = scan::copies(&self.plugins);
        let known: HashSet<&PathBuf> = self.plugins.iter().map(|p| &p.path).collect();
        self.pending.retain(|p| known.contains(p));
        // A plugin that was just enabled or disabled has moved, but should stay selected.
        let still: Vec<PathBuf> = self
            .plugins
            .iter()
            .filter(|p| {
                self.selection.contains(&p.path)
                    || matches!(toggle(&p.path, &p.root, p.enabled), Some(Op::Move { to, .. })
                        if self.selection.contains(&to) && !known.contains(&to))
            })
            .map(|p| p.path.clone())
            .collect();
        self.selection.replace(still);
    }

    /// The plugin's other copy, if it has one.
    pub fn other_copy(&self, p: &Plugin) -> Option<&Plugin> {
        self.find(self.copies.get(&p.path)?)
    }

    /// The other copy, if it's in the place this one would move to when enabled or disabled.
    pub fn in_the_way(&self, p: &Plugin) -> Option<&Plugin> {
        self.other_copy(p).filter(|o| o.enabled != p.enabled)
    }

    /// Selected plugins whose other copy could go. Selecting both copies doesn't say which.
    pub fn keepable(&self) -> Vec<PathBuf> {
        let chosen = self.selected_paths();
        let lone = |p: &PathBuf| self.copies.get(p).is_some_and(|c| !self.selection.contains(c));
        chosen.into_iter().filter(lone).collect()
    }

    /// One copy of each plugin that has two: the enabled one, or the one for every account.
    pub fn duplicated(&self) -> Vec<PathBuf> {
        let first = |p: &Plugin| match self.other_copy(p) {
            Some(other) if other.enabled => p.enabled && p.folder_kind != FolderKind::PerUser,
            Some(_) => p.enabled,
            None => false,
        };
        self.plugins.iter().filter(|p| first(p)).map(|p| p.path.clone()).collect()
    }

    /// The copies that stay, and those that go, with the current choice.
    pub fn resolved(&self) -> Vec<(&Plugin, &Plugin)> {
        let pairs = self.resolving.iter().filter_map(|p| self.find(p)).filter_map(|p| Some((p, self.other_copy(p)?)));
        pairs
            .map(|(on, off)| {
                // With both enabled, the newer one is the only choice that means something.
                let keep = if off.enabled { Keep::Newer } else { self.keep };
                let keep_off = match keep {
                    Keep::Newer => view::compare_versions(on, off) == Some(Ordering::Less),
                    Keep::Enabled => false,
                    Keep::Disabled => true,
                };
                if keep_off { (off, on) } else { (on, off) }
            })
            .collect()
    }

    /// Whether a plugin belongs under one of the filters in the first menu.
    pub fn has_status(&self, p: &Plugin, status: i32) -> bool {
        match status {
            1 => p.enabled,
            2 => !p.enabled,
            3 => self.pending.contains(&p.path),
            4 => self.copies.contains_key(&p.path),
            5 => p.perm.needs_repair(),
            _ => true,
        }
    }

    pub fn will_be_enabled(&self, p: &Plugin) -> bool {
        p.enabled != self.pending.contains(&p.path)
    }

    /// Marks plugins to become enabled or disabled when changes are applied.
    fn plan(&mut self, paths: &[PathBuf], enable: bool) {
        let paths: HashSet<&PathBuf> = paths.iter().collect();
        for p in self.plugins.iter().filter(|p| paths.contains(&p.path)) {
            let other = self.in_the_way(p).map(|o| o.path.clone());
            // Enabling both copies means the enabled one stays, not that an old one replaces it.
            let already = enable && other.as_ref().is_some_and(|c| paths.contains(c));
            if p.enabled == enable || already {
                self.pending.remove(&p.path);
            } else {
                if let Some(c) = other {
                    self.pending.remove(&c); // only one of them can end up there
                }
                self.pending.insert(p.path.clone());
            }
        }
    }

    fn selected_paths(&self) -> Vec<PathBuf> {
        self.plugins.iter().map(|p| &p.path).filter(|p| self.selection.contains(p)).cloned().collect()
    }

    /// Those of the plugins in the list that `wanted` picks, in its order.
    pub fn on_show(&self, wanted: impl Fn(&Path) -> bool) -> Vec<&Plugin> {
        let found: HashMap<&Path, &Plugin> =
            self.plugins.iter().filter(|p| wanted(&p.path)).map(|p| (p.path.as_path(), p)).collect();
        self.shown.iter().filter_map(|path| found.get(path.as_path()).copied()).collect()
    }

    /// Sorts the list again, and drops choices that no longer fit what's on screen.
    fn tidy(&mut self) {
        if let Some(v) = &self.vendor
            && !self.plugins.iter().any(|p| view::text(&p.meta.vendor) == *v)
        {
            self.vendor = None;
        }
        if self.format.is_some_and(|f| !self.formats().contains(&f)) {
            self.format = None;
        }
        self.shown = self.visible().iter().map(|p| p.path.clone()).collect();
        self.selection.keep_shown(&self.shown);
    }

    /// The plugins to show, filtered and sorted.
    fn visible(&self) -> Vec<&Plugin> {
        let words: Vec<String> = self.search.to_lowercase().split_whitespace().map(Into::into).collect();
        let list = self
            .plugins
            .iter()
            .filter(|p| self.has_status(p, self.status))
            .filter(|p| self.format.is_none_or(|f| p.format == f))
            .filter(|p| self.vendor.as_deref().is_none_or(|v| view::text(&p.meta.vendor) == v))
            .filter(|p| {
                if words.is_empty() {
                    return true;
                }
                let all = [
                    p.name(),
                    p.file_name(),
                    view::text(&p.meta.vendor),
                    view::category(p),
                    p.meta.contains.join(" "),
                ]
                .join(" ")
                .to_lowercase();
                words.iter().all(|w| all.contains(w))
            });

        let (column, down) = self.sort;
        // What each one is sorted by is worked out once, not every time two are compared.
        let mut list: Vec<_> = list
            .map(|p| {
                let text = match column {
                    2 => view::text(&p.meta.vendor),
                    3 => view::category(p),
                    4 => view::text(&p.meta.version),
                    5 => view::text(&p.meta.sdk_version),
                    _ => String::new(),
                };
                let notes = (p.perm.needs_repair(), self.copies.contains_key(&p.path), is_32bit_folder(&p.root));
                (p, p.name(), text, notes)
            })
            .collect();
        list.sort_by(|(a, a_name, a_text, a_notes), (b, b_name, b_text, b_notes)| {
            let order = match column {
                // These start with the enabled ones, and with those that need attention.
                0 => b.enabled.cmp(&a.enabled),
                7 => b_notes.cmp(a_notes),
                6 => a.format.cmp(&b.format),
                // Blanks go last whichever way the list is sorted.
                2..=5 if a_text.is_empty() != b_text.is_empty() => return a_text.is_empty().cmp(&b_text.is_empty()),
                2..=5 => view::natural(a_text, b_text),
                _ => view::natural(a_name, b_name),
            };
            let order = if down { order.reverse() } else { order };
            order.then_with(|| view::natural(a_name, b_name))
        });
        list.into_iter().map(|(p, ..)| p).collect()
    }
}

#[derive(Clone)]
pub struct Ctx {
    pub ui: slint::Weak<App>,
    pub state: Rc<RefCell<State>>,
}

/// Runs `work` on another thread and waits without blocking the window.
pub async fn background<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    let (tx, rx) = oneshot::channel();
    std::thread::spawn(move || {
        let _ = tx.send(work());
    });
    rx.await.ok()
}

fn named(name: String) -> AskItem {
    AskItem { name: name.into(), detail: Default::default() }
}

impl Ctx {
    pub fn api<R>(&self, f: impl FnOnce(Api) -> R) -> Option<R> {
        self.ui.upgrade().map(|ui| f(ui.global::<Api>()))
    }

    pub fn refresh(&self) {
        self.state.borrow_mut().tidy();
        self.api(|api| view::refresh(&api, &self.state.borrow()));
    }

    fn say(&self, text: impl Into<String>, bad: bool) {
        let text = text.into();
        self.api(|api| {
            api.set_message(text.into());
            api.set_message_bad(bad);
            api.set_message_new(true);
        });
    }

    fn busy(&self, text: &str) {
        self.api(|api| api.set_busy(text.into()));
    }

    fn check(&self, saved: Result<(), String>) {
        if let Err(e) = saved {
            self.say(e, true);
        }
    }

    pub fn spawn<F: Future<Output = ()> + 'static>(&self, work: impl FnOnce(Ctx) -> F) {
        let _ = slint::spawn_local(work(self.clone()));
    }

    async fn confirm(&self, title: &str, items: Vec<AskItem>, body: &str, action: &str) -> bool {
        let (tx, rx) = oneshot::channel();
        self.state.borrow_mut().answer = Some(tx);
        self.api(|api| {
            api.set_ask(Ask {
                title: title.into(),
                items: ModelRc::new(VecModel::from(items)),
                body: body.into(),
                action: action.into(),
            });
            api.set_asking(true);
        });
        let yes = rx.await.unwrap_or(false);
        self.api(|api| api.set_asking(false));
        yes
    }

    /// Whether the app may close now. If changes are waiting to be applied, it asks first and
    /// closes later. Windows doesn't come by here when it shuts down, so this never holds it up.
    fn can_quit(&self) -> bool {
        // Leaving halfway through a change would lose the record needed to undo it.
        if self.api(|api| !api.get_busy().is_empty()).unwrap_or(false) {
            return false;
        }
        if self.state.borrow().pending.is_empty() {
            return true;
        }
        // Another question is open, or this one already.
        if self.state.borrow().answer.is_none() {
            self.spawn(|c| async move { c.ask_to_quit().await });
        }
        // It may have been closed from the taskbar.
        #[cfg(windows)]
        pm_core::instance::show_window(std::process::id());
        #[cfg(not(windows))]
        if let Some(ui) = self.ui.upgrade() {
            ui.window().set_minimized(false);
        }
        false
    }

    async fn ask_to_quit(&self) {
        let items = view::waiting(&self.state.borrow());
        let (title, body) = match items.len() {
            1 => ("Quit without applying your change?", "To keep it, choose Cancel, then Apply changes."),
            _ => ("Quit without applying your changes?", "To keep them, choose Cancel, then Apply changes."),
        };
        if self.confirm(title, items, body, "Quit").await {
            let _ = slint::quit_event_loop();
        }
    }

    async fn rescan(&self) {
        self.busy("Scanning your plugins…");
        let folders = self.state.borrow().folders();
        let dir = self.state.borrow().store.dir().to_path_buf();
        let done = background(move || {
            let store = Store::at(dir);
            let mut cache = store.cache();
            let result = scan(&folders, &mut cache);
            if result.changed {
                let _ = store.save_cache(&cache); // only a speed-up, so failing is harmless
            }
            result
        })
        .await;
        self.busy("");
        match done {
            Some(result) => {
                if !result.warnings.is_empty() {
                    self.say(result.warnings.join(" "), true);
                }
                self.state.borrow_mut().take_scan(result);
            }
            None => self.say("The scan stopped unexpectedly. Try again.", true),
        }
        self.refresh();
    }

    /// Carries out changes, records how to undo them, and reports the outcome.
    async fn change(&self, jobs: Vec<(String, Op)>, label: impl Fn(&[String]) -> String) {
        if jobs.is_empty() {
            return;
        }
        self.api(|api| api.set_message("".into()));
        let results = self.run_ops(jobs.iter().map(|j| j.1.clone()).collect()).await;
        let (mut done, mut undo, mut failed) = (Vec::new(), Vec::new(), Vec::new());
        for ((name, _), result) in jobs.into_iter().zip(results) {
            match result {
                Ok(reverse) => {
                    done.push(name);
                    undo.push(reverse);
                }
                Err(e) => failed.push((name, e.message)),
            }
        }
        if !done.is_empty() {
            undo.reverse();
            let label = label(&done);
            let saved = {
                let mut s = self.state.borrow_mut();
                s.history.push(HistoryEntry { when: now(), label: label.clone(), undo, undone: false });
                s.store.save_history(&s.history)
            };
            self.rescan().await;
            if failed.is_empty() {
                self.say(format!("{label}. Rescan plugins in your DAW to see the change."), false);
            }
            self.check(saved);
        } else {
            self.rescan().await;
        }
        self.report(&failed);
    }

    fn report(&self, failed: &[(String, String)]) {
        let Some((_, first)) = failed.first() else { return };
        let text = if failed.iter().all(|f| f.1 == *first) {
            format!("{}: {first}", view::list(&failed.iter().map(|f| f.0.clone()).collect::<Vec<_>>()))
        } else {
            failed.iter().map(|(n, m)| format!("{n}: {m}")).collect::<Vec<_>>().join("\n")
        };
        self.say(text, true);
    }

    async fn run_ops(&self, ops: Vec<Op>) -> Vec<OpResult> {
        self.busy(if cfg!(windows) {
            "Working. Windows may ask for approval."
        } else {
            "Working. You may be asked for your password."
        });
        let dir = self.state.borrow().store.dir().join("jobs");
        let count = ops.len();
        let results = background(move || elevate::run(&ops, &dir)).await;
        self.busy("");
        results.unwrap_or_else(|| {
            let e = pm_core::ops::OpError::new(
                pm_core::ops::ErrorKind::Other,
                "Something went wrong. Check the refreshed list to see what changed.",
            );
            vec![Err(e); count]
        })
    }

    async fn apply(&self) {
        let replacing: Vec<PathBuf> = {
            let s = self.state.borrow();
            s.pending.iter().filter(|p| s.find(p).is_some_and(|p| s.in_the_way(p).is_some())).cloned().collect()
        };
        if !self.confirm_removal(&replacing, true).await {
            return;
        }
        let (jobs, enabling) = {
            let s = self.state.borrow();
            let chosen: Vec<&Plugin> = s.plugins.iter().filter(|p| s.pending.contains(&p.path)).collect();
            let enabling: HashSet<String> =
                chosen.iter().filter(|p| !p.enabled).map(|p| p.name()).collect();
            let jobs = chosen
                .iter()
                .filter_map(|p| {
                    let op = match s.in_the_way(p) {
                        Some(other) => toggle_replacing(&p.path, &p.root, p.enabled, &other.path),
                        None => toggle(&p.path, &p.root, p.enabled),
                    };
                    Some((p.name(), op?))
                })
                .collect::<Vec<_>>();
            (jobs, enabling)
        };
        self.change(jobs, |done| {
            let (on, off): (Vec<String>, Vec<String>) =
                done.iter().cloned().partition(|n| enabling.contains(n));
            match (on.is_empty(), off.is_empty()) {
                (false, false) => format!("Enabled {}, disabled {}", view::list(&on), view::list(&off)),
                (false, true) => format!("Enabled {}", view::list(&on)),
                _ => format!("Disabled {}", view::list(&off)),
            }
        })
        .await;
    }

    /// Asks before the other copies of these plugins go to the Recycle Bin. `applying` is true
    /// when that's part of enabling or disabling them.
    async fn confirm_removal(&self, kept: &[PathBuf], applying: bool) -> bool {
        let mut items: Vec<AskItem> = {
            let s = self.state.borrow();
            let pairs = kept.iter().filter_map(|p| s.find(p)).filter_map(|p| Some((p, s.other_copy(p)?)));
            pairs.map(|(p, other)| view::keeping(p, other, applying)).collect()
        };
        items.sort_by(|a, b| view::natural(&a.name, &b.name));
        if items.is_empty() {
            return true;
        }
        let (title, body) = removal_text(items.len());
        self.confirm(&title, items, &body, if applying { "Apply changes" } else { "Remove" }).await
    }

    /// Lets the user choose which copy of every duplicated plugin to keep, then removes the others.
    async fn resolve(&self) {
        let count = {
            let mut s = self.state.borrow_mut();
            s.resolving = s.duplicated();
            s.keep = Keep::Newer;
            s.resolving.len()
        };
        if count == 0 {
            return;
        }
        let (title, body) = removal_text(count);
        // Nothing to choose if they're all enabled twice.
        let choice = {
            let s = self.state.borrow();
            s.resolved().iter().any(|(a, b)| a.enabled != b.enabled)
        };
        let options: Vec<slint::SharedString> =
            Keep::ALL.iter().filter(|_| choice).map(|k| k.label().into()).collect();
        self.api(|api| {
            api.set_ask_choice(0);
            api.set_ask_options(ModelRc::new(VecModel::from(options)));
        });
        let items = view::resolving(&self.state.borrow());
        let yes = self.confirm(&title, items, &body, "Remove").await;
        self.api(|api| api.set_ask_options(ModelRc::default()));
        if yes {
            let kept = self.state.borrow().resolved().iter().map(|(p, _)| p.path.clone()).collect();
            self.remove_others(kept).await;
        }
    }

    fn choose_kept(&self, index: i32) {
        let Some(keep) = usize::try_from(index).ok().and_then(|i| Keep::ALL.get(i)) else { return };
        self.state.borrow_mut().keep = *keep;
        let items = view::resolving(&self.state.borrow());
        self.api(|api| {
            let mut ask = api.get_ask();
            ask.items = ModelRc::new(VecModel::from(items));
            api.set_ask(ask);
            api.set_ask_choice(index);
        });
    }

    /// Keeps these plugins as they are, and removes their other copies.
    async fn keep(&self, paths: Vec<PathBuf>) {
        if self.confirm_removal(&paths, false).await {
            self.remove_others(paths).await;
        }
    }

    async fn remove_others(&self, paths: Vec<PathBuf>) {
        let jobs: Vec<(String, Op)> = {
            let s = self.state.borrow();
            let pairs = paths.iter().filter_map(|p| s.find(p)).filter_map(|p| Some((p, s.other_copy(p)?)));
            pairs
                .map(|(p, other)| {
                    let op = Op::Recycle {
                        root: other.root.clone(),
                        path: other.path.clone(),
                        kept: p.path.clone(),
                        kept_root: (other.root != p.root).then(|| p.root.clone()),
                    };
                    (p.name(), op)
                })
                .collect()
        };
        self.change(jobs, |done| format!("Removed the duplicate of {}", view::list(done))).await;
    }

    /// Saves the plugins in the table, as filtered and sorted there.
    async fn export(&self) {
        let (text, count) = {
            let s = self.state.borrow();
            let shown = s.on_show(|_| true);
            (view::csv(&shown), shown.len())
        };
        let picked = rfd::AsyncFileDialog::new()
            .set_title("Export plugin list")
            .set_file_name("Plugins.csv")
            .add_filter("Spreadsheet (CSV)", &["csv"])
            .save_file()
            .await;
        let Some(file) = picked else { return };
        let path = file.path();
        match std::fs::write(path, text) {
            Ok(()) => self.say(
                format!("Exported {} to {}.", view::count(count, "plugin", "plugins"), path.display()),
                false,
            ),
            Err(e) => self.say(format!("The list could not be exported. If the file is open in another program, close it and try again. {e}"), true),
        }
    }

    async fn repair(&self, paths: Vec<PathBuf>) {
        let jobs: Vec<(String, Op)> = {
            let s = self.state.borrow();
            paths
                .iter()
                .filter_map(|p| s.find(p))
                .map(|p| (p.name(), Op::RepairPlugin { root: p.root.clone(), path: p.path.clone() }))
                .collect()
        };
        let names: Vec<String> = jobs.iter().map(|j| j.0.clone()).collect();
        let (title, what) = match names.len() {
            0 => return,
            1 => ("Repair plugin permissions?".to_string(), "The plugin gets the permissions of its folder."),
            n => (format!("Repair permissions for {n} plugins?"), "The plugins get the permissions of their folder."),
        };
        let yes = self
            .confirm(
                &title,
                names.into_iter().map(named).collect(),
                &format!("{what} This can be undone from History.\nClose your DAW before continuing."),
                "Repair",
            )
            .await;
        if yes {
            self.change(jobs, |done| format!("Repaired permissions for {}", view::list(done))).await;
        }
    }

    async fn fix_folder(&self, path: PathBuf) {
        let yes = self
            .confirm(
                "Repair folder permissions?",
                vec![named(path.display().to_string())],
                "Every account can use the plugins, but only administrators can change them.\n\
                 This can be undone from History.",
                "Repair",
            )
            .await;
        if yes {
            let name = path.display().to_string();
            self.change(vec![(name, Op::RepairFolder { root: path })], |d| {
                format!("Repaired permissions for {}", view::list(d))
            })
            .await;
        }
    }

    async fn undo(&self, index: usize) {
        let Some(entry) = self.state.borrow().history.get(index).cloned() else { return };
        self.api(|api| api.set_message("".into()));
        let results = self.run_ops(entry.undo.clone()).await;
        let mut left = Vec::new();
        let mut failed = Vec::new();
        for (op, result) in entry.undo.iter().zip(results) {
            if let Err(e) = result {
                left.push(op.clone());
                failed.push((view::op_name(op), e.message));
            }
        }
        let saved = {
            let mut s = self.state.borrow_mut();
            if let Some(e) = s.history.get_mut(index) {
                // Anything that failed can be tried again.
                e.undone = left.is_empty();
                if !left.is_empty() {
                    e.undo = left;
                }
            }
            s.store.save_history(&s.history)
        };
        self.rescan().await;
        if failed.is_empty() {
            self.say(format!("Undone: {}.", entry.label), false);
        }
        self.check(saved);
        self.report(&failed);
    }

    /// The first-start question. Formats that are already installed start switched on.
    async fn choose_formats(&self) {
        self.busy("Looking for plugins…");
        let all: Vec<(Format, Vec<PluginFolder>)> = {
            let s = self.state.borrow();
            s.available.iter().map(|f| (*f, s.folders_of(*f, false))).collect()
        };
        let found: HashMap<Format, usize> =
            background(move || all.into_iter().map(|(f, folders)| (f, scan::count(&folders))).collect())
                .await
                .unwrap_or_default();
        self.busy("");
        {
            let mut s = self.state.borrow_mut();
            let has = |f: &Format| *f == Format::Vst3 || found.get(f).is_some_and(|n| *n > 0);
            let on = s.available.iter().copied().filter(has).collect();
            s.choosing = Some(Choice { on, found });
        }
        self.refresh();
    }

    async fn set_format(&self, format: Format, on: bool) {
        let set = |list: &mut Vec<Format>| {
            list.retain(|f| *f != format);
            if on {
                list.push(format);
            }
        };
        let saved = {
            let mut s = self.state.borrow_mut();
            if let Some(choice) = &mut s.choosing {
                set(&mut choice.on);
                None
            } else {
                let mut formats = s.formats();
                set(&mut formats);
                if formats.is_empty() {
                    drop(s);
                    return self.say("Keep at least one format switched on.", true);
                }
                s.settings.formats = Some(formats);
                Some(s.store.save_settings(&s.settings))
            }
        };
        match saved {
            None => self.refresh(),
            Some(saved) => {
                self.rescan().await;
                self.check(saved);
            }
        }
    }

    async fn finish_choosing(&self) {
        let saved = {
            let mut s = self.state.borrow_mut();
            let Some(choice) = s.choosing.take_if(|c| !c.on.is_empty()) else { return };
            s.settings.formats = Some(choice.on);
            s.store.save_settings(&s.settings)
        };
        self.refresh(); // so the list is behind the scan, not this screen
        self.rescan().await;
        self.check(saved);
    }

    async fn add_folder(&self, format: Format) {
        let title = format!("Choose a folder of {} plugins", format.label());
        let picked = rfd::AsyncFileDialog::new().set_title(title).pick_folder().await;
        let Some(folder) = picked else { return };
        let path = folder.path().to_path_buf();
        // Counts the 32-bit folder even when it's off, so it can't end up listed twice.
        let current = self.state.borrow().folders_of(format, true);
        if let Err(why) = folders::check_custom_folder(&path, format, &current) {
            return self.say(why, true);
        }
        let saved = {
            let mut s = self.state.borrow_mut();
            s.settings.folders.push(ExtraFolder { format, path });
            s.store.save_settings(&s.settings)
        };
        self.rescan().await;
        self.check(saved);
    }
}

/// The title and text for removing this many duplicates.
fn removal_text(count: usize) -> (String, String) {
    let (title, what) = match count {
        1 => ("Remove duplicate plugin?".to_string(), "The removed copy is"),
        n => (format!("Remove duplicates of {n} plugins?"), "Removed copies are"),
    };
    let undo = if recycle::CAN_RESTORE { " and can be restored from History" } else { "" };
    (title, format!("{what} moved to the {}{undo}.\nClose your DAW before continuing.", recycle::NAME))
}

fn format_at(id: i32) -> Option<Format> {
    Format::ALL.get(usize::try_from(id).ok()?).copied()
}

pub fn run() -> Result<(), slint::PlatformError> {
    let ui = App::new()?;
    let state = Rc::new(RefCell::new(State::new(Store::open_default())));
    let ctx = Ctx { ui: ui.as_weak(), state };
    let api = ui.global::<Api>();
    api.set_version(env!("CARGO_PKG_VERSION").into());

    let c = ctx.clone();
    let can_quit = move || c.can_quit();
    let ok = can_quit.clone();
    api.on_quit(move || {
        if ok() {
            let _ = slint::quit_event_loop();
        }
    });
    ui.window().on_close_requested(move || {
        if can_quit() {
            slint::CloseRequestResponse::HideWindow
        } else {
            slint::CloseRequestResponse::KeepWindowShown
        }
    });

    let c = ctx.clone();
    api.on_rescan(move || c.spawn(|c| async move { c.rescan().await }));

    let c = ctx.clone();
    api.on_filter(move |search, status| {
        {
            let mut s = c.state.borrow_mut();
            s.search = search.into();
            s.status = status;
        }
        c.refresh();
    });

    let c = ctx.clone();
    api.on_filter_format(move |index| {
        {
            let mut s = c.state.borrow_mut();
            // The first option is "All formats".
            s.format = usize::try_from(index - 1).ok().and_then(|i| s.formats().get(i).copied());
        }
        c.refresh();
    });

    let c = ctx.clone();
    api.on_set_format(move |id, on| {
        if let Some(format) = format_at(id) {
            c.spawn(|c| async move { c.set_format(format, on).await });
        }
    });

    let c = ctx.clone();
    api.on_finish_choosing(move || c.spawn(|c| async move { c.finish_choosing().await }));

    let c = ctx.clone();
    api.on_search_vendors(move |text| {
        c.state.borrow_mut().vendor_search = text.into();
        c.refresh();
    });

    api.on_short_path(|path, share| view::short_path(&path, share).into());

    let c = ctx.clone();
    api.on_pick_vendor(move |kind, name| {
        c.state.borrow_mut().vendor = match kind {
            0 => None,
            1 => Some(String::new()),
            _ => Some(name.into()),
        };
        c.refresh();
    });

    let c = ctx.clone();
    api.on_sort(move |column| {
        {
            let mut s = c.state.borrow_mut();
            s.sort = if s.sort.0 == column { (column, !s.sort.1) } else { (column, false) };
        }
        c.refresh();
    });

    let c = ctx.clone();
    api.on_select(move |path, ctrl, shift| {
        {
            let s = &mut *c.state.borrow_mut();
            s.selection.click(Path::new(path.as_str()), ctrl, shift, &s.shown);
        }
        c.api(|api| view::refresh_selection(&api, &c.state.borrow()));
    });

    let c = ctx.clone();
    api.on_select_all(move || {
        {
            let s = &mut *c.state.borrow_mut();
            s.selection.replace(s.shown.iter().cloned());
        }
        c.refresh();
    });

    let c = ctx.clone();
    api.on_step(move |rows, extend| {
        let row = {
            let s = &mut *c.state.borrow_mut();
            s.selection.step(rows as isize, extend, &s.shown)
        };
        c.api(|api| view::refresh_selection(&api, &c.state.borrow()));
        row.map_or(-1, |r| r as i32)
    });

    let c = ctx.clone();
    api.on_toggle_selected(move || {
        {
            let mut s = c.state.borrow_mut();
            // One plugin can stay selected while a search hides it.
            if !s.shown.iter().any(|p| s.selection.contains(p)) {
                return false;
            }
            let (paths, enable) = (s.selected_paths(), view::group(&s).can_enable);
            s.plan(&paths, enable);
        }
        c.refresh();
        true
    });

    let c = ctx.clone();
    api.on_set_selected(move |enable| {
        {
            let mut s = c.state.borrow_mut();
            let paths = s.selected_paths();
            s.plan(&paths, enable);
        }
        c.refresh();
    });

    let c = ctx.clone();
    api.on_repair_selected(move || {
        let locked: Vec<PathBuf> = {
            let s = c.state.borrow();
            let chosen = s.plugins.iter().filter(|p| s.selection.contains(&p.path));
            chosen.filter(|p| p.perm.needs_repair()).map(|p| p.path.clone()).collect()
        };
        c.spawn(|c| async move { c.repair(locked).await });
    });

    let c = ctx.clone();
    api.on_close_details(move || {
        c.state.borrow_mut().selection.clear();
        c.refresh();
    });

    let c = ctx.clone();
    api.on_toggle(move |path| {
        {
            let mut s = c.state.borrow_mut();
            let path = PathBuf::from(path.as_str());
            let Some(enable) = s.find(&path).map(|p| !s.will_be_enabled(p)) else { return };
            // A switch on one of several selected plugins sets them all.
            let paths = if s.selection.len() > 1 && s.selection.contains(&path) {
                s.selected_paths()
            } else {
                vec![path]
            };
            s.plan(&paths, enable);
        }
        c.refresh();
    });

    let c = ctx.clone();
    api.on_discard(move || {
        c.state.borrow_mut().pending.clear();
        c.refresh();
    });

    let c = ctx.clone();
    api.on_apply(move || c.spawn(|c| async move { c.apply().await }));

    let c = ctx.clone();
    api.on_repair(move |path| {
        let path = PathBuf::from(path.as_str());
        c.spawn(|c| async move { c.repair(vec![path]).await });
    });

    let c = ctx.clone();
    api.on_keep(move |path| {
        let path = PathBuf::from(path.as_str());
        c.spawn(|c| async move { c.keep(vec![path]).await });
    });

    let c = ctx.clone();
    api.on_keep_selected(move || {
        let paths = c.state.borrow().keepable();
        c.spawn(|c| async move { c.keep(paths).await });
    });

    let c = ctx.clone();
    api.on_resolve_duplicates(move || c.spawn(|c| async move { c.resolve().await }));

    let c = ctx.clone();
    api.on_choose_kept(move |index| c.choose_kept(index));

    let c = ctx.clone();
    api.on_export_list(move || c.spawn(|c| async move { c.export().await }));

    let c = ctx.clone();
    api.on_repair_all(move |locked| {
        let all: Vec<PathBuf> = c
            .state
            .borrow()
            .plugins
            .iter()
            .filter(|p| if locked { p.perm.needs_repair() } else { p.perm == PermStatus::Custom })
            .map(|p| p.path.clone())
            .collect();
        c.spawn(|c| async move { c.repair(all).await });
    });

    let c = ctx.clone();
    api.on_fix_folder(move |path| {
        let path = PathBuf::from(path.as_str());
        c.spawn(|c| async move { c.fix_folder(path).await });
    });

    let c = ctx.clone();
    api.on_undo(move |index| c.spawn(|c| async move { c.undo(index as usize).await }));

    let c = ctx.clone();
    api.on_answer(move |yes| {
        let tx = c.state.borrow_mut().answer.take();
        if let Some(tx) = tx {
            let _ = tx.send(yes);
        }
    });

    let c = ctx.clone();
    api.on_show_in_folder(move |path| {
        if show_in_folder(Path::new(path.as_str())).is_err() {
            c.say("The folder could not be opened.", true);
        }
    });

    if let Some(w) = ctx.state.borrow().settings.columns {
        api.set_columns(crate::ColumnWidths {
            name: w.name,
            vendor: w.manufacturer,
            category: w.category,
            spare: w.spare,
            scroll: w.scroll,
        });
    }
    let c = ctx.clone();
    api.on_save_columns(move || {
        let Some(w) = c.api(|api| api.get_columns()) else { return };
        let saved = {
            let mut s = c.state.borrow_mut();
            s.settings.columns = Some(ColumnWidths {
                name: w.name,
                manufacturer: w.vendor,
                category: w.category,
                spare: w.spare,
                scroll: w.scroll,
            });
            s.store.save_settings(&s.settings)
        };
        c.check(saved);
    });

    let c = ctx.clone();
    api.on_set_include_32bit(move |on| {
        let saved = {
            let mut s = c.state.borrow_mut();
            s.settings.include_32bit = on;
            s.store.save_settings(&s.settings)
        };
        c.spawn(|c| async move {
            c.rescan().await;
            c.check(saved);
        });
    });

    let c = ctx.clone();
    api.on_add_folder(move |id| {
        if let Some(format) = format_at(id) {
            c.spawn(|c| async move { c.add_folder(format).await });
        }
    });

    let c = ctx.clone();
    api.on_remove_folder(move |id, path| {
        let saved = {
            let mut s = c.state.borrow_mut();
            let format = format_at(id);
            s.settings.folders.retain(|f| Some(f.format) != format || f.path != Path::new(path.as_str()));
            s.store.save_settings(&s.settings)
        };
        c.check(saved);
        c.spawn(|c| async move { c.rescan().await });
    });

    #[cfg(windows)]
    {
        let weak = ui.as_weak();
        ui.on_scaled(move || crate::icon::set(weak.unwrap().window()));
        // The window isn't there until the app runs.
        let _ = ui.as_weak().upgrade_in_event_loop(|ui| crate::icon::set(ui.window()));
    }

    #[cfg(debug_assertions)]
    if let Some(page) = crate::demo::requested() {
        crate::demo::fill(&mut ctx.state.borrow_mut());
        ctx.refresh();
        ui.set_page(page % 3);
        if let Some(text) = crate::demo::notice() {
            ctx.say(text, false);
        }
        ui.set_settings(page == 3);
        if let Some(state) = crate::demo::update() {
            crate::update::demo(&ctx, &state);
        }
        if std::env::args().any(|a| a == "--dark") {
            ui.invoke_use_dark();
        }
        return ui.run();
    }

    crate::update::start(&ctx);
    ctx.refresh();
    let first_start = ctx.state.borrow().settings.formats.is_none();
    ctx.spawn(|c| async move {
        if first_start {
            c.choose_formats().await;
        } else {
            c.rescan().await;
        }
    });
    ui.run()
}

fn show_in_folder(path: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // Explorer reads its command line in its own way, hence the hand-made quoting.
        std::process::Command::new("explorer.exe")
            .raw_arg(format!("/select,\"{}\"", path.display()))
            .spawn()
            .map(drop)
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open").arg("-R").arg(path).spawn().map(drop)
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        open::that_detached(path.parent().unwrap_or(path))
    }
}

/// Swaps in new rows without rebuilding the list, so its scroll position is kept.
pub fn update_model<T: Clone + PartialEq + 'static>(model: slint::ModelRc<T>, new: Vec<T>) -> Option<slint::ModelRc<T>> {
    let Some(old) = model.as_any().downcast_ref::<slint::VecModel<T>>() else {
        return Some(slint::ModelRc::new(slint::VecModel::from(new)));
    };
    if old.row_count() != new.len() {
        old.set_vec(new);
        return None;
    }
    for (i, row) in new.into_iter().enumerate() {
        if old.row_data(i).as_ref() != Some(&row) {
            old.set_row_data(i, row);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use pm_core::{Metadata, PluginFolder};

    /// A plugin with an enabled and a disabled copy, and one with neither.
    fn state() -> (State, PathBuf, PathBuf) {
        let mut s = State::new(Store::at(std::env::temp_dir().join("plugin-manager-no-such-folder")));
        let root = std::env::temp_dir().join("VST3");
        let off = pm_core::folders::disabled_root(&root);
        let folder = PluginFolder { path: root.clone(), kind: FolderKind::Shared, format: Format::Vst3 };
        let add = |path: PathBuf, enabled| Plugin {
            path,
            format: folder.format,
            root: folder.path.clone(),
            folder_kind: folder.kind,
            enabled,
            meta: Metadata::default(),
            perm: PermStatus::NotChecked,
        };
        let (on, other) = (root.join("A.vst3"), off.join("A.vst3"));
        s.plugins = vec![add(on.clone(), true), add(other.clone(), false), add(off.join("B.vst3"), false)];
        s.copies = scan::copies(&s.plugins);
        (s, on, other)
    }

    #[test]
    fn changing_everything_never_brings_back_an_old_copy() {
        let (mut s, on, other) = state();
        s.tidy();
        let all = s.shown.clone();
        s.plan(&all, true);
        assert!(!s.pending.contains(&other), "the enabled copy stays");
        assert_eq!(s.pending.len(), 1, "B is enabled");
        s.plan(&all, false);
        assert_eq!(s.pending, HashSet::from([on.clone()]));
        // Choosing the old copy on purpose takes the place of the earlier choice.
        s.plan(std::slice::from_ref(&other), true);
        assert_eq!(s.pending, HashSet::from([other.clone()]));
        assert!(s.pending.is_disjoint(&HashSet::from([on])));
    }

    #[test]
    fn duplicates_are_resolved_by_the_choice() {
        let (mut s, on, off) = state();
        s.resolving = s.duplicated();
        assert_eq!(s.resolving, [on.clone()], "one pair, listed once");
        let mut kept = |keep, a: &str, b: &str| {
            for (i, v) in [(0, a), (1, b)] {
                s.plugins[i].meta.version = pm_core::Field::new(v, pm_core::Source::FileDetails);
            }
            s.keep = keep;
            s.resolved()[0].0.path.clone()
        };
        assert_eq!(kept(Keep::Newer, "2.9", "2.10"), off);
        assert_eq!(kept(Keep::Newer, "2.10", "2.9"), on);
        // Without a newer one, the enabled copy stays.
        for (a, b) in [("2.0", "2.0.0"), ("2.0", "2.0"), ("", "3.0"), ("1.0", ""), ("", "")] {
            assert_eq!(kept(Keep::Newer, a, b), on, "{a:?} {b:?}");
        }
        assert_eq!(kept(Keep::Enabled, "1.0", "2.0"), on);
        assert_eq!(kept(Keep::Disabled, "2.0", "1.0"), off);
        // Whatever is searched for, all of them count.
        s.search = "B".into();
        assert_eq!(s.duplicated(), [on]);
    }

    #[test]
    fn a_plugin_enabled_twice_is_one_duplicate() {
        let (mut s, on, _) = state();
        let own = std::env::temp_dir().join("own");
        s.plugins.truncate(1);
        let mut second = s.plugins[0].clone();
        (second.path, second.root, second.folder_kind) = (own.join("A.vst3"), own, FolderKind::PerUser);
        let second_path = second.path.clone();
        s.plugins.push(second);
        s.copies = scan::copies(&s.plugins);
        s.resolving = s.duplicated();
        assert_eq!(s.resolving, [on.clone()], "listed once");
        // Whatever is chosen, the newer one stays, and otherwise the one for every account.
        for keep in Keep::ALL {
            s.keep = keep;
            s.plugins[1].meta.version = None;
            assert_eq!(s.resolved()[0].0.path, on);
            for (i, v) in [(0, "1.9"), (1, "1.10")] {
                s.plugins[i].meta.version = pm_core::Field::new(v, pm_core::Source::FileDetails);
            }
            assert_eq!(s.resolved()[0].0.path, second_path);
        }
        // They don't get in each other's way, so both can be disabled.
        let both = [on, second_path];
        s.plan(&both, false);
        assert_eq!(s.pending.len(), 2);
        s.selection.replace(both.clone());
        s.tidy();
        assert!(view::group(&s).can_enable);
    }

    #[test]
    fn what_waits_to_be_applied_is_listed() {
        let (mut s, on, other) = state();
        assert!(view::waiting(&s).is_empty());
        s.tidy();
        let all = s.shown.clone();
        s.plan(&all, true);
        s.plan(&[on], false);
        assert!(!s.pending.contains(&other));
        let said: Vec<String> = view::waiting(&s).iter().map(|i| format!("{} {}", i.detail, i.name)).collect();
        assert_eq!(said, ["Disable A", "Enable B"]);
    }

    #[test]
    fn selecting_both_copies_keeps_both() {
        let (mut s, on, other) = state();
        s.selection.replace([on.clone(), other]);
        assert!(s.keepable().is_empty());
        s.selection.replace([on.clone()]);
        assert_eq!(s.keepable(), [on]);
    }

    #[test]
    fn the_list_on_show_follows_the_filters_and_the_order() {
        let (mut s, on, other) = state();
        let names = |s: &State| s.on_show(|_| true).iter().map(|p| p.name()).collect::<String>();
        s.tidy();
        assert_eq!(names(&s), "AAB");
        s.sort = (1, true);
        s.tidy();
        assert_eq!(names(&s), "BAA");
        s.status = 1;
        s.tidy();
        assert_eq!(s.shown, [on.clone()]);
        assert_eq!(s.on_show(|p| p == other).len(), 0, "hidden by the filter");
        // A plugin that a scan no longer finds.
        s.plugins.retain(|p| p.path != on);
        assert!(names(&s).is_empty());
    }
}
