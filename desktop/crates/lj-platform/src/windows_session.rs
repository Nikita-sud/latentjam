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
//! Windows waits some five seconds for the answer of a program without a visible window, then
//! stops it. While there is a reason to wait for longer ([`session_end_waits_for`]) the program
//! gives it to Windows, which then shows it and leaves it to the person whether to wait or to end
//! the program all the same.
//!
//! An installer that is to replace the running program asks in the same two messages, with a mark
//! on them (`ENDSESSION_CLOSEAPP`): the system's Restart Manager sends them. The uninstaller sends
//! the same two itself. The session goes on then and nobody stops the process, so after the saving
//! the program closes its own window.

use std::io::Write;
use std::sync::mpsc;
use std::sync::{Mutex, Once, PoisonError};

use windows_sys::core::BOOL;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Shutdown::{ShutdownBlockReasonCreate, ShutdownBlockReasonDestroy};
use windows_sys::Win32::System::Threading::GetCurrentProcessId;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, EnumWindows, GetMessageW,
    GetWindowThreadProcessId, IsWindowVisible, PostMessageW, RegisterClassW, TranslateMessage,
    ENDSESSION_CLOSEAPP, MSG, WM_CLOSE, WM_ENDSESSION, WM_QUERYENDSESSION, WNDCLASSW,
    WS_OVERLAPPED,
};

/// The class of the hidden window, for those who look for it from outside: the checks, and the
/// uninstaller, which asks the running program to close (`tools/desktop/windows/latentjam.iss`).
pub const SESSION_END_WINDOW_CLASS: &str = "LatentJamSessionEnd";

static HANDLER: Mutex<Option<Box<dyn Fn() + Send>>> = Mutex::new(None);
static WINDOW: Once = Once::new();

type Reason = Box<dyn Fn() -> Option<String> + Send>;
static REASON: Mutex<Option<Reason>> = Mutex::new(None);

/// `reason` is asked when the session is about to end: the words Windows shows while the handler
/// of [`on_session_end`] takes longer than a few seconds, or `None` when it will not.
pub fn session_end_waits_for(reason: impl Fn() -> Option<String> + Send + 'static) {
    *REASON.lock().unwrap_or_else(PoisonError::into_inner) = Some(Box::new(reason));
}

/// Gives Windows the reason to wait, when there is one. On the thread of `window`, as Windows
/// asks.
fn ask_for_time(window: HWND) {
    let reason = REASON.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(words) = reason.as_ref().and_then(|r| r()) {
        let words: Vec<u16> = words.encode_utf16().chain(Some(0)).collect();
        // SAFETY: a window of this thread; Windows copies the NUL-terminated words.
        unsafe { ShutdownBlockReasonCreate(window, words.as_ptr()) };
    }
}

/// Calls `handler` when Windows ends the session: signing out, restarting, shutting down. The
/// process is stopped right after the handler returns, and Windows waits only a few seconds for
/// it (but see [`session_end_waits_for`]), so it saves and does nothing else.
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
        note("[app] no window for the end of the session: its saving will be skipped");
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
        WM_QUERYENDSESSION => {
            ask_for_time(window);
            1
        }
        // "It is ending" (or, with 0, "it is not after all": somebody else said no).
        WM_ENDSESSION => {
            if wparam != 0 {
                let make_way = lparam & ENDSESSION_CLOSEAPP as LPARAM != 0;
                if let Some(handler) = HANDLER
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .as_ref()
                {
                    handler();
                }
                // SAFETY: a window of this thread; without a reason given this does nothing.
                unsafe { ShutdownBlockReasonDestroy(window) };
                // After the saving, which a log no one reads must not hold up; then the last
                // lines are in the log before Windows stops the process.
                note(if make_way {
                    "[app] an installer asks the program to close"
                } else {
                    "[app] Windows is ending the session"
                });
                crate::log::finish();
                if make_way {
                    close_visible_windows();
                }
            } else {
                // SAFETY: as above.
                unsafe { ShutdownBlockReasonDestroy(window) };
            }
            0
        }
        // SAFETY: passes on exactly what Windows handed in.
        _ => unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
}

