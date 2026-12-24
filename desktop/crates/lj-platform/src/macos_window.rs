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
//! A window nobody can see need not be drawn: [`on_window_visibility`] tells when that is so.
//!
//! All the functions can be called from any thread. The work is done on the main thread, and
//! the handlers are called there.

use std::cell::{Cell, RefCell};
use std::ptr::NonNull;
use std::rc::Rc;
use std::sync::{Mutex, PoisonError};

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
    NSObjectProtocol, NSPoint, NSRect, NSSize, NSString,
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

/// Takes every window of the app off the screen at once, for an [`on_will_terminate`] handler
/// that has to wait: the program looks ended, as it is but for its last file, and not hung. Does
/// nothing off the main thread.
pub fn hide_all_windows() {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    // SAFETY: `windows` is an NSArray of the app's windows, read below its count; `orderOut:`
    // takes any sender or none.
    unsafe {
        let windows: Retained<AnyObject> = msg_send![&app, windows];
        let count: usize = msg_send![&*windows, count];
        for i in 0..count {
            let window: Retained<AnyObject> = msg_send![&*windows, objectAtIndex: i];
            let _: () = msg_send![&*window, orderOut: Option::<&AnyObject>::None];
        }
    }
}

/// Ends the app as ⌘Q does ([`on_will_terminate`] is called); from any thread.
pub fn quit_app() {
    on_main(|mtm| NSApplication::sharedApplication(mtm).terminate(None));
}

/// Calls `handler` with whether any part of the window can be seen on a screen, at once with the
/// answer of the moment and then each time the answer changes. It is `false` while the window is
/// taken away by [`hide_window`], the app is hidden (⌘H), the window is in the Dock, fully
/// covered by other windows, on another Space, or the display is asleep or locked. A window
/// nobody can see need not be drawn.
///
/// The handler is called on the main thread. An id that is not one of the app's windows gets no
/// call at all. See [`hide_window`] for `raw_id`.
pub fn on_window_visibility(raw_id: u64, handler: impl Fn(bool) + Send + 'static) {
    on_main(move |mtm| {
        let Some(window) = window_of(mtm, raw_id) else {
            return;
        };
        let last: Cell<Option<bool>> = Cell::new(None);
        let tell = {
            let window = window.clone();
            move || {
                let visible = can_be_seen(mtm, &window);
                remember(raw_id, visible);
                if last.replace(Some(visible)) != Some(visible) {
                    handler(visible);
                }
            }
        };
        tell();
        let block = RcBlock::new(move |_: NonNull<NSNotification>| tell());
        let center = NSNotificationCenter::defaultCenter();
        // The constants' values are their own names; spelled out so the crate needs no more of
        // AppKit. The first three are about this window, the last two about the whole app.
        let names: [(&str, bool); 5] = [
            ("NSWindowDidChangeOcclusionStateNotification", true),
            ("NSWindowDidMiniaturizeNotification", true),
            ("NSWindowDidDeminiaturizeNotification", true),
            ("NSApplicationDidHideNotification", false),
            ("NSApplicationDidUnhideNotification", false),
        ];
        for (name, of_window) in names {
            let name = NSString::from_str(name);
            let object: Option<&AnyObject> = of_window.then_some(&*window);
            // SAFETY: the documented signature; the block is called on the main thread, which
            // posts these notifications, and is kept by the center with the observer.
            let observer: Retained<NSObject> = unsafe {
                msg_send![
                    &*center,
                    addObserverForName: &*name,
                    object: object,
                    queue: Option::<&AnyObject>::None,
                    usingBlock: &*block,
                ]
            };
            // Kept for the life of the program.
            std::mem::forget(observer);
        }
    });
}

/// Whether any part of the window can be seen on a screen now; see [`on_window_visibility`].
///
/// On the main thread the window is asked. On another thread the answer is the last one
/// [`on_window_visibility`] learned for this window, and `true` if it never learned one.
pub fn window_is_visible(raw_id: u64) -> bool {
    if let Some(mtm) = MainThreadMarker::new() {
        if let Some(window) = window_of(mtm, raw_id) {
            return can_be_seen(mtm, &window);
        }
    }
    remembered(raw_id).unwrap_or(true)
}

