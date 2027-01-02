//! The window's icon, in the taskbar and beside the title.

use std::cell::Cell;
use std::ptr::null_mut;

use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, HICON, ICON_BIG, ICON_SMALL, IMAGE_ICON, LR_DEFAULTCOLOR, LoadImageW, SM_CXICON, SM_CXSMICON,
    SendMessageW, WM_SETICON,
};

/// Where `build.rs` puts icon.ico.
const RESOURCE: u16 = 1;

thread_local! {
    /// The big and the small icon that were made here, to clean up when they're replaced.
    static MADE: Cell<[HICON; 2]> = const { Cell::new([null_mut(); 2]) };
}

/// Uses the drawings made for each size, at the scaling of the monitor the window is on. Slint gives
/// Windows one large picture to shrink, which leaves the lines thin and blurry.
pub fn set(window: &slint::Window) {
    let handle = window.window_handle();
    let Ok(RawWindowHandle::Win32(handle)) = handle.window_handle().map(|h| h.as_raw()) else { return };
    let window = handle.hwnd.get() as HWND;
    let mut made = MADE.get();
    for (made, (kind, metric)) in made.iter_mut().zip([(ICON_BIG, SM_CXICON), (ICON_SMALL, SM_CXSMICON)]) {
        // SAFETY: the window is open, and only icons made here are destroyed, once they're replaced.
        unsafe {
            let size = GetSystemMetricsForDpi(metric, GetDpiForWindow(window));
            let name = RESOURCE as usize as *const u16;
            let icon = LoadImageW(GetModuleHandleW(null_mut()), name, IMAGE_ICON, size, size, LR_DEFAULTCOLOR);
            if icon.is_null() {
                continue; // Slint's stays
            }
            SendMessageW(window, WM_SETICON, kind as usize, icon as isize);
            if !made.is_null() {
                DestroyIcon(*made);
            }
            *made = icon;
        }
    }
    MADE.set(made);
}
