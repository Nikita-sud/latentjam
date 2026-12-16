// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! A read-only file's bytes without a copy of them in the program's memory, where the system
//! allows it. On macOS and Linux the file is mapped: its pages are the system's file cache,
//! read when first touched and dropped under memory pressure, and they do not count in the
//! program's footprint (the knowledge pack and the entity index are 12 MB the heap held
//! otherwise). On Windows a mapped file cannot be replaced or deleted while it is mapped, so an
//! update installing new assets beside a running program would fail: there the file is read
//! into memory, as before.
//!
//! Only for files nobody writes in place while the program runs (the installed assets: an
//! update replaces a file with a new one, and a mapping keeps the old one's pages). A file
//! changed in place under a mapping may read as anything, or end the program (SIGBUS) where it
//! was cut short.

use std::path::Path;

/// The bytes of a file, mapped or read.
pub struct FileBytes {
    inner: Inner,
}

enum Inner {
    Read(Vec<u8>),
    #[cfg(unix)]
    Mapped {
        ptr: *const u8,
        len: usize,
    },
}

// SAFETY: the mapping is read-only and private, never written through, and unmapped only on drop.
unsafe impl Send for FileBytes {}
// SAFETY: as above: shared reads of immutable memory.
unsafe impl Sync for FileBytes {}

impl FileBytes {
    /// Maps `path` where that is done (see the module), else reads it.
    pub fn open(path: &Path) -> std::io::Result<FileBytes> {
        #[cfg(unix)]
        {
            let file = std::fs::File::open(path)?;
            let len = usize::try_from(file.metadata()?.len())
                .map_err(|_| std::io::Error::other("file too large to map"))?;
            if len == 0 {
                return Ok(FileBytes {
                    inner: Inner::Read(Vec::new()),
                });
            }
            match map(&file, len) {
                Some(ptr) => Ok(FileBytes {
                    inner: Inner::Mapped { ptr, len },
                }),
                // A system that refuses the mapping: the bytes are read instead.
                None => std::fs::read(path).map(|v| FileBytes {
                    inner: Inner::Read(v),
                }),
            }
        }
        #[cfg(not(unix))]
        {
            std::fs::read(path).map(|v| FileBytes {
                inner: Inner::Read(v),
            })
        }
    }

    /// The bytes.
    pub fn bytes(&self) -> &[u8] {
        self.as_ref()
    }

    /// Whether the bytes are a mapping of the file (not a copy in memory).
    pub fn is_mapped(&self) -> bool {
        !matches!(self.inner, Inner::Read(_))
    }
}

impl AsRef<[u8]> for FileBytes {
    fn as_ref(&self) -> &[u8] {
        match &self.inner {
            Inner::Read(v) => v,
            // SAFETY: `ptr` maps `len` readable bytes until `drop`.
            #[cfg(unix)]
            Inner::Mapped { ptr, len } => unsafe { std::slice::from_raw_parts(*ptr, *len) },
        }
    }
}

impl std::fmt::Debug for FileBytes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "FileBytes({} bytes, mapped: {})",
            self.bytes().len(),
            self.is_mapped()
        )
    }
}

impl Drop for FileBytes {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Inner::Mapped { ptr, len } = self.inner {
            // SAFETY: the mapping made in `open`, unmapped once.
            unsafe {
                munmap(ptr as *mut std::ffi::c_void, len);
            }
        }
    }
}

#[cfg(unix)]
unsafe extern "C" {
    fn mmap(
        addr: *mut std::ffi::c_void,
        len: usize,
        prot: i32,
        flags: i32,
        fd: i32,
        offset: i64,
    ) -> *mut std::ffi::c_void;
    fn munmap(addr: *mut std::ffi::c_void, len: usize) -> i32;
}

/// A private read-only mapping of the whole file; `None` when the system refuses it.
#[cfg(unix)]
fn map(file: &std::fs::File, len: usize) -> Option<*const u8> {
    use std::os::fd::AsRawFd;
    // The same values on macOS, Linux and the BSDs.
    const PROT_READ: i32 = 1;
    const MAP_PRIVATE: i32 = 2;
    // SAFETY: a new mapping of an open file (the mapping outlives the descriptor, as POSIX
    // allows); nothing else is touched.
    let p = unsafe {
        mmap(
            std::ptr::null_mut(),
            len,
            PROT_READ,
            MAP_PRIVATE,
            file.as_raw_fd(),
            0,
        )
    };
    // MAP_FAILED is all bits set.
    (p as isize != -1 && !p.is_null()).then_some(p as *const u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_reads_back_whole_mapped_or_not() {
        let dir = std::env::temp_dir().join(format!("lj-mapped-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.bin");
        let data: Vec<u8> = (0..100_000u32).map(|i| (i * 7) as u8).collect();
        std::fs::write(&path, &data).unwrap();
        let b = FileBytes::open(&path).unwrap();
        assert_eq!(b.bytes(), &data[..]);
        assert_eq!(b.is_mapped(), cfg!(unix));
        // Another thread reads the same bytes.
        let b = std::sync::Arc::new(b);
        let c = b.clone();
        let sum = std::thread::spawn(move || c.bytes().iter().map(|&x| x as u64).sum::<u64>())
            .join()
            .unwrap();
        assert_eq!(sum, data.iter().map(|&x| x as u64).sum::<u64>());
        // On Unix the file can be replaced while it is mapped; the mapping keeps the old bytes.
        #[cfg(unix)]
        {
            let fresh = dir.join("b.bin");
            std::fs::write(&fresh, b"new").unwrap();
            std::fs::rename(&fresh, &path).unwrap();
            assert_eq!(b.bytes(), &data[..]);
        }
        drop(b);
        let empty = dir.join("empty.bin");
        std::fs::write(&empty, b"").unwrap();
        assert!(FileBytes::open(&empty).unwrap().bytes().is_empty());
        assert!(FileBytes::open(&dir.join("missing")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
