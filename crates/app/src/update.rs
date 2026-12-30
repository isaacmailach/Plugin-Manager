//! The "Update available" button and its dialog.

use crate::Api;
use crate::app::Ctx;
use pm_core::update::{self, Cancel, Outcome, Progress, Release};
use slint::ComponentHandle;
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

const DAY: Duration = Duration::from_secs(24 * 60 * 60);
const VERSION: &str = env!("CARGO_PKG_VERSION");

/// What the dialog says, and which buttons work.
struct View {
    text: String,
    bad: bool,
    action: &'static str,
    ready: bool,
    fixed: bool,
}

impl View {
    fn busy(text: impl Into<String>) -> View {
        View { text: text.into(), bad: false, action: "", ready: true, fixed: false }
    }
    fn fixed(text: &str) -> View {
        View { fixed: true, ..View::busy(text) }
    }
    fn failed(text: &str) -> View {
        View { bad: true, action: "Try again", ..View::busy(text) }
    }
    fn progress(p: Progress) -> View {
        match p {
            Progress::Downloading(percent) => View::busy(format!("Downloading, {percent}%")),
            Progress::Asking => View::fixed("Waiting for your permission in Windows"),
        }
    }
}

fn show_on(api: &Api, view: View) {
    api.set_update_state(view.text.into());
    api.set_update_bad(view.bad);
    api.set_update_action(view.action.into());
    api.set_update_ready(view.ready);
    api.set_update_fixed(view.fixed);
}

fn show(ctx: &Ctx, view: View) {
    ctx.api(|api| show_on(&api, view));
}

/// How the dialog starts.
fn open(ctx: &Ctx, release: &Release) {
    let installs = release.installer.is_some();
    let note = if installs { "Plugin Manager closes and the installer opens." } else { "The download page opens in your browser." };
    ctx.api(|api| api.set_update_note(format!("{note} Your settings and history are kept.").into()));
    let action = if installs { "Update" } else { "Download" };
    // Closing the app would lose them.
    let waiting = installs && !ctx.state.borrow().pending.is_empty();
    let text = if waiting { "Apply or discard your changes first.".into() } else { format!("Version {VERSION} is installed.") };
    show(ctx, View { action, ready: !waiting, ..View::busy(text) });
}

#[derive(Default)]
struct Updates {
    release: Option<Release>,
    running: Option<Arc<Cancel>>,
}

/// Connects the button, and looks for a new version now and once a day.
pub fn start(ctx: &Ctx) {
    let folder = ctx.state.borrow().store.dir().join("update");
    let old = folder.clone();
    std::thread::spawn(move || update::clean_up(&old));
    let updates = Rc::new(RefCell::new(Updates::default()));

    let look = {
        let (ctx, updates) = (ctx.clone(), updates.clone());
        move || {
            let updates = updates.clone();
            ctx.spawn(|c| async move {
                let found = crate::app::background(update::check).await.flatten();
                let mut u = updates.borrow_mut();
                // If GitHub can't be reached, what was found earlier still counts.
                if let (Some(release), None) = (found, &u.running) {
                    c.api(|api| api.set_update_version(release.version.as_str().into()));
                    u.release = Some(release);
                }
            });
        }
    };
    look();
    let timer = slint::Timer::default();
    timer.start(slint::TimerMode::Repeated, DAY, look);
    std::mem::forget(timer); // for as long as the app runs

    ctx.api(|api| {
        let (c, u) = (ctx.clone(), updates.clone());
        api.on_open_update(move || {
            if let Some(release) = &u.borrow().release {
                open(&c, release);
            }
        });
        let (c, u) = (ctx.clone(), updates.clone());
        api.on_start_update(move || begin(&c, &u, folder.clone()));
        api.on_cancel_update(move || {
            let mut u = updates.borrow_mut();
            let stopped = u.running.as_ref().is_none_or(|r| r.cancel());
            if stopped {
                u.running = None;
            }
            stopped
        });
    });
}

fn begin(ctx: &Ctx, updates: &Rc<RefCell<Updates>>, folder: PathBuf) {
    let Some(release) = updates.borrow().release.clone() else { return };
    let Some(installer) = release.installer.clone() else {
        if open::that_detached(release.page()).is_err() {
            show(ctx, View::failed("The download page could not be opened."));
        } else if let Some(ui) = ctx.ui.upgrade() {
            ui.set_updating(false);
        }
        return;
    };
    let running = Arc::new(Cancel::default());
    updates.borrow_mut().running = Some(running.clone());
    let updates = updates.clone();
    let ui = ctx.ui.clone();
    show(ctx, View::progress(Progress::Downloading(0)));
    ctx.spawn(|c| async move {
        let cancel = running.clone();
        let outcome = crate::app::background(move || {
            let shown = cancel.clone();
            let say = move |p: Progress| {
                let shown = shown.clone();
                let _ = ui.upgrade_in_event_loop(move |ui| {
                    // A cancelled download may still have something to say when the next one has started.
                    if !shown.is_cancelled() {
                        show_on(&ui.global::<Api>(), View::progress(p));
                    }
                });
            };
            update::install(&release.version, &installer, &folder, &cancel, say)
        })
        .await;
        if !updates.borrow().running.as_ref().is_some_and(|r| Arc::ptr_eq(r, &running)) {
            return; // cancelled
        }
        updates.borrow_mut().running = None;
        match outcome {
            Some(Outcome::Open) => {
                show(&c, View::fixed("Closing…"));
                let _ = slint::quit_event_loop();
            }
            Some(Outcome::Declined) => show(&c, View::failed("Permission was declined. Nothing was changed.")),
            Some(Outcome::Failed(why)) => show(&c, View::failed(why)),
            Some(Outcome::Cancelled) => {}
            None => show(&c, View::failed("The update could not be started.")),
        }
    });
}

/// Shows the button, and the dialog in one of its states.
#[cfg(debug_assertions)]
pub fn demo(ctx: &Ctx, state: &str) {
    let mut release = Release { version: "9.10.11".into(), installer: Some(Default::default()) };
    if state == "page" {
        release.installer = None;
    }
    if state != "waiting" {
        ctx.state.borrow_mut().pending.clear();
        ctx.refresh();
    }
    ctx.api(|api| api.set_update_version(release.version.as_str().into()));
    open(ctx, &release);
    match state {
        "downloading" => show(ctx, View::progress(Progress::Downloading(39))),
        "asking" => show(ctx, View::progress(Progress::Asking)),
        "declined" => show(ctx, View::failed("Permission was declined. Nothing was changed.")),
        "failed" => show(ctx, View::failed("The installer could not be verified and was not opened.")),
        _ => {}
    }
    if let Some(ui) = ctx.ui.upgrade() {
        ui.set_updating(state != "closed");
    }
    let c = ctx.clone();
    ctx.api(|api| {
        api.on_open_update(move || open(&c, &release));
        api.on_cancel_update(|| true);
    });
}
