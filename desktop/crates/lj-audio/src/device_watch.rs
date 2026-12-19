// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! A count of changes to the list of sound devices, moved on by the system's own notice where it
//! gives one (macOS: Core Audio's property listener on the device list and the default output;
//! Windows: an `IMMNotificationClient` registered with the endpoint enumerator) and by
//! [`refresh_output_devices`](crate::refresh_output_devices) everywhere. Nothing here runs on a
//! timer: at rest the count is a number in memory and the system calls in only when a device
//! comes, goes or becomes the default. Linux (ALSA through cpal) has no such notice in what the
//! program links, so there the count moves only when the settings ask for a refresh.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock, Weak};

static GENERATION: AtomicU64 = AtomicU64::new(0);

type Hook = Box<dyn Fn() + Send + Sync>;

static HOOK: Mutex<Option<Hook>> = Mutex::new(None);

/// The outputs' wakes ([`lj_core::AudioOutput::set_wake`]), called after every change as the hook
/// is; one that has gone (its player ended) is dropped at the next change.
static WAKES: Mutex<Vec<Weak<dyn Fn() + Send + Sync>>> = Mutex::new(Vec::new());

/// Whether the system's notice is registered: started once, on first use.
static WATCHED: OnceLock<bool> = OnceLock::new();

/// The current count. Starts the system watch the first time.
pub(crate) fn generation() -> u64 {
    ensure_watch();
    GENERATION.load(Ordering::Acquire)
}

/// One more change. Called by the system's notice (on a thread of the system's) and by a refresh.
pub(crate) fn bump() {
    GENERATION.fetch_add(1, Ordering::AcqRel);
    if let Ok(hook) = HOOK.lock() {
        if let Some(hook) = hook.as_ref() {
            hook();
        }
    }
    if let Ok(mut wakes) = WAKES.lock() {
        wakes.retain(|w| match w.upgrade() {
            Some(wake) => {
                wake();
                true
            }
            None => false,
        });
    }
}

/// Wakes `wake`'s player after every change to the device list, beside the window's hook. Kept
/// weakly: it goes when its owner drops it.
pub(crate) fn wake_on_change(wake: &lj_core::Wake) {
    if let Ok(mut wakes) = WAKES.lock() {
        wakes.retain(|w| w.strong_count() > 0);
        wakes.push(std::sync::Arc::downgrade(wake));
    }
}

/// Registers the system's notice once. True when the system tells about device changes.
pub(crate) fn ensure_watch() -> bool {
    *WATCHED.get_or_init(platform::start)
}

/// Calls `hook` after every change to the device list, on whatever thread learned of it (a thread
/// of the system's, or the one that asked for a refresh). It must be quick and must not call back
/// into the output: send a message to the window and return. Replaces an earlier hook.
pub fn on_output_devices_changed(hook: impl Fn() + Send + Sync + 'static) {
    if let Ok(mut slot) = HOOK.lock() {
        *slot = Some(Box::new(hook));
    }
    ensure_watch();
}

/// Whether this system tells the program when a device comes or goes. False on Linux: the
/// settings then offer a refresh, and a chosen device that came back is taken again at the next
/// refresh or the next start of playback.
pub fn output_devices_watched() -> bool {
    ensure_watch()
}

#[cfg(target_os = "macos")]
mod platform {
    pub(super) fn start() -> bool {
        crate::coreaudio_ffi::watch_devices(super::bump)
    }
}

#[cfg(windows)]
mod platform {
    pub(super) fn start() -> bool {
        crate::wasapi_watch::watch_devices()
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
mod platform {
    pub(super) fn start() -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refresh_moves_the_count_on() {
        let before = generation();
        bump();
        assert!(generation() > before);
    }

    #[test]
    fn a_change_wakes_every_output_that_asked_until_it_goes() {
        use std::sync::atomic::AtomicUsize;
        use std::sync::Arc;
        let calls = Arc::new(AtomicUsize::new(0));
        let counted = calls.clone();
        let wake: lj_core::Wake = Arc::new(move || {
            counted.fetch_add(1, Ordering::SeqCst);
        });
        wake_on_change(&wake);
        bump();
        // Other tests may bump at the same time: at least this one.
        assert!(calls.load(Ordering::SeqCst) >= 1);
        drop(wake);
        let before = calls.load(Ordering::SeqCst);
        bump();
        assert_eq!(calls.load(Ordering::SeqCst), before);
    }

    #[test]
    fn the_watch_is_there_where_the_system_offers_one() {
        let expected = cfg!(any(target_os = "macos", windows));
        assert_eq!(output_devices_watched(), expected);
    }
}
