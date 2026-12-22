// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Waiting in a test for what another thread does: on the thing itself, never on a timer.
//!
//! A test that sleeps a fixed time and then looks passes on a fast machine and fails on a slow
//! or busy one (a CI runner, two test runs at once). These wait until the condition holds, with a
//! deadline far beyond any wait seen here, so a slow machine only makes the test slower.

use std::time::{Duration, Instant};

/// How long a test waits for another thread before it fails: the time after which cargo's test
/// runner itself reports a test as running too long. The waits seen on this machine are under a
/// second; a slow runner may take many times that and still pass.
pub const SLOW_MACHINE: Duration = Duration::from_secs(60);

/// How often the condition is looked at again.
const LOOK_EVERY: Duration = Duration::from_millis(5);

/// Returns once `done` holds; fails the test, naming `what`, when it still does not after
/// `deadline`.
pub fn wait_until(what: &str, deadline: Duration, mut done: impl FnMut() -> bool) {
    let until = Instant::now() + deadline;
    while !done() {
        assert!(
            Instant::now() < until,
            "{what}: not after {} s",
            deadline.as_secs()
        );
        std::thread::sleep(LOOK_EVERY);
    }
}

/// Removes `dir` when this test's thread ends, passed or failed: what the test made on the disk
/// goes with it. Programs of the test are dropped before that, so on Windows too no file of it is
/// open any more; what cannot be removed stays.
pub fn gone_after_test(dir: &std::path::Path) {
    struct Dirs(std::cell::RefCell<Vec<std::path::PathBuf>>);
    impl Drop for Dirs {
        fn drop(&mut self) {
            for dir in self.0.borrow().iter() {
                let _ = std::fs::remove_dir_all(dir);
            }
        }
    }
    thread_local! {
        static DIRS: Dirs = const { Dirs(std::cell::RefCell::new(Vec::new())) };
    }
    DIRS.with(|d| d.0.borrow_mut().push(dir.to_path_buf()));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    #[test]
    fn it_returns_once_another_thread_makes_the_condition_true() {
        let flag = Arc::new(AtomicBool::new(false));
        let setter = {
            let flag = Arc::clone(&flag);
            std::thread::spawn(move || flag.store(true, Ordering::SeqCst))
        };
        wait_until("the flag", SLOW_MACHINE, || flag.load(Ordering::SeqCst));
        setter.join().unwrap();
    }

    #[test]
    #[should_panic(expected = "never: not after 0 s")]
    fn it_fails_naming_what_did_not_come() {
        wait_until("never", Duration::from_millis(20), || false);
    }
}
