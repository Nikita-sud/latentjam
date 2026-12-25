// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Where the window is among the screens on Windows, in pixels: the one measure all screens share,
// as each has its own scaling.

use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    MonitorFromPoint, MonitorFromRect, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTONULL,
    MONITOR_DEFAULTTOPRIMARY,
};
use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetClientRect, GetWindowRect, IsIconic, IsZoomed,
};

/// Dots per inch at 100 %.
const DPI_100: u32 = 96;

/// A title bar is about 31 logical pixels high. With some of its upper 24 on a screen there is
/// enough of it to take hold of; so there is with some of it further than 24 from both ends.
const TITLE_REACH: f32 = 24.0;

/// What a window is, and where.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowPlace {
    /// Neither maximised nor minimised.
    Own {
        /// The top-left corner of the whole window, in pixels.
        corner: (i32, i32),
        /// The size of the area inside its frame, in pixels.
        size: (u32, u32),
        /// The scaling the window has now, in dots per inch.
        dpi: u32,
    },
    Maximised,
    /// Minimised or gone.
    Away,
}

/// Where `window` is now (its handle as a number, what the window library calls its raw id). From
/// any thread.
pub fn window_place(window: u64) -> WindowPlace {
    let hwnd = window as usize as HWND;
    let mut whole = RECT::default();
    let mut inside = RECT::default();
    // SAFETY: plain calls with valid out-values; a handle that is no window makes them return 0.
    unsafe {
        if IsIconic(hwnd) != 0 {
            return WindowPlace::Away;
        }
        if IsZoomed(hwnd) != 0 {
            return WindowPlace::Maximised;
        }
        let dpi = GetDpiForWindow(hwnd);
        if dpi == 0 || GetWindowRect(hwnd, &mut whole) == 0 || GetClientRect(hwnd, &mut inside) == 0
        {
            return WindowPlace::Away;
        }
        WindowPlace::Own {
            corner: (whole.left, whole.top),
            size: (
                (inside.right - inside.left).max(0) as u32,
                (inside.bottom - inside.top).max(0) as u32,
            ),
            dpi,
        }
    }
}

/// The main screen's scaling, in dots per inch.
pub fn main_screen_dpi() -> u32 {
    // SAFETY: a plain call; there is always a main screen.
    dpi_of(unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) })
}

/// Whether a window `width` logical pixels wide with its corner at this pixel has its title bar on
/// a screen, where it can be taken hold of.
pub fn title_in_reach(corner: (i32, i32), width: f32) -> bool {
    let (x, y) = corner;
    // SAFETY: plain calls; `title` is a valid rectangle for the whole call.
    unsafe {
        let dpi = dpi_of(MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST));
        let pixels = |logical: f32| (logical * dpi as f32 / DPI_100 as f32).round() as i32;
        let title = RECT {
            left: x + pixels(TITLE_REACH),
            top: y,
            right: x + pixels(width - TITLE_REACH),
            bottom: y + pixels(TITLE_REACH),
        };
        !MonitorFromRect(&title, MONITOR_DEFAULTTONULL).is_null()
    }
}

fn dpi_of(screen: HMONITOR) -> u32 {
    let (mut x, mut y) = (0, 0);
    // SAFETY: the out-values are valid; a screen that is gone makes the call fail.
    let status = unsafe { GetDpiForMonitor(screen, MDT_EFFECTIVE_DPI, &mut x, &mut y) };
    if status >= 0 && x > 0 {
        x
    } else {
        DPI_100
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_title_on_no_screen_is_out_of_reach() {
        assert!(title_in_reach((40, 40), 1000.0));
        // Partly off to the left, its title still on the main screen.
        assert!(title_in_reach((-300, 40), 1000.0));
        assert!(!title_in_reach((90_000, 90_000), 1000.0));
        assert!(!title_in_reach((-90_000, 40), 1000.0));
    }

    #[test]
    fn a_handle_that_is_no_window_is_away() {
        assert_eq!(window_place(0), WindowPlace::Away);
    }
}
