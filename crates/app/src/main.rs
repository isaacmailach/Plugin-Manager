// No console window behind the app in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
#[cfg(debug_assertions)]
mod demo;
#[cfg(windows)]
mod icon;
mod selection;
mod update;
mod view;

use pm_core::instance::{self, Start};

slint::include_modules!();

fn start() -> Start {
    // The demo saves nothing, so it can be open several times.
    #[cfg(debug_assertions)]
    if demo::requested().is_some() {
        return Start::First(None);
    }
    instance::start(pm_core::store::Store::open_default().dir())
}

fn main() {
    // The hidden administrator copy: do one job, then leave without opening a window.
    let args: Vec<_> = std::env::args_os().collect();
    if args.get(1).is_some_and(|a| a == pm_core::elevate::HELPER_FLAG) {
        let code = match (args.get(2), args.get(3).and_then(|a| a.to_str())) {
            (Some(job), Some(print)) => pm_core::elevate::helper_main(job.as_ref(), print),
            _ => 1,
        };
        std::process::exit(code);
    }

    // Held until the app closes.
    let _open = match start() {
        Start::First(lock) => lock,
        Start::AlreadyOpen { shown } => {
            if !shown {
                rfd::MessageDialog::new()
                    .set_title("Plugin Manager")
                    .set_description("Plugin Manager is already open.")
                    .show();
            }
            return;
        }
    };

    if let Err(e) = app::run() {
        rfd::MessageDialog::new()
            .set_level(rfd::MessageLevel::Error)
            .set_title("Plugin Manager")
            .set_description(format!("The app could not open its window.\n\n{e}"))
            .show();
        std::process::exit(1);
    }
}
