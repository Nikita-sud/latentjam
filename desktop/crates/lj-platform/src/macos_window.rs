// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The window that can be closed while the app plays on, as Mac apps do: ⌘W and the red button
//! put the window away, the app stays in the Dock, a click on its Dock icon or Window > LatentJam
//! brings the same window back, and ⌘Q ends the app.
//!
//! The window is never destroyed for this: [`hide_window`] takes it off the screen and
//! [`show_window`] puts the very same window back, so whatever the window toolkit keeps for it
//! stays alive. The toolkit itself never closes the window on the red button; it only reports
//! the request, and the caller answers it with [`hide_window`].
//!
//! All four functions can be called from any thread. The work is done on the main thread, and
//! the handlers are called there.

use std::cell::{Cell, RefCell};
use std::ptr::NonNull;
use std::rc::Rc;

use block2::RcBlock;
use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{define_class, msg_send, sel, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSApplication, NSApplicationDidFinishLaunchingNotification,
    NSApplicationWillFinishLaunchingNotification, NSApplicationWillTerminateNotification,
};
use objc2_foundation::{
    NSAppleEventDescriptor, NSAppleEventManager, NSNotification, NSNotificationCenter, NSObject,
    NSObjectProtocol, NSString,
};

/// Four-character codes of the Apple event the system sends when the user asks for an app that
/// is already running (a click on its Dock icon, a second launch): class `aevt`, id `rapp`.
const CORE_EVENT_CLASS: u32 = u32::from_be_bytes(*b"aevt");
const REOPEN_APPLICATION: u32 = u32::from_be_bytes(*b"rapp");

/// `NSWindowStyleMaskFullScreen`.
const STYLE_FULL_SCREEN: usize = 1 << 14;

thread_local! {
    /// What [`on_reopen`] was given. Only the main thread has one.
    static REOPEN: RefCell<Option<Rc<dyn Fn()>>> = const { RefCell::new(None) };
}

/// Takes the window off the screen without destroying it. The app keeps running and stays in the
/// Dock. A window in full screen leaves full screen first, as a closed full-screen window does.
///
/// `raw_id` is the toolkit's raw window id (`iced::window::raw_id`); an id that is not one of
/// the app's windows does nothing.
pub fn hide_window(raw_id: u64) {
    on_main(move |mtm| {
        let Some(window) = window_of(mtm, raw_id) else {
            return;
        };
        // SAFETY: plain NSWindow messages with the argument types Apple documents, sent on the
        // main thread to a window the app holds.
        unsafe {
            let style: usize = msg_send![&*window, styleMask];
            if style & STYLE_FULL_SCREEN == 0 {
                let _: () = msg_send![&*window, orderOut: Option::<&AnyObject>::None];
            } else {
                hide_after_full_screen(&window);
                let _: () = msg_send![&*window, toggleFullScreen: Option::<&AnyObject>::None];
            }
        }
    });
}

/// Puts the window [`hide_window`] took away back on the screen, in front and active. Also
/// brings a minimized window out of the Dock. See [`hide_window`] for `raw_id`.
pub fn show_window(raw_id: u64) {
    on_main(move |mtm| {
        let Some(window) = window_of(mtm, raw_id) else {
            return;
        };
        let app = NSApplication::sharedApplication(mtm);
        // SAFETY: as in `hide_window`. `activate` is there from macOS 14, below the oldest
        // system the package names.
        unsafe {
            let minimized: bool = msg_send![&*window, isMiniaturized];
            if minimized {
                let _: () = msg_send![&*window, deminiaturize: Option::<&AnyObject>::None];
            }
            let _: () = msg_send![&*window, makeKeyAndOrderFront: Option::<&AnyObject>::None];
            let _: () = msg_send![&app, activate];
        }
    });
}

/// Calls `handler` each time the user asks for the running app again: a click on its Dock icon,
/// a second launch from Finder, or Window > LatentJam in the menu bar. It is called whether or
/// not a window is on the screen; answer it with [`show_window`].
///
/// The system's own answer to the Dock click (bringing a minimized window back) is replaced by
/// this one. A second call replaces the handler of the first.
pub fn on_reopen(handler: impl Fn() + Send + 'static) {
    on_main(move |mtm| {
        let first = REOPEN.with(|slot| slot.borrow_mut().replace(Rc::new(handler)).is_none());
        if first {
            listen_for_reopen(mtm);
        }
    });
}