/// A line on the standard error, lost when no one takes it. The analysis process runs this code
/// too, and its standard error is the pipe of the app's log: broken once the app is gone, and
/// `eprintln!` would panic there, ending the process before its work is saved.
fn note(line: &str) {
    let _ = writeln!(std::io::stderr(), "{line}");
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
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::Arc;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        FindWindowExW, SendMessageTimeoutW, SendMessageW, SMTO_NORMAL,
    };

    /// The hidden window of the process `of` (another program under test may have one too).
    fn window_of(of: u32) -> HWND {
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
                if pid == of {
                    return window;
                }
            }
        }
    }

    #[test]
    fn the_uninstaller_looks_for_this_window() {
        let script = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../tools/desktop/windows/latentjam.iss"
        );
        let script = std::fs::read_to_string(script).expect("the installer script is there");
        assert!(script.contains(&format!("'{SESSION_END_WINDOW_CLASS}'")));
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
        // SAFETY: takes nothing and cannot fail.
        let window = window_of(unsafe { GetCurrentProcessId() });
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

    /// The reason is Windows' to show from the question on, and gone once the saving is done.
    #[test]
    fn a_long_saving_gives_windows_its_reason() {
        use windows_sys::Win32::System::Shutdown::ShutdownBlockReasonQuery;
        if std::env::var_os(REASON_ENV).is_none() {
            // The handlers are the process's: a process of its own, beside the other tests.
            let module = module_path!().split_once("::").unwrap().1;
            let status = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    &format!("{module}::a_long_saving_gives_windows_its_reason"),
                ])
                .env(REASON_ENV, "1")
                .status()
                .unwrap();
            assert!(status.success(), "{status}");
            return;
        }
        fn given(window: HWND) -> Option<String> {
            let mut words = [0u16; 64];
            let mut length = words.len() as u32;
            // SAFETY: a live window, and a valid place of the length told.
            let ok = unsafe { ShutdownBlockReasonQuery(window, words.as_mut_ptr(), &mut length) };
            let end = words.iter().position(|&c| c == 0).unwrap_or(0);
            (ok != 0).then(|| String::from_utf16_lossy(&words[..end]))
        }
        session_end_waits_for(|| Some("Saving…".into()));
        let seen = Arc::new(Mutex::new(None));
        let in_handler = seen.clone();
        on_session_end(move || {
            // SAFETY: takes nothing and cannot fail.
            let window = window_of(unsafe { GetCurrentProcessId() });
            *in_handler.lock().unwrap() = given(window);
        });
        // SAFETY: as in the test above.
        let window = window_of(unsafe { GetCurrentProcessId() });
        unsafe {
            assert_eq!(SendMessageW(window, WM_QUERYENDSESSION, 0, 0), 1);
            SendMessageW(window, WM_ENDSESSION, 1, 0);
        }
        assert_eq!(seen.lock().unwrap().as_deref(), Some("Saving…"));
        assert_eq!(given(window), None);
    }

    const REASON_ENV: &str = "LJ_SESSION_REASON_TEST";
    const CHILD_ENV: &str = "LJ_SESSION_TEST_CHILD";

    /// Not a test of its own: the process the test below starts. It says when it listens and
    /// when its handler has run, and ends well when its input closes.
    #[test]
    fn session_child_entry() {
        if std::env::var_os(CHILD_ENV).is_none() {
            return;
        }
        on_session_end(|| println!("\nsaved"));
        println!("\nlistening");
        let mut rest = String::new();
        let _ = std::io::stdin().read_line(&mut rest);
    }

    /// The analysis process outlives an app that crashed: its standard error is a broken pipe
    /// then. Asked to end, it still saves and lives on to finish.
    #[test]
    fn a_broken_standard_error_does_not_stop_the_saving() {
        let module = module_path!().split_once("::").unwrap().1;
        for closing in [0, ENDSESSION_CLOSEAPP as LPARAM] {
            let mut child = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", &format!("{module}::session_child_entry")])
                .arg("--nocapture")
                .env(CHILD_ENV, "1")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            drop(child.stderr.take());
            let input = child.stdin.take();
            let mut said = BufReader::new(child.stdout.take().unwrap()).lines();
            assert!(said.any(|l| l.unwrap() == "listening"), "it never listened");
            let window = window_of(child.id());
            let mut answer = 0usize;
            // SAFETY: a message with no pointers in it, and a valid place for the answer.
            let answered = unsafe {
                SendMessageTimeoutW(
                    window,
                    WM_ENDSESSION,
                    1,
                    closing,
                    SMTO_NORMAL,
                    20_000,
                    &mut answer,
                )
            };
            // Its input closes: a child that is still there ends, and its output with it.
            drop(input);
            assert!(said.any(|l| l.unwrap() == "saved"), "it did not save");
            assert_ne!(answered, 0, "it did not answer");
            let status = child.wait().unwrap();
            assert!(status.success(), "{status}");
        }
    }
}