/// How much of the top of the window the title bar takes, in points, when the window's content
/// runs under it (a transparent title bar over a full-size content view): the three window
/// buttons sit there, and clicks and drags in that strip belong to the system. The handler gets
/// the height now and again whenever it changes: nothing in full screen, where the system puts
/// the title bar away, and the bar's height again once the window is back.
///
/// A window whose content does not run under its title bar reports 0.
///
/// The handler is called on the main thread. An id that is not one of the app's windows gets no
/// call at all. See [`hide_window`] for `raw_id`.
pub fn on_title_bar_height(raw_id: u64, handler: impl Fn(f32) + Send + 'static) {
    on_main(move |mtm| {
        let Some(window) = window_of(mtm, raw_id) else {
            return;
        };
        let last: Cell<Option<f32>> = Cell::new(None);
        let tell = Rc::new({
            let window = window.clone();
            move |entering: bool| {
                // SAFETY: `window` is an NSWindow and this is the main thread.
                let height = if entering {
                    0.0
                } else {
                    unsafe { title_bar_of(&window) }
                };
                if last.replace(Some(height)) != Some(height) {
                    handler(height);
                }
            }
        });
        tell(false);
        // SAFETY: `window` is an NSWindow and this is the main thread.
        unsafe { answer_double_clicks_on_title_bar(&window) };
        let center = NSNotificationCenter::defaultCenter();
        // The constants' values are their own names; spelled out so the crate needs no more of
        // AppKit. On the way into full screen the buttons leave at once, before the style says
        // so; on the way out they are back only when the window is.
        let names: [(&str, bool); 4] = [
            ("NSWindowWillEnterFullScreenNotification", true),
            ("NSWindowDidEnterFullScreenNotification", false),
            ("NSWindowDidExitFullScreenNotification", false),
            ("NSWindowDidFailToEnterFullScreenNotification", false),
        ];
        for (name, entering) in names {
            let tell = tell.clone();
            let block = RcBlock::new(move |_: NonNull<NSNotification>| tell(entering));
            let name = NSString::from_str(name);
            // SAFETY: the documented signature; the block is called on the main thread, which
            // posts these notifications, and is kept by the center with the observer.
            let observer: Retained<NSObject> = unsafe {
                msg_send![
                    &*center,
                    addObserverForName: &*name,
                    object: Some(&*window),
                    queue: Option::<&AnyObject>::None,
                    usingBlock: &*block,
                ]
            };
            // Kept for the life of the program.
            std::mem::forget(observer);
        }
    });
}

/// `NSEventMaskLeftMouseUp`.
const MASK_LEFT_MOUSE_UP: u64 = 1 << 2;

/// A double click on the title bar does what the user chose in System Settings (zoom unless
/// told otherwise), as on every window. With the content running under the bar the click goes
/// to the content instead of the bar, so the system no longer does this by itself; dragging the
/// window by the bar it still does.
///
/// # Safety
/// `window` is an NSWindow, and this is the main thread.
unsafe fn answer_double_clicks_on_title_bar(window: &Retained<AnyObject>) {
    let window = window.clone();
    let block = RcBlock::new(move |event: NonNull<AnyObject>| -> *mut AnyObject {
        // SAFETY: the event is alive for the call, on the main thread; the messages are plain
        // NSEvent, NSWindow and NSUserDefaults accessors with the types Apple documents.
        unsafe {
            let event = event.as_ref();
            let of: *mut AnyObject = msg_send![event, window];
            let clicks: isize = msg_send![event, clickCount];
            if std::ptr::eq(of, Retained::as_ptr(&window)) && clicks == 2 {
                let at: NSPoint = msg_send![event, locationInWindow];
                let frame: NSRect = msg_send![&*window, frame];
                let bar = title_bar_of(&window);
                if on_title_bar(frame.size.height, at.y, bar) {
                    let defaults: Retained<AnyObject> =
                        msg_send![objc2::class!(NSUserDefaults), standardUserDefaults];
                    let key = NSString::from_str("AppleActionOnDoubleClick");
                    let choice: Option<Retained<NSString>> =
                        msg_send![&*defaults, stringForKey: &*key];
                    match double_click_action(choice.map(|c| c.to_string()).as_deref()) {
                        DoubleClick::Zoom => {
                            let _: () =
                                msg_send![&*window, performZoom: Option::<&AnyObject>::None];
                        }
                        DoubleClick::Minimize => {
                            let _: () = msg_send![
                                &*window,
                                performMiniaturize: Option::<&AnyObject>::None
                            ];
                        }
                        DoubleClick::Nothing => {}
                    }
                }
            }
        }
        // The event goes on to the window as it would have.
        event.as_ptr()
    });
    let monitor: Option<Retained<AnyObject>> = msg_send![
        objc2::class!(NSEvent),
        addLocalMonitorForEventsMatchingMask: MASK_LEFT_MOUSE_UP,
        handler: &*block,
    ];
    // Kept for the life of the program.
    std::mem::forget(monitor);
}

