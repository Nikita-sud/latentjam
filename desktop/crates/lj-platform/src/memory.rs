// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! How much memory the program may use: the machine's physical memory, or less where the system
//! holds the program to a limit (on Linux a cgroup's `memory.max`: containers, systemd slices).
//! Read once when deciding how much background work to run side by side; best effort, `None`
//! when nothing could be read.

/// The memory this process may use, in bytes: the smaller of the physical memory and any limit
/// the system puts on the process.
pub fn usable_memory() -> Option<u64> {
    let physical = physical_memory();
    match (physical, limit()) {
        (Some(p), Some(l)) => Some(p.min(l)),
        (p, l) => p.or(l),
    }
}

/// The machine's physical memory, in bytes.
#[cfg(target_os = "linux")]
pub fn physical_memory() -> Option<u64> {
    parse_meminfo_total(&std::fs::read_to_string("/proc/meminfo").ok()?)
}

/// The machine's physical memory, in bytes.
#[cfg(target_os = "macos")]
pub fn physical_memory() -> Option<u64> {
    unsafe extern "C" {
        fn sysctlbyname(
            name: *const std::ffi::c_char,
            oldp: *mut std::ffi::c_void,
            oldlenp: *mut usize,
            newp: *mut std::ffi::c_void,
            newlen: usize,
        ) -> i32;
    }
    let mut bytes: u64 = 0;
    let mut len = std::mem::size_of::<u64>();
    // SAFETY: a NUL-terminated name, an out-buffer of `len` bytes, nothing written to the system.
    let ok = unsafe {
        sysctlbyname(
            c"hw.memsize".as_ptr(),
            (&mut bytes as *mut u64).cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    } == 0;
    (ok && len == std::mem::size_of::<u64>() && bytes > 0).then_some(bytes)
}

/// The machine's physical memory, in bytes.
#[cfg(windows)]
pub fn physical_memory() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    // SAFETY: an all-zero MEMORYSTATUSEX is valid; the call needs only its length set.
    let mut status: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    status.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
    // SAFETY: a valid, sized out-structure.
    let ok = unsafe { GlobalMemoryStatusEx(&mut status) } != 0;
    (ok && status.ullTotalPhys > 0).then_some(status.ullTotalPhys)
}

/// The machine's physical memory (unknown on this OS).
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub fn physical_memory() -> Option<u64> {
    None
}

/// The limit the system holds this process to, in bytes, if any: on Linux the smallest
/// `memory.max` of the process's cgroup and the groups above it (cgroup v2), or the v1
/// `memory.limit_in_bytes`.
#[cfg(target_os = "linux")]
fn limit() -> Option<u64> {
    let groups = std::fs::read_to_string("/proc/self/cgroup").ok()?;
    if let Some(path) = parse_cgroup_v2_path(&groups) {
        // The group's own folder and each one above it: a limit anywhere up the tree applies.
        let mut smallest: Option<u64> = None;
        let mut dir = std::path::PathBuf::from("/sys/fs/cgroup");
        dir.push(path.trim_start_matches('/'));
        loop {
            if let Ok(text) = std::fs::read_to_string(dir.join("memory.max")) {
                if let Some(l) = parse_memory_max(&text) {
                    smallest = Some(smallest.map_or(l, |s| s.min(l)));
                }
            }
            if dir == std::path::Path::new("/sys/fs/cgroup") || !dir.pop() {
                break;
            }
        }
        return smallest;
    }
    let text = std::fs::read_to_string("/sys/fs/cgroup/memory/memory.limit_in_bytes").ok()?;
    parse_memory_max(&text)
}

#[cfg(not(target_os = "linux"))]
fn limit() -> Option<u64> {
    None
}

/// Makes every heap block of 256 KiB or more a mapping of its own, given back to the system as
/// soon as it is freed. Call first thing in `main`, before other threads start.
///
/// glibc starts at 128 KiB but raises its threshold to the size of each such block freed (up to
/// 32 MiB): after the first library generation is dropped, the next one's large tables (the
/// tracks, the cache file, the lists of 100,000 entries) come from the heap, where they leave
/// holes the system does not get back. 256 KiB: twice glibc's own start; measured at 100,000
/// tracks in the Linux check, 4 rescans left the app at 314 MiB instead of 364 MiB.
pub fn keep_large_blocks_apart() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        const M_MMAP_THRESHOLD: i32 = -3;
        unsafe extern "C" {
            fn mallopt(param: i32, value: i32) -> i32;
        }
        // SAFETY: glibc call without pointers.
        unsafe {
            mallopt(M_MMAP_THRESHOLD, 256 * 1024);
        }
    }
}

