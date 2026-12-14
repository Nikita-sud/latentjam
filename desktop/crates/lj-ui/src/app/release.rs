// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! A library generation replaced by a newer one is dropped on a thread of its own: at 100,000
//! tracks that is hundreds of thousands of small frees, tens of milliseconds the window would
//! otherwise stand still for. The thread then hands the freed pages back to the system, which
//! the allocator would keep for the process otherwise (`give_back_freed_memory`).

/// Drops `old` off the window's thread, then gives the freed memory back.
pub fn later<T: Send + 'static>(old: T) {
    // A thread that cannot start drops `old` here, as an ordinary drop would.
    let _ = std::thread::Builder::new()
        .name("lj-release".into())
        .spawn(move || {
            drop(old);
            crate::prio::give_back_freed_memory();
            if crate::frames::on() {
                let mib = |b: Option<u64>| b.map_or("?".into(), |b| format!("{}", b >> 20));
                eprintln!(
                    "[memory] after a release: heap in use {} MiB, resident {} MiB",
                    mib(lj_platform::memory::heap_in_use()),
                    mib(lj_platform::memory::resident())
                );
            }
        });
}