/// A point `y` up from the window's bottom edge lies on a title bar `bar` high at the top of a
/// window `height` high.
fn on_title_bar(height: f64, y: f64, bar: f32) -> bool {
    bar > 0.0 && y <= height && height - y < f64::from(bar)
}

#[derive(Debug, PartialEq, Eq)]
enum DoubleClick {
    Zoom,
    Minimize,
    Nothing,
}

/// What System Settings > Desktop & Dock says a double click on a title bar does. Unset, the
/// system zooms.
fn double_click_action(choice: Option<&str>) -> DoubleClick {
    match choice {
        Some("Minimize") => DoubleClick::Minimize,
        Some("None") => DoubleClick::Nothing,
        _ => DoubleClick::Zoom,
    }
}

/// The height of the title bar an ordinary window gets on this system, in points, before there
/// is a window to ask. 0 off the main thread.
pub fn title_bar_height() -> f32 {
    if MainThreadMarker::new().is_none() {
        return 0.0;
    }
    let content = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(200.0, 200.0));
    // SAFETY: a class method of NSWindow that only computes a rectangle, with the documented
    // argument types, sent on the main thread.
    let frame: NSRect = unsafe {
        msg_send![
            objc2::class!(NSWindow),
            frameRectForContentRect: content,
            styleMask: STYLE_TITLED,
        ]
    };
    bar_height(frame.size.height, content.size.height)
}

/// `NSWindowStyleMaskTitled`.
const STYLE_TITLED: usize = 1 << 0;
/// `NSWindowStyleMaskFullSizeContentView`.
const STYLE_FULL_SIZE_CONTENT: usize = 1 << 15;

/// # Safety
/// `window` is an NSWindow, and this is the main thread.
unsafe fn title_bar_of(window: &Retained<AnyObject>) -> f32 {
    let style: usize = msg_send![&**window, styleMask];
    if !runs_under_title_bar(style) {
        return 0.0;
    }
    let frame: NSRect = msg_send![&**window, frame];
    // The part of the content view nothing of the window's own covers.
    let free: NSRect = msg_send![&**window, contentLayoutRect];
    bar_height(frame.size.height, free.size.height)
}

/// The content runs under the title bar, and there is a title bar (none in full screen).
fn runs_under_title_bar(style: usize) -> bool {
    style & STYLE_FULL_SIZE_CONTENT != 0 && style & STYLE_FULL_SCREEN == 0
}

fn bar_height(frame: f64, content: f64) -> f32 {
    (frame - content).clamp(0.0, 200.0) as f32
}

/// `NSWindowOcclusionStateVisible`.
const OCCLUSION_VISIBLE: usize = 1 << 1;

fn can_be_seen(mtm: MainThreadMarker, window: &Retained<AnyObject>) -> bool {
    let app = NSApplication::sharedApplication(mtm);
    // SAFETY: plain NSWindow and NSApplication accessors with the types Apple documents, sent on
    // the main thread.
    let (on_screen, in_dock, occlusion, app_hidden): (bool, bool, usize, bool) = unsafe {
        (
            msg_send![&**window, isVisible],
            msg_send![&**window, isMiniaturized],
            msg_send![&**window, occlusionState],
            msg_send![&app, isHidden],
        )
    };
    seen(on_screen, in_dock, occlusion, app_hidden)
}