/// Bytes the heap has handed out and not got back (glibc's `mallinfo2`: small blocks in use plus
/// blocks of their own mapping), for reports. `None` where it cannot be read.
pub fn heap_in_use() -> Option<u64> {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        #[repr(C)]
        struct Mallinfo2 {
            arena: usize,
            ordblks: usize,
            smblks: usize,
            hblks: usize,
            hblkhd: usize,
            usmblks: usize,
            fsmblks: usize,
            uordblks: usize,
            fordblks: usize,
            keepcost: usize,
        }
        unsafe extern "C" {
            fn mallinfo2() -> Mallinfo2;
        }
        // SAFETY: glibc call (2.33+) returning a plain struct.
        let m = unsafe { mallinfo2() };
        Some((m.uordblks + m.hblkhd) as u64)
    }
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    {
        None
    }
}

/// This process's resident memory in bytes (Linux), for reports.
pub fn resident() -> Option<u64> {
    #[cfg(target_os = "linux")]
    {
        let status = std::fs::read_to_string("/proc/self/status").ok()?;
        let line = status.lines().find(|l| l.starts_with("VmRSS:"))?;
        let kib: u64 = line["VmRSS:".len()..]
            .split_whitespace()
            .next()?
            .parse()
            .ok()?;
        Some(kib * 1024)
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

/// `MemTotal` of `/proc/meminfo`, in bytes.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn parse_meminfo_total(text: &str) -> Option<u64> {
    let line = text.lines().find(|l| l.starts_with("MemTotal:"))?;
    let mut words = line["MemTotal:".len()..].split_whitespace();
    let n: u64 = words.next()?.parse().ok()?;
    match words.next() {
        Some("kB") | None => n.checked_mul(1024),
        Some(_) => None,
    }
}

/// The cgroup v2 path of the process from `/proc/self/cgroup` (its `0::<path>` line).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn parse_cgroup_v2_path(text: &str) -> Option<&str> {
    text.lines()
        .find_map(|l| l.strip_prefix("0::"))
        .map(str::trim)
}

/// A `memory.max` (v2) or `memory.limit_in_bytes` (v1): bytes, or no limit (`max`, or v1's
/// near-2⁶³ "unlimited" value).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn parse_memory_max(text: &str) -> Option<u64> {
    let t = text.trim();
    if t == "max" {
        return None;
    }
    let n: u64 = t.parse().ok()?;
    // cgroup v1 writes PAGE_COUNTER_MAX pages (about 2⁶³ bytes) for "no limit".
    (n > 0 && n < 1 << 62).then_some(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meminfo_total_is_read_in_bytes() {
        let text = "MemTotal:       16314344 kB\nMemFree:         1053520 kB\n";
        assert_eq!(parse_meminfo_total(text), Some(16_314_344 * 1024));
        assert_eq!(parse_meminfo_total("MemFree: 1 kB\n"), None);
        assert_eq!(parse_meminfo_total("MemTotal: x kB\n"), None);
    }

    #[test]
    fn cgroup_limits_are_read_and_no_limit_is_none() {
        assert_eq!(parse_memory_max("1073741824\n"), Some(1 << 30));
        assert_eq!(parse_memory_max("max\n"), None);
        assert_eq!(parse_memory_max("9223372036854771712\n"), None);
        assert_eq!(parse_memory_max(""), None);
        assert_eq!(
            parse_cgroup_v2_path("12:cpu:/x\n0::/user.slice/app.scope\n"),
            Some("/user.slice/app.scope")
        );
        assert_eq!(parse_cgroup_v2_path("0::/\n"), Some("/"));
        assert_eq!(parse_cgroup_v2_path("4:memory:/docker/abc\n"), None);
    }

    #[test]
    fn this_machine_has_memory() {
        // Every OS the program is built for reads its physical memory.
        #[cfg(any(target_os = "linux", target_os = "macos", windows))]
        {
            let p = physical_memory().expect("physical memory");
            assert!(p >= 256 << 20, "{p}");
            let u = usable_memory().expect("usable memory");
            assert!(u <= p && u > 0, "{u} of {p}");
        }
    }
}
