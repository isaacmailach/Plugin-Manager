//! Keeps the app to one open window. Two would save their own undo history over each other's.

use std::fs::{File, OpenOptions, TryLockError};
use std::path::Path;
use std::time::Duration;

const LOCK_FILE: &str = "open.lock";
/// Which process has the lock. Kept apart from it, because Windows lets nobody else read a locked file.
const PROCESS_FILE: &str = "open.pid";

pub enum Start {
    /// Keep this for as long as the app runs. The system lets go of it even after a crash.
    /// It's empty if the folder doesn't allow locks, which is no reason not to start.
    First(Option<File>),
    /// Another window has it. `shown` is false if it couldn't be found.
    AlreadyOpen { shown: bool },
}

/// Claims the folder with the app's data, or brings the window that already has it to the front.
pub fn start(dir: &Path) -> Start {
    let _ = std::fs::create_dir_all(dir);
    let Ok(file) = OpenOptions::new().create(true).truncate(false).write(true).open(dir.join(LOCK_FILE)) else {
        return Start::First(None);
    };
    // The other one may still be opening its window, or be about to close.
    for wait in [0, 250, 500, 1000, 1000] {
        std::thread::sleep(Duration::from_millis(wait));
        match file.try_lock() {
            Ok(()) => {
                let _ = std::fs::write(dir.join(PROCESS_FILE), std::process::id().to_string());
                return Start::First(Some(file));
            }
            Err(TryLockError::Error(_)) => return Start::First(None),
            Err(TryLockError::WouldBlock) => {
                let process = std::fs::read_to_string(dir.join(PROCESS_FILE)).ok().and_then(|id| id.parse().ok());
                if process.is_some_and(show_window) {
                    return Start::AlreadyOpen { shown: true };
                }
            }
        }
    }
    Start::AlreadyOpen { shown: false }
}

/// Brings a process's window to the front, and back if it was minimized.
#[cfg(windows)]
pub fn show_window(process: u32) -> bool {
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GW_OWNER, GWL_EXSTYLE, GetWindow, GetWindowLongW, GetWindowThreadProcessId, IsIconic,
        IsWindowVisible, SW_RESTORE, SetForegroundWindow, ShowWindow, WS_EX_TOOLWINDOW,
    };
    use windows_sys::core::BOOL;

    struct Search {
        process: u32,
        found: HWND,
    }
    unsafe extern "system" fn look(window: HWND, search: LPARAM) -> BOOL {
        unsafe {
            let search = &mut *(search as *mut Search);
            let mut owner = 0;
            GetWindowThreadProcessId(window, &mut owner);
            // The window library has a window of its own that counts as visible but never shows.
            // It's in front of a minimized one.
            let real = GetWindowLongW(window, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW == 0;
            if owner == search.process
                && real
                && IsWindowVisible(window) != 0
                && GetWindow(window, GW_OWNER).is_null()
            {
                search.found = window;
                return 0; // stop looking
            }
            1
        }
    }
    let mut search = Search { process, found: std::ptr::null_mut() };
    unsafe {
        EnumWindows(Some(look), &raw mut search as LPARAM);
        if search.found.is_null() {
            return false;
        }
        if IsIconic(search.found) != 0 {
            ShowWindow(search.found, SW_RESTORE);
        }
        // If Windows refuses, it flashes the app's taskbar button instead.
        SetForegroundWindow(search.found);
        true
    }
}

/// Elsewhere an app can't bring another one's window to the front.
#[cfg(not(windows))]
fn show_window(_: u32) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_at_a_time() {
        let dir = tempfile::tempdir().unwrap();
        let first = start(dir.path());
        assert!(matches!(first, Start::First(Some(_))));
        assert!(matches!(start(dir.path()), Start::AlreadyOpen { shown: false }));
        drop(first);
        assert!(matches!(start(dir.path()), Start::First(Some(_))), "free again once it closes");
    }
}
