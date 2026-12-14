// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `SmartPressesTest.kt`. The simulated `OutOfMemoryError` of a failing read is an
//! `io::Error`.

use std::io;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::Arc;

use lj_history::files::{LinesStore, MemoryLinesStore};
use lj_history::smart_presses::SmartPresses;

fn memory(lines: &[&str]) -> MemoryLinesStore {
    MemoryLinesStore::new(lines.iter().map(|s| s.to_string()).collect())
}

/// Reads nothing and refuses every write.
struct FailingWrites;

impl LinesStore for FailingWrites {
    fn read(&mut self) -> io::Result<Vec<String>> {
        Ok(Vec::new())
    }

    fn write(&mut self, _lines: &[String]) -> io::Result<()> {
        Err(io::Error::other("disk full"))
    }
}

#[test]
fn presses_count_per_seed_and_survive_a_restart() {
    let store = MemoryLinesStore::default();
    let presses = SmartPresses::new(store.clone());
    let key = "v1|external_primary|Music/a|b.mp3|10|200";
    assert_eq!(
        vec![0i64, 1, 2],
        (0..3).map(|_| presses.next(key)).collect::<Vec<_>>()
    );
    assert_eq!(0, presses.next("v1||other|0|0"));
    assert_eq!(3, SmartPresses::new(store).next(key));
}

#[test]
fn an_old_or_damaged_file_starts_at_zero_and_a_failing_disk_does_not_stop_smart() {
    assert_eq!(
        0,
        SmartPresses::new(memory(&["garbage", "p1|zz|3", "p1|61|-2", "v9|61|4"])).next("a")
    );
    let flaky = SmartPresses::new(FailingWrites);
    assert_eq!(0, flaky.next("a"));
    assert_eq!(1, flaky.next("a"));
}

/// Fails reads while `fail_reads` is set; otherwise reads [lines]. Writes land in [lines].
struct SwitchableReads {
    fail_reads: Arc<AtomicBool>,
    lines: MemoryLinesStore,
}

impl LinesStore for SwitchableReads {
    fn read(&mut self) -> io::Result<Vec<String>> {
        if self.fail_reads.load(Ordering::SeqCst) {
            Err(io::Error::other("io"))
        } else {
            self.lines.read()
        }
    }

    fn write(&mut self, lines: &[String]) -> io::Result<()> {
        self.lines.write(lines)
    }
}

#[test]
fn a_failed_read_neither_wipes_the_file_nor_is_remembered() {
    let fail_reads = Arc::new(AtomicBool::new(true));
    let lines = memory(&["p1|61|5"]);
    let presses = SmartPresses::new(SwitchableReads {
        fail_reads: fail_reads.clone(),
        lines: lines.clone(),
    });
    assert_eq!(0, presses.next("b"));
    assert_eq!(vec!["p1|61|5".to_owned()], lines.snapshot());
    fail_reads.store(false, Ordering::SeqCst);
    assert_eq!(5, presses.next("a"));
}

/// Fails the first `fail_reads` reads, then reads [good]; writes land in [good].
struct FailingReads {
    fail_reads: Arc<AtomicI32>,
    good: MemoryLinesStore,
}

impl LinesStore for FailingReads {
    fn read(&mut self) -> io::Result<Vec<String>> {
        if self.fail_reads.fetch_sub(1, Ordering::SeqCst) > 0 {
            Err(io::Error::other("simulated"))
        } else {
            self.good.read()
        }
    }

    fn write(&mut self, lines: &[String]) -> io::Result<()> {
        self.good.write(lines)
    }
}

#[test]
fn a_read_that_throws_never_writes_over_the_stored_counts() {
    let good = MemoryLinesStore::default();
    {
        let presses = SmartPresses::new(good.clone());
        presses.next("a");
        presses.next("a");
        presses.next("a");
    }
    let stored = good.snapshot();
    let presses = SmartPresses::new(FailingReads {
        fail_reads: Arc::new(AtomicI32::new(1)),
        good: good.clone(),
    });
    assert_eq!(0, presses.next("a"));
    assert_eq!(stored, good.snapshot());
    // The next use reads the file again and carries on from it.
    assert_eq!(3, presses.next("a"));
}