/// Calls `handler` when the app is about to end through the system: ⌘Q, Quit in the menu or in
/// the Dock, logging out, shutting down. The process ends right after the handler returns and
/// the window toolkit's `run` never does, so what has to be saved on exit is saved here.
///
/// It is not called when the program ends by itself (`run` returning, `exit`).
pub fn on_will_terminate(handler: impl Fn() + Send + 'static) {
    on_main(move |_| {
        let block = RcBlock::new(move |_: NonNull<NSNotification>| handler());
        // SAFETY: the name is AppKit's constant, and the block is called on the main thread,
        // which posts this notification.
        let observer = unsafe {
            NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
                Some(NSApplicationWillTerminateNotification),
                None,
                None,
                &block,
            )
        };
        // Kept for the life of the program.
        std::mem::forget(observer);
    });
}

/// Runs what [`on_reopen`] was given. For the menu bar's Window > LatentJam.
pub(super) fn reopen() {
    // The handler is taken out of the slot first: it may call `on_reopen` again.
    let handler = REOPEN.with(|slot| slot.borrow().clone());
    if let Some(handler) = handler {
        handler();
    }
}

/// Keeps the app's windows out of the list the system puts at the end of the Window menu: the
/// menu names the window itself (Window > LatentJam), and with both there the name stood twice
/// while the window was on the screen.
pub(super) fn keep_out_of_window_list() {
    let block = RcBlock::new(|note: NonNull<NSNotification>| {
        // SAFETY: the notification is alive for the call; its object is the window that became
        // the main one, and `setExcludedFromWindowsMenu:` takes a BOOL. Main thread.
        unsafe {
            let window: Option<Retained<AnyObject>> = msg_send![note.as_ref(), object];
            if let Some(window) = window {
                let _: () = msg_send![&*window, setExcludedFromWindowsMenu: true];
            }
        }
    });
    // The constant's value is its own name; spelled out so the crate needs no more of AppKit.
    let name = NSString::from_str("NSWindowDidBecomeMainNotification");
    // SAFETY: the block is called on the main thread, which posts this notification.
    let observer = unsafe {
        NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
            Some(&name),
            None,
            None,
            &block,
        )
    };
    // Kept for the life of the program.
    std::mem::forget(observer);
}

fn on_main(work: impl FnOnce(MainThreadMarker) + Send + 'static) {
    DispatchQueue::main().exec_async(move || {
        if let Some(mtm) = MainThreadMarker::new() {
            work(mtm);
        }
    });
}

/// The app's window with this raw id. The toolkit's id is the window object's address; it is
/// only ever compared with the windows the app has, never used as a pointer.
fn window_of(mtm: MainThreadMarker, raw_id: u64) -> Option<Retained<AnyObject>> {
    let app = NSApplication::sharedApplication(mtm);
    // SAFETY: `windows` is an NSArray of the app's windows; `count` and `objectAtIndex:` are its
    // plain accessors, and every index is below the count.
    unsafe {
        let windows: Retained<AnyObject> = msg_send![&app, windows];
        let count: usize = msg_send![&*windows, count];
        (0..count)
            .map(|i| -> Retained<AnyObject> { msg_send![&*windows, objectAtIndex: i] })
            .find(|w| is_window(Retained::as_ptr(w) as usize, raw_id))
    }
}

fn is_window(address: usize, raw_id: u64) -> bool {
    raw_id != 0 && u64::try_from(address) == Ok(raw_id)
}

