// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: FaultFiles.kt (PowerLoss)
//
// Kotlin's `PowerLoss` is an `Error`, which production code never catches. Here it is a panic
// whose payload is `PowerLoss`: the writer's `io::Result` handling lets it through the same way.

use std::panic::{self, AssertUnwindSafe};
use std::sync::Once;

/// A simulated power loss.
#[derive(Debug)]
pub struct PowerLoss;

/// Loses power: unwinds to the nearest [`catch_power_loss`].
pub fn lose_power() -> ! {
    install_hook();
    panic::panic_any(PowerLoss)
}

/// A panic hook that keeps quiet about `PowerLoss` and hands every other panic to the default hook.
pub fn install_hook() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let default = panic::take_hook();
        panic::set_hook(Box::new(move |info| {
            if info.payload().downcast_ref::<PowerLoss>().is_some() {
                return;
            }
            default(info);
        }));
    });
}

/// Runs `f`; `None` when it lost power. Any other panic goes on unwinding.
pub fn catch_power_loss<T>(f: impl FnOnce() -> T) -> Option<T> {
    install_hook();
    match panic::catch_unwind(AssertUnwindSafe(f)) {
        Ok(value) => Some(value),
        Err(payload) => {
            if payload.is::<PowerLoss>() {
                None
            } else {
                panic::resume_unwind(payload)
            }
        }
    }
}
