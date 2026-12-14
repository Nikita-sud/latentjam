// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Background work yields to the sound and the window: lowers the priority of the calling thread
//! (cover decoding) or of the whole process (the analysis runs in a process of its own). Best
//! effort: a refusal leaves things as they were. And hands freed heap memory back to the system
//! after such work.

/// Lowers the calling thread's priority.
#[cfg(target_os = "linux")]
pub fn lower_this_thread() {
    // setpriority(PRIO_PROCESS, 0, nice) acts on the calling thread on Linux (each thread has
    // its own nice value; threads it starts later inherit it).
    unsafe extern "C" {
        fn setpriority(which: i32, who: u32, prio: i32) -> i32;
    }
    // SAFETY: plain libc call with constant arguments.
    unsafe {
        setpriority(0, 0, 10);
    }
}

/// Lowers the calling thread's priority.
#[cfg(target_os = "macos")]
pub fn lower_this_thread() {
    // QOS_CLASS_UTILITY: long-running work the user is not waiting on.
    const QOS_CLASS_UTILITY: u32 = 0x11;
    unsafe extern "C" {
        fn pthread_set_qos_class_self_np(class: u32, relative: i32) -> i32;
    }
    // SAFETY: documented libSystem call on the current thread.
    unsafe {
        pthread_set_qos_class_self_np(QOS_CLASS_UTILITY, 0);
    }
}

/// Lowers the calling thread's priority.
#[cfg(windows)]
pub fn lower_this_thread() {
    use windows_sys::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
    };
    // SAFETY: the pseudo-handle of the current thread is always valid.
    unsafe {
        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }
}

/// Lowers the calling thread's priority (nothing on this OS).
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub fn lower_this_thread() {}

/// Lowers the priority of the whole process, for a process that does only background work. Call
/// it first thing on the main thread, before other threads start: on Linux and macOS the threads
/// it starts afterwards inherit the main thread's nice value and QoS class; on Windows the
/// process's priority class covers every thread.
#[cfg(unix)]
pub fn lower_this_process() {
    // PRIO_PROCESS, this process: on macOS the whole process, on Linux the calling thread and
    // those it starts from now on.
    unsafe extern "C" {
        fn setpriority(which: i32, who: u32, prio: i32) -> i32;
    }
    // SAFETY: plain libc call with constant arguments.
    unsafe {
        setpriority(0, 0, 10);
    }
    #[cfg(target_os = "macos")]
    lower_this_thread();
}

/// Lowers the priority of the whole process (see the Unix variant).
#[cfg(windows)]
pub fn lower_this_process() {
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, SetPriorityClass, BELOW_NORMAL_PRIORITY_CLASS,
    };
    // SAFETY: the pseudo-handle of the current process is always valid.
    unsafe {
        SetPriorityClass(GetCurrentProcess(), BELOW_NORMAL_PRIORITY_CLASS);
    }
}

/// Lowers the priority of the whole process (nothing on this OS).
#[cfg(not(any(unix, windows)))]
pub fn lower_this_process() {}

/// Returns the heap's free pages to the system. Decoding a cover takes a few megabytes for a
/// moment on each worker thread; the allocator keeps those pages for the thread (macOS keeps them
/// counted in the app's footprint) long after a burst of covers is done. Called when the cover
/// queue runs dry, not per image.
#[cfg(target_os = "macos")]
pub fn give_back_freed_memory() {
    unsafe extern "C" {
        fn malloc_zone_pressure_relief(zone: *mut std::ffi::c_void, goal: usize) -> usize;
    }
    // SAFETY: a null zone means all zones, a goal of 0 means as much as possible (libSystem).
    unsafe {
        malloc_zone_pressure_relief(std::ptr::null_mut(), 0);
    }
}

/// Returns the heap's free pages to the system (glibc).
#[cfg(all(target_os = "linux", target_env = "gnu"))]
pub fn give_back_freed_memory() {
    unsafe extern "C" {
        fn malloc_trim(pad: usize) -> i32;
    }
    // SAFETY: glibc call without pointers.
    unsafe {
        malloc_trim(0);
    }
}

/// Returns the heap's free pages to the system: the program's heap is the process heap
/// (Rust's allocator on Windows), whose large free blocks `HeapCompact` decommits.
#[cfg(windows)]
pub fn give_back_freed_memory() {
    use windows_sys::Win32::System::Memory::{GetProcessHeap, HeapCompact};
    // SAFETY: the process heap's handle is valid for the process's life; flags 0.
    unsafe {
        HeapCompact(GetProcessHeap(), 0);
    }
}

/// Returns the heap's free pages to the system (nothing on this OS).
#[cfg(not(any(
    target_os = "macos",
    all(target_os = "linux", target_env = "gnu"),
    windows
)))]
pub fn give_back_freed_memory() {}

#[cfg(test)]
mod tests {
    #[test]
    fn lowering_a_thread_is_harmless() {
        std::thread::spawn(|| {
            super::lower_this_thread();
            super::give_back_freed_memory();
        })
        .join()
        .unwrap();
    }
}