/// Takes `window` off the screen once it has left full screen; hiding it earlier would leave
/// its empty full-screen space behind.
///
/// # Safety
/// `window` is an NSWindow, and this is the main thread.
unsafe fn hide_after_full_screen(window: &Retained<AnyObject>) {
    let center = NSNotificationCenter::defaultCenter();
    let token: Rc<Cell<Option<Retained<NSObject>>>> = Rc::new(Cell::new(None));
    let block = {
        let (token, window, center) = (token.clone(), window.clone(), center.clone());
        RcBlock::new(move |_: NonNull<NSNotification>| {
            // Once only: the window may go to full screen and back many times later.
            let Some(observer) = token.take() else {
                return;
            };
            // SAFETY: the main thread posts this notification; the messages are as documented.
            unsafe {
                let _: () = msg_send![&*center, removeObserver: &*observer];
                let _: () = msg_send![&*window, orderOut: Option::<&AnyObject>::None];
            }
        })
    };
    // The constant's value is its own name; spelled out so the crate needs no more of AppKit.
    let name = NSString::from_str("NSWindowDidExitFullScreenNotification");
    let observer: Retained<NSObject> = msg_send![
        &*center,
        addObserverForName: &*name,
        object: &**window,
        queue: Option::<&AnyObject>::None,
        usingBlock: &*block,
    ];
    token.set(Some(observer));
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and the class does not implement `Drop`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "LJReopenTarget"]
    struct ReopenTarget;

    impl ReopenTarget {
        // SAFETY: the signature Apple documents for an Apple event handler: the event and the
        // reply, both descriptors, no return value.
        #[unsafe(method(reopenApplication:withReply:))]
        fn reopen_application(
            &self,
            _event: &NSAppleEventDescriptor,
            _reply: &NSAppleEventDescriptor,
        ) {
            reopen();
        }
    }

    // SAFETY: the protocol has no required methods.
    unsafe impl NSObjectProtocol for ReopenTarget {}
);

fn listen_for_reopen(mtm: MainThreadMarker) {
    // SAFETY: `init` is NSObject's initializer; the class has no ivars.
    let target: Retained<ReopenTarget> = unsafe { msg_send![mtm.alloc::<ReopenTarget>(), init] };
    // The event manager does not keep its handler alive, and the handler is needed for as long
    // as the program runs.
    let target: &'static ReopenTarget = Box::leak(Box::new(target));

    listen(target);
    // The application object installs its own handler for the same event while it launches. Ours
    // goes in again at both ends of the launch, so it is the one in place whichever comes later.
    let again = RcBlock::new(move |_: NonNull<NSNotification>| listen(target));
    let center = NSNotificationCenter::defaultCenter();
    // SAFETY: the names are AppKit's constants; the block is called on the main thread, which
    // posts these two notifications and is where `target` lives.
    unsafe {
        for name in [
            NSApplicationWillFinishLaunchingNotification,
            NSApplicationDidFinishLaunchingNotification,
        ] {
            let observer =
                center.addObserverForName_object_queue_usingBlock(Some(name), None, None, &again);
            std::mem::forget(observer);
        }
    }
}

fn listen(target: &ReopenTarget) {
    let manager = NSAppleEventManager::sharedAppleEventManager();
    let target: &AnyObject = target;
    // SAFETY: `target` answers the selector with the signature the manager calls it with, and it
    // is never freed.
    let _: () = unsafe {
        msg_send![
            &manager,
            setEventHandler: target,
            andSelector: sel!(reopenApplication:withReply:),
            forEventClass: CORE_EVENT_CLASS,
            andEventID: REOPEN_APPLICATION,
        ]
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_is_known_by_its_address_and_nothing_else() {
        assert!(is_window(0x6000_0123_4560, 0x6000_0123_4560));
        assert!(!is_window(0x6000_0123_4560, 0x6000_0123_4568));
        // No id (the toolkit had no window to name) matches no window.
        assert!(!is_window(0, 0));
    }

    #[test]
    fn reopening_with_no_handler_set_does_nothing() {
        reopen();
    }

    #[test]
    fn reopening_runs_the_handler_that_was_set() {
        let seen = Rc::new(Cell::new(0));
        let count = seen.clone();
        REOPEN.with(|slot| *slot.borrow_mut() = Some(Rc::new(move || count.set(count.get() + 1))));
        reopen();
        reopen();
        assert_eq!(seen.get(), 2);
        REOPEN.with(|slot| *slot.borrow_mut() = None);
    }
}
