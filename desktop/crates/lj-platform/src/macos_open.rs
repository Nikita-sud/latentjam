// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Files the user opens with the app from outside it on macOS: "Open With" in Finder, a double
//! click on a file whose type is the app's, a file dropped on the Dock icon.
//!
//! macOS does not pass such files on the command line. It sends the running app (or the one it
//! has just started) an "open documents" Apple event, and the window toolkit does not listen for
//! it. [`on_files_opened`] does.

use std::path::PathBuf;
use std::ptr::NonNull;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{define_class, msg_send, sel, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSApplicationDidFinishLaunchingNotification, NSApplicationWillFinishLaunchingNotification,
};
use objc2_foundation::{
    NSAppleEventDescriptor, NSAppleEventManager, NSNotification, NSNotificationCenter, NSObject,
    NSObjectProtocol,
};

/// Four-character codes of the Apple event: class `aevt`, id `odoc`, its list of files `----`,
/// and the type "file URL" `furl`.
const CORE_EVENT_CLASS: u32 = u32::from_be_bytes(*b"aevt");
const OPEN_DOCUMENTS: u32 = u32::from_be_bytes(*b"odoc");
const DIRECT_OBJECT: u32 = u32::from_be_bytes(*b"----");
const FILE_URL: u32 = u32::from_be_bytes(*b"furl");

type Handler = Box<dyn Fn(Vec<PathBuf>)>;

struct Ivars {
    handler: Handler,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and the class does not implement `Drop`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "LJOpenFilesTarget"]
    #[ivars = Ivars]
    struct OpenTarget;

    impl OpenTarget {
        // SAFETY: the signature Apple documents for an Apple event handler: the event and the
        // reply, both descriptors, no return value.
        #[unsafe(method(openDocuments:withReply:))]
        fn open_documents(&self, event: &NSAppleEventDescriptor, _reply: &NSAppleEventDescriptor) {
            let files = files_of(event);
            if !files.is_empty() {
                (self.ivars().handler)(files);
            }
        }
    }

    // SAFETY: the protocol has no required methods.
    unsafe impl NSObjectProtocol for OpenTarget {}
);

/// Calls `handler` with the files each time the user opens some with the app from outside it,
/// including the files the app was started for.
///
/// Call it once, first thing in `main`, on the main thread: the files the app was started for
/// arrive while it is still launching. `handler` runs on the main thread. Off the main thread the
/// call does nothing.
pub fn on_files_opened(handler: impl Fn(Vec<PathBuf>) + 'static) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let target = mtm.alloc::<OpenTarget>().set_ivars(Ivars {
        handler: Box::new(handler),
    });
    // SAFETY: `init` is NSObject's initializer, and the ivars are set.
    let target: Retained<OpenTarget> = unsafe { msg_send![super(target), init] };
    // The event manager does not keep its handler alive, and the handler is needed for as long
    // as the program runs.
    let target: &'static OpenTarget = Box::leak(Box::new(target));

    listen(target);
    // The application object installs its own handler for the same event while it launches. Ours
    // goes in again at both ends of the launch, so it is the one in place whichever comes later.
    let again = RcBlock::new(move |_: NonNull<NSNotification>| listen(target));
    let center = NSNotificationCenter::defaultCenter();
    // SAFETY: the names are AppKit's constants; the block is called on the thread that posts the
    // notification, which for these two is the main thread, where `target` lives.
    unsafe {
        for name in [
            NSApplicationWillFinishLaunchingNotification,
            NSApplicationDidFinishLaunchingNotification,
        ] {
            let observer =
                center.addObserverForName_object_queue_usingBlock(Some(name), None, None, &again);
            // Kept for the life of the program, like the target.
            std::mem::forget(observer);
        }
    }
}

fn listen(target: &OpenTarget) {
    let manager = NSAppleEventManager::sharedAppleEventManager();
    let target: &AnyObject = target;
    // SAFETY: `target` answers the selector with the signature the manager calls it with, and it
    // is never freed.
    let _: () = unsafe {
        msg_send![
            &manager,
            setEventHandler: target,
            andSelector: sel!(openDocuments:withReply:),
            forEventClass: CORE_EVENT_CLASS,
            andEventID: OPEN_DOCUMENTS,
        ]
    };
}

/// The files an "open documents" event names, in its order.
fn files_of(event: &NSAppleEventDescriptor) -> Vec<PathBuf> {
    // SAFETY: plain getters of NSAppleEventDescriptor with the argument types Apple documents.
    let list: Option<Retained<NSAppleEventDescriptor>> =
        unsafe { msg_send![event, paramDescriptorForKeyword: DIRECT_OBJECT] };
    let Some(list) = list else {
        return Vec::new();
    };
    let count = list.numberOfItems();
    if count <= 0 {
        // One file may come bare, not as a list of one.
        return path_of(&list).into_iter().collect();
    }
    // Items are numbered from 1.
    (1..=count)
        .filter_map(|i| list.descriptorAtIndex(i))
        .filter_map(|item| path_of(&item))
        .collect()
}

fn path_of(item: &NSAppleEventDescriptor) -> Option<PathBuf> {
    // Finder sends bookmarks; the system turns one into a file URL on request.
    // SAFETY: as in `files_of`.
    let as_url: Option<Retained<NSAppleEventDescriptor>> =
        unsafe { msg_send![item, coerceToDescriptorType: FILE_URL] };
    let url = as_url.as_deref().unwrap_or(item).fileURLValue()?;
    Some(PathBuf::from(url.path()?.to_string()))
}
