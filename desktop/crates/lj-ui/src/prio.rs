// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Lowers the calling thread's priority: background work (covers) yields to the sound and the
//! window. Best effort: a refusal leaves the thread as it was.

#[cfg(target_os = "linux")]
pub fn lower_this_thread() {
    // setpriority(PRIO_PROCESS, 0, nice) acts on the calling thread on Linux (each thread has
    // its own nice value).
    unsafe extern "C" {
        fn setpriority(which: i32, who: u32, prio: i32) -> i32;
    }
    // SAFETY: plain libc call with constant arguments.
    unsafe {
        setpriority(0, 0, 10);
    }
}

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

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub fn lower_this_thread() {}
