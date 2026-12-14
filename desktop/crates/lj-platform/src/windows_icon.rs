// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// The window's icon on Windows. Explorer takes the program's icon from the file by itself, a
// window does not: the window library registers its windows without one, and the title bar, the
// taskbar and Alt+Tab then show the blank system picture. So the window is handed the two sizes
// Windows asks for, cut from the same icon the program file carries (resource 1).

use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use windows_sys::Win32::Foundation::{FreeLibrary, HMODULE, HWND};
use windows_sys::Win32::System::LibraryLoader::{
    GetModuleHandleW, LoadLibraryExW, LOAD_LIBRARY_AS_DATAFILE, LOAD_LIBRARY_AS_IMAGE_RESOURCE,
};
use windows_sys::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    LoadImageW, SendMessageW, ICON_BIG, ICON_SMALL, IMAGE_ICON, LR_DEFAULTCOLOR, SM_CXICON,
    SM_CXSMICON, SM_CYICON, SM_CYSMICON, WM_SETICON,
};

/// The number the icon has among the program's resources (`app/windows`).
const ICON_ID: usize = 1;

/// Gives the window the program's own icon, in the title bar and on the taskbar. `window` is the
/// window's handle as a number (what the window library calls its raw id). `false` when the
/// program carries no icon or the window is gone; nothing else changes then.
pub fn set_window_icons(window: u64) -> bool {
    // SAFETY: a null name asks for the module of the running program; the handle stays valid for
    // the life of the process and is not to be freed.
    let module = unsafe { GetModuleHandleW(std::ptr::null()) };
    set(module, window)
}

/// The same with the icon of another program file. For tests, where the running program is the
/// test and has no icon of its own.
#[doc(hidden)]
pub fn set_window_icons_of(program: &Path, window: u64) -> bool {
    let path: Vec<u16> = program.as_os_str().encode_wide().chain(Some(0)).collect();
    // SAFETY: `path` is NUL-terminated and outlives the call; the file is opened for its
    // resources only, no code of it runs. An icon made from a resource keeps its own copy of the
    // picture, so the file is let go once both are made.
    unsafe {
        let module = LoadLibraryExW(
            path.as_ptr(),
            std::ptr::null_mut(),
            LOAD_LIBRARY_AS_DATAFILE | LOAD_LIBRARY_AS_IMAGE_RESOURCE,
        );
        if module.is_null() {
            return false;
        }
        let done = set(module, window);
        FreeLibrary(module);
        done
    }
}

fn set(module: HMODULE, window: u64) -> bool {
    let hwnd = window as usize as HWND;
    // SAFETY: plain calls with values; a handle that is no window makes them return 0 or do
    // nothing. A number in place of a name pointer is how Windows takes a numbered resource. The
    // two icons live as long as the window shows them, which is the life of the program: they
    // are not destroyed.
    unsafe {
        let dpi = GetDpiForWindow(hwnd);
        if dpi == 0 {
            return false;
        }
        let mut all = true;
        for (kind, width, height) in [
            (ICON_BIG, SM_CXICON, SM_CYICON),
            (ICON_SMALL, SM_CXSMICON, SM_CYSMICON),
        ] {
            let icon = LoadImageW(
                module,
                ICON_ID as *const u16,
                IMAGE_ICON,
                GetSystemMetricsForDpi(width, dpi),
                GetSystemMetricsForDpi(height, dpi),
                LR_DEFAULTCOLOR,
            );
            if icon.is_null() {
                all = false;
            } else {
                SendMessageW(hwnd, WM_SETICON, kind as usize, icon as isize);
            }
        }
        all
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_handle_that_is_no_window_gets_nothing() {
        assert!(!set_window_icons(0));
        assert!(!set_window_icons_of(
            Path::new("C:\\no\\such\\program.exe"),
            0
        ));
    }
}
