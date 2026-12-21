// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Signing out, restarting and shutting down. Windows does not close the program's window then:
//! it asks every window "may the session end?", tells them "it is ending", and stops the process
//! as soon as they have answered. The window toolkit answers both the default way and its `run`
//! never returns, so what has to be saved on exit would not be.
//!
//! A small hidden window on a thread of its own takes the two messages here. A window closed by
//! its cross, from the taskbar or with Alt+F4 is another matter: the toolkit sees that close and
//! `run` returns as usual.
//!
//! An installer that is to replace the running program asks in the same two messages, with a mark
//! on them (`ENDSESSION_CLOSEAPP`): the system's Restart Manager sends them. The session goes on
//! then and nobody stops the process, so after the saving the program closes its own window.

use std::sync::mpsc;
use std::sync::{Mutex, Once, PoisonError};

use windows_sys::core::BOOL;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::GetCurrentProcessId;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, EnumWindows, GetMessageW,
    GetWindowThreadProcessId, IsWindowVisible, PostMessageW, RegisterClassW, TranslateMessage,
    ENDSESSION_CLOSEAPP, MSG, WM_CLOSE, WM_ENDSESSION, WM_QUERYENDSESSION, WNDCLASSW,
    WS_OVERLAPPED,
};

/// The class of the hidden window, for checks that look for it from outside.
pub const SESSION_END_WINDOW_CLASS: &str = "LatentJamSessionEnd";

static HANDLER: Mutex<Option<Box<dyn Fn() + Send>>> = Mutex::new(None);
static WINDOW: Once = Once::new();

/// Calls `handler` when Windows ends the session: signing out, restarting, shutting down. The
/// process is stopped right after the handler returns, and Windows waits only a few seconds for
/// it, so it saves and does nothing else.
///
/// Also when an installer asks the program to make way for a new version; the program's visible
/// windows are then closed after the handler returns, as if by their cross.
///
/// It is not called when the program ends by itself. A second call replaces the handler of the
/// first.
pub fn on_session_end(handler: impl Fn() + Send + 'static) {
    *HANDLER.lock().unwrap_or_else(PoisonError::into_inner) = Some(Box::new(handler));
    WINDOW.call_once(|| {
        let (ready_tx, ready_rx) = mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("session-end".into())
            .spawn(move || run(ready_tx));
        if spawned.is_ok() {
            // Until the window is there a session's end would go unseen.
            let _ = ready_rx.recv();
        }
    });
}

/// Makes the hidden window and serves its messages for the life of the program.
fn run(ready: mpsc::Sender<()>) {
    let class: Vec<u16> = SESSION_END_WINDOW_CLASS
        .encode_utf16()
        .chain(Some(0))
        .collect();
    // SAFETY: plain window calls; the class name outlives them and the window procedure lives
    // for the whole program. The window is an ordinary top-level one, never shown: Windows asks
    // top-level windows about the session's end, and does not ask message-only ones.
    let window = unsafe {
        let instance = GetModuleHandleW(std::ptr::null());
        // SAFETY: all-zero is a valid empty class description.
        let mut description: WNDCLASSW = std::mem::zeroed();
        description.lpfnWndProc = Some(window_proc);
        description.hInstance = instance;
        description.lpszClassName = class.as_ptr();
        RegisterClassW(&description);
        CreateWindowExW(
            0,
            class.as_ptr(),
            class.as_ptr(),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            instance,
            std::ptr::null(),
        )
    };
    if window.is_null() {
        eprintln!("[app] no window for the end of the session: its saving will be skipped");
    }
    let _ = ready.send(());
    if window.is_null() {
        return;
    }
    // SAFETY: `message` is a valid place for each message; 0 means "quit" and -1 an error.
    unsafe {
        let mut message: MSG = std::mem::zeroed();
        while GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) > 0 {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}

unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        // "May the session end?" Yes: the player holds nothing a person must be asked about.
        WM_QUERYENDSESSION => 1,
        // "It is ending" (or, with 0, "it is not after all": somebody else said no).
        WM_ENDSESSION => {
            if wparam != 0 {
                let make_way = lparam & ENDSESSION_CLOSEAPP as LPARAM != 0;
                if make_way {
                    eprintln!("[app] an installer asks the program to close");
                } else {
                    eprintln!("[app] Windows is ending the session");
                }
                if let Some(handler) = HANDLER
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .as_ref()
                {
                    handler();
                }
                if make_way {
                    close_visible_windows();
                }
            }
            0
        }
        // SAFETY: passes on exactly what Windows handed in.
        _ => unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
}

/// Closes this process's visible top-level windows as their cross would: the toolkit's `run`
/// returns, and the program ends the usual way.
fn close_visible_windows() {
    unsafe extern "system" fn close(window: HWND, _: LPARAM) -> BOOL {
        let mut pid = 0u32;
        // SAFETY: a window Windows just named and a valid place for the answer; the message has
        // no pointers in it.
        unsafe {
            GetWindowThreadProcessId(window, &mut pid);
            if pid == GetCurrentProcessId() && IsWindowVisible(window) != 0 {
                PostMessageW(window, WM_CLOSE, 0, 0);
            }
        }
        1
    }
    // SAFETY: the callback takes nothing from the caller.
    unsafe { EnumWindows(Some(close), 0) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::Arc;
    use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowExW, SendMessageW};

    /// This process's hidden window (another program under test may have one too).
    fn own_window() -> HWND {
        let class: Vec<u16> = SESSION_END_WINDOW_CLASS
            .encode_utf16()
            .chain(Some(0))
            .collect();
        let mut window: HWND = std::ptr::null_mut();
        loop {
            // SAFETY: the class name is NUL-terminated; the out-value is valid.
            unsafe {
                window = FindWindowExW(
                    std::ptr::null_mut(),
                    window,
                    class.as_ptr(),
                    std::ptr::null(),
                );
                assert!(!window.is_null(), "the hidden window is not there");
                let mut pid = 0u32;
                GetWindowThreadProcessId(window, &mut pid);
                if pid == GetCurrentProcessId() {
                    return window;
                }
            }
        }
    }

    #[test]
    fn the_end_of_the_session_reaches_the_handler_once_it_is_certain() {
        let first = Arc::new(AtomicU32::new(0));
        let second = Arc::new(AtomicU32::new(0));
        let counter = first.clone();
        on_session_end(move || {
            counter.fetch_add(1, Ordering::SeqCst);
        });
        // The later handler is the one that counts.
        let counter = second.clone();
        on_session_end(move || {
            counter.fetch_add(1, Ordering::SeqCst);
        });
        let window = own_window();
        // SAFETY: messages with no pointers in them to a live window of this process; each call
        // returns when the window's thread has answered.
        unsafe {
            // Asked: says yes, saves nothing yet.
            assert_ne!(SendMessageW(window, WM_QUERYENDSESSION, 0, 0), 0);
            assert_eq!(second.load(Ordering::SeqCst), 0);
            // Called off: nothing.
            SendMessageW(window, WM_ENDSESSION, 0, 0);
            assert_eq!(second.load(Ordering::SeqCst), 0);
            // Ending: the handler has run by the time the message is answered.
            SendMessageW(window, WM_ENDSESSION, 1, 0);
        }
        assert_eq!(second.load(Ordering::SeqCst), 1);
        assert_eq!(first.load(Ordering::SeqCst), 0);
    }
}
