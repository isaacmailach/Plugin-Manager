//! Connects the interface to the core. Slow work runs on another thread, so the window
//! never freezes; everything else happens here on the main thread.

use crate::selection::Selection;
use crate::{Api, App, Ask, view};
use futures_channel::oneshot;
use pm_core::elevate;
use pm_core::folders;
use pm_core::ops::{Op, OpResult, toggle};
use pm_core::scan::{self, ScanResult, scan};
use pm_core::store::{ExtraFolder, HistoryEntry, Override, Overrides, Settings, Store, now, override_key};
use pm_core::{FolderIssue, FolderKind, Format, Metadata, PermStatus, Plugin, PluginFolder};
use slint::{ComponentHandle, Model};
use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::rc::Rc;

pub struct State {
    pub store: Store,
    pub settings: Settings,
    pub overrides: Overrides,
    pub history: Vec<HistoryEntry>,
    pub plugins: Vec<Plugin>,
    /// What each plugin says about itself, before your edits.
    pub original: HashMap<PathBuf, Metadata>,
    pub issues: Vec<FolderIssue>,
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
    pub permissions_supported: bool,
    answer: Option<oneshot::Sender<bool>>,
}

#[derive(Default)]
pub struct Choice {
    pub on: Vec<Format>,
    pub found: HashMap<Format, usize>,
}

impl State {
    fn new(store: Store) -> State {
        State {
            settings: store.settings(),
            overrides: store.overrides(),
            history: store.history(),
            store,
            plugins: Vec::new(),
            original: HashMap::new(),
            issues: Vec::new(),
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
        self.original = result.plugins.iter().map(|p| (p.path.clone(), p.meta.clone())).collect();
        self.plugins = result.plugins;
        self.issues = result.folder_issues;
        self.apply_edits();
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

    fn apply_edits(&mut self) {
        for p in &mut self.plugins {
            p.meta = self.original.get(&p.path).cloned().unwrap_or_default();
            if let Some(edit) = self.overrides.get(&override_key(&p.file_name())) {
                edit.apply(&mut p.meta);
            }
        }
    }

    pub fn will_be_enabled(&self, p: &Plugin) -> bool {
        p.enabled != self.pending.contains(&p.path)
    }

    /// Marks plugins to become enabled or disabled when changes are applied.
    fn plan(&mut self, paths: &[PathBuf], enable: bool) {
        for p in self.plugins.iter().filter(|p| paths.contains(&p.path)) {
            if p.enabled == enable {
                self.pending.remove(&p.path);
            } else {
                self.pending.insert(p.path.clone());
            }
        }
    }

    fn selected_paths(&self) -> Vec<PathBuf> {
        self.plugins.iter().map(|p| &p.path).filter(|p| self.selection.contains(p)).cloned().collect()
    }

    fn shown_paths(&self) -> Vec<PathBuf> {
        self.visible().iter().map(|p| p.path.clone()).collect()
    }

    /// Drops choices that no longer fit what's on screen.
    fn tidy(&mut self) {
        if let Some(v) = &self.vendor
            && !self.plugins.iter().any(|p| view::text(&p.meta.vendor) == *v)
        {
            self.vendor = None;
        }
        if self.format.is_some_and(|f| !self.formats().contains(&f)) {
            self.format = None;
        }
        let shown = self.shown_paths();
        self.selection.keep_shown(&shown);
    }

    /// The plugins to show, filtered and sorted.
    pub fn visible(&self) -> Vec<&Plugin> {
        let words: Vec<String> = self.search.to_lowercase().split_whitespace().map(Into::into).collect();
        let mut list: Vec<&Plugin> = self
            .plugins
            .iter()
            .filter(|p| match self.status {
                1 => p.enabled,
                2 => !p.enabled,
                3 => self.pending.contains(&p.path),
                4 => p.perm.needs_repair(),
                _ => true,
            })
            .filter(|p| self.format.is_none_or(|f| p.format == f))
            .filter(|p| self.vendor.as_deref().is_none_or(|v| view::text(&p.meta.vendor) == v))
            .filter(|p| {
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
            })
            .collect();

        let (column, down) = self.sort;
        // Blanks go last whichever way the list is sorted.
        let by_text = |a: String, b: String| match (a.is_empty(), b.is_empty()) {
            (true, false) => Ordering::Greater,
            (false, true) => Ordering::Less,
            _ if down => view::natural(&b, &a),
            _ => view::natural(&a, &b),
        };
        list.sort_by(|a, b| {
            match column {
                0 if down => a.enabled.cmp(&b.enabled),
                0 => b.enabled.cmp(&a.enabled),
                2 => by_text(view::text(&a.meta.vendor), view::text(&b.meta.vendor)),
                3 => by_text(view::category(a), view::category(b)),
                4 => by_text(view::text(&a.meta.version), view::text(&b.meta.version)),
                5 => by_text(view::text(&a.meta.sdk_version), view::text(&b.meta.sdk_version)),
                6 if down => b.format.cmp(&a.format),
                6 => a.format.cmp(&b.format),
                _ => by_text(a.name(), b.name()),
            }
            .then_with(|| view::natural(&a.name(), &b.name()))
        });
        list
    }
}

#[derive(Clone)]
struct Ctx {
    ui: slint::Weak<App>,
    state: Rc<RefCell<State>>,
}

/// Runs `work` on another thread and waits without blocking the window.
async fn background<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    let (tx, rx) = oneshot::channel();
    std::thread::spawn(move || {
        let _ = tx.send(work());
    });
    rx.await.ok()
}

impl Ctx {
    fn api<R>(&self, f: impl FnOnce(Api) -> R) -> Option<R> {
        self.ui.upgrade().map(|ui| f(ui.global::<Api>()))
    }