fn seen(on_screen: bool, in_dock: bool, occlusion: usize, app_hidden: bool) -> bool {
    on_screen && !in_dock && !app_hidden && occlusion & OCCLUSION_VISIBLE != 0
}

/// The last answer per window, for [`window_is_visible`] off the main thread.
static KNOWN: Mutex<Vec<(u64, bool)>> = Mutex::new(Vec::new());

fn remember(raw_id: u64, visible: bool) {
    let mut known = KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
    match known.iter_mut().find(|k| k.0 == raw_id) {
        Some(k) => k.1 = visible,
        None => known.push((raw_id, visible)),
    }
}

fn remembered(raw_id: u64) -> Option<bool> {
    let known = KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
    known.iter().find(|k| k.0 == raw_id).map(|k| k.1)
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

pub(super) fn on_main(work: impl FnOnce(MainThreadMarker) + Send + 'static) {
    DispatchQueue::main().exec_async(move || {
        if let Some(mtm) = MainThreadMarker::new() {
            work(mtm);
        }
    });
}

/// The app's window with this raw id. The toolkit's id is the window object's address; it is
/// only ever compared with the windows the app has, never used as a pointer.
pub(super) fn window_of(mtm: MainThreadMarker, raw_id: u64) -> Option<Retained<AnyObject>> {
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
    fn the_title_bar_takes_room_only_over_content_that_runs_under_it() {
        // An ordinary window: its content starts below the bar.
        assert!(!runs_under_title_bar(STYLE_TITLED));
        assert!(runs_under_title_bar(STYLE_TITLED | STYLE_FULL_SIZE_CONTENT));
        // Full screen puts the bar away.
        assert!(!runs_under_title_bar(
            STYLE_TITLED | STYLE_FULL_SIZE_CONTENT | STYLE_FULL_SCREEN
        ));
        assert_eq!(bar_height(832.0, 800.0), 32.0);
        assert_eq!(bar_height(800.0, 800.0), 0.0);
        // Never negative, whatever the system answers.
        assert_eq!(bar_height(800.0, 832.0), 0.0);
    }

    #[test]
    fn a_double_click_counts_only_on_the_title_bar() {
        // 832 high, a 32 px bar: its lowest point is 800 up from the bottom.
        assert!(on_title_bar(832.0, 820.0, 32.0));
        assert!(on_title_bar(832.0, 832.0, 32.0));
        assert!(!on_title_bar(832.0, 800.0, 32.0));
        assert!(!on_title_bar(832.0, 400.0, 32.0));
        // No bar (full screen, or content below the bar): nowhere.
        assert!(!on_title_bar(832.0, 830.0, 0.0));
        assert_eq!(double_click_action(None), DoubleClick::Zoom);
        assert_eq!(double_click_action(Some("Maximize")), DoubleClick::Zoom);
        assert_eq!(double_click_action(Some("Fill")), DoubleClick::Zoom);
        assert_eq!(double_click_action(Some("Minimize")), DoubleClick::Minimize);
        assert_eq!(double_click_action(Some("None")), DoubleClick::Nothing);
    }

    #[test]
    fn a_window_is_seen_only_when_nothing_takes_it_from_the_eye() {
        assert!(seen(true, false, OCCLUSION_VISIBLE, false));
        // Taken off the screen, in the Dock, the app hidden, fully covered.
        assert!(!seen(false, false, OCCLUSION_VISIBLE, false));
        assert!(!seen(true, true, OCCLUSION_VISIBLE, false));
        assert!(!seen(true, false, OCCLUSION_VISIBLE, true));
        assert!(!seen(true, false, 0, false));
        // Other bits of the occlusion state do not make it seen.
        assert!(!seen(true, false, 1 << 13, false));
    }

    #[test]
    fn the_last_answer_is_kept_per_window() {
        assert_eq!(remembered(0xABCD_0001), None);
        remember(0xABCD_0001, false);
        remember(0xABCD_0002, true);
        remember(0xABCD_0001, true);
        assert_eq!(remembered(0xABCD_0001), Some(true));
        assert_eq!(remembered(0xABCD_0002), Some(true));
        // Off the main thread, with nothing learned, a window counts as seen.
        assert!(std::thread::spawn(|| window_is_visible(0xABCD_0003))
            .join()
            .unwrap());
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