    fn refresh(&self) {
        self.state.borrow_mut().tidy();
        self.api(|api| view::refresh(&api, &self.state.borrow()));
    }

    fn say(&self, text: impl Into<String>, bad: bool) {
        let text = text.into();
        self.api(|api| {
            api.set_message(text.into());
            api.set_message_bad(bad);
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

    fn spawn<F: Future<Output = ()> + 'static>(&self, work: impl FnOnce(Ctx) -> F) {
        let _ = slint::spawn_local(work(self.clone()));
    }

    async fn confirm(&self, title: &str, items: &str, body: &str, action: &str) -> bool {
        let (tx, rx) = oneshot::channel();
        self.state.borrow_mut().answer = Some(tx);
        self.api(|api| {
            api.set_ask(Ask {
                title: title.into(),
                items: items.into(),
                body: body.into(),
                action: action.into(),
            });
            api.set_asking(true);
        });
        let yes = rx.await.unwrap_or(false);
        self.api(|api| api.set_asking(false));
        yes
    }

    async fn rescan(&self) {
        self.busy("Scanning your plugins…");
        let folders = self.state.borrow().folders();
        let dir = self.state.borrow().store.dir().to_path_buf();
        let done = background(move || {
            let store = Store::at(dir);
            let mut cache = store.cache();
            let result = scan(&folders, &mut cache);
            let _ = store.save_cache(&cache); // only a speed-up, so failing is harmless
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
        let (jobs, enabling) = {
            let s = self.state.borrow();
            let chosen: Vec<&Plugin> = s.plugins.iter().filter(|p| s.pending.contains(&p.path)).collect();
            let enabling: HashSet<String> =
                chosen.iter().filter(|p| !p.enabled).map(|p| p.name()).collect();
            let jobs = chosen
                .iter()
                .filter_map(|p| Some((p.name(), toggle(&p.path, &p.root, p.enabled)?)))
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
        let title = match names.len() {
            0 => return,
            1 => "Repair this plugin's permissions?".to_string(),
            n => format!("Repair permissions for {n} plugins?"),
        };
        let yes = self
            .confirm(
                &title,
                &names.join("\n"),
                "This clears permissions set on the plugin itself, so it follows its folder's instead. \
                 The current ones are saved first, so you can undo this from History. \
                 Close your DAW before you start.",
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
                "Fix this folder's permissions?",
                &path.display().to_string(),
                "Every account will still be able to use your plugins, but adding, replacing or deleting \
                 them will need an administrator's approval, which is how Windows sets it up. \
                 Plugins that follow this folder's permissions change with it. You can undo this from History.",
                "Fix folder",
            )
            .await;
        if yes {
            let name = path.display().to_string();
            self.change(vec![(name, Op::RepairFolder { root: path })], |d| {
                format!("Fixed permissions for {}", view::list(d))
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

fn format_at(id: i32) -> Option<Format> {
    Format::ALL.get(usize::try_from(id).ok()?).copied()
}

pub fn run() -> Result<(), slint::PlatformError> {
    let ui = App::new()?;
    let state = Rc::new(RefCell::new(State::new(Store::open_default())));
    let ctx = Ctx { ui: ui.as_weak(), state };
    let api = ui.global::<Api>();
    api.set_version(env!("CARGO_PKG_VERSION").into());

    // Leaving halfway through a change would lose the record needed to undo it.
    let c = ctx.clone();
    let can_quit = move || c.api(|api| api.get_busy().is_empty()).unwrap_or(true);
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
            let mut s = c.state.borrow_mut();
            let shown = s.shown_paths();
            s.selection.click(Path::new(path.as_str()), ctrl, shift, &shown);
        }
        c.refresh();
    });

    let c = ctx.clone();
    api.on_select_all(move || {
        {
            let mut s = c.state.borrow_mut();
            let shown = s.shown_paths();
            s.selection.replace(shown);
        }
        c.refresh();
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
    api.on_save_edit(move |path, name, vendor, category, vst| {
        let saved = {
            let mut s = c.state.borrow_mut();
            let path = PathBuf::from(path.as_str());
            let Some(plugin) = s.find(&path).cloned() else { return };
            let original = Plugin { meta: s.original.get(&path).cloned().unwrap_or_default(), ..plugin };
            // Only keep what differs, so later plugin updates still show through.
            let keep = |new: slint::SharedString, old: String| {
                let new = new.trim();
                if new == old { String::new() } else { new.to_string() }
            };
            let edit = Override {
                name: keep(name, original.name()),
                vendor: keep(vendor, view::text(&original.meta.vendor)),
                category: keep(category, view::category(&original)),
                sdk_version: keep(vst, view::text(&original.meta.sdk_version)),
            };
            let key = override_key(&original.file_name());
            if edit.is_empty() {
                s.overrides.remove(&key);
            } else {
                s.overrides.insert(key, edit);
            }
            s.apply_edits();
            s.store.save_overrides(&s.overrides)
        };
        c.check(saved);
        c.refresh();
    });

    let c = ctx.clone();
    api.on_show_in_folder(move |path| {
        if show_in_folder(Path::new(path.as_str())).is_err() {
            c.say("Couldn't open that folder.", true);
        }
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

    #[cfg(debug_assertions)]
    if let Some(page) = crate::demo::requested() {
        crate::demo::fill(&mut ctx.state.borrow_mut());
        ctx.refresh();
        ui.set_page(page % 4);
        if std::env::args().any(|a| a == "--dark") {
            ui.invoke_use_dark();
        }
        return ui.run();
    }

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
