// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The playing track's cover as a file, for media controls that take a picture by its address
//! (MPRIS's `mpris:artUrl`) rather than its bytes. Covers come from inside the audio files, so
//! each one is written out to the cache, named by a hash of its bytes: a track whose cover was
//! written before reuses its file, and an album's tracks share one. They arrive as JPEG or PNG
//! only: a cover in another format was already made a PNG (`pictures::media_artwork`).
//!
//! The folder is kept small: the newest [`MAX_FILES`] files and at most [`MAX_BYTES`] in all,
//! the oldest removed first. The file just handed out is never removed. A file is written beside
//! its final name and renamed into place, so a client never reads half a picture.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use lj_core::Artwork;

/// Clients read the picture when the track changes and may read it again later (when a panel is
/// opened); the files of the last few tracks stay for clients that are slow to read.
pub const MAX_FILES: usize = 8;

/// Two covers of the largest size the tag readers take (16 MiB each), so even the largest stays
/// beside the one before it.
pub const MAX_BYTES: u64 = 32 << 20;

/// The covers' folder.
pub struct CoverFiles {
    dir: PathBuf,
}

impl CoverFiles {
    pub fn new(dir: PathBuf) -> CoverFiles {
        CoverFiles { dir }
    }

    /// The file holding `art`, written now if it is not there yet. Then the folder is trimmed.
    pub fn export(&self, art: &Artwork) -> io::Result<PathBuf> {
        let ext = match art.mime.as_str() {
            "image/jpeg" => "jpg",
            "image/png" => "png",
            _ => return Err(io::ErrorKind::InvalidInput.into()),
        };
        if art.bytes.is_empty() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let name = format!("{:016x}.{ext}", fnv1a(&art.bytes));
        let path = self.dir.join(&name);
        if same_bytes(&path, &art.bytes) {
            // Newest again, so trimming keeps it.
            let _ = fs::File::options()
                .append(true)
                .open(&path)
                .and_then(|f| f.set_modified(SystemTime::now()));
        } else {
            fs::create_dir_all(&self.dir)?;
            let tmp = self.dir.join(format!("{name}.part{}", std::process::id()));
            let written = fs::write(&tmp, &art.bytes).and_then(|()| fs::rename(&tmp, &path));
            if written.is_err() {
                let _ = fs::remove_file(&tmp);
            }
            written?;
        }
        self.trim(&name);
        Ok(path)
    }

    /// Removes the oldest covers beyond the limits, never `keep`. Files that are not ours are
    /// left alone.
    fn trim(&self, keep: &str) {
        let Ok(entries) = fs::read_dir(&self.dir) else {
            return;
        };
        let mut files: Vec<(SystemTime, u64, PathBuf)> = entries
            .flatten()
            .filter(|e| is_ours(&e.file_name().to_string_lossy()))
            .filter_map(|e| {
                let m = e.metadata().ok()?;
                Some((m.modified().ok()?, m.len(), e.path()))
            })
            .collect();
        // Newest first.
        files.sort_by_key(|f| std::cmp::Reverse(f.0));
        let mut count = 0;
        let mut bytes = 0u64;
        for (_, len, path) in files {
            let kept = path.file_name().is_some_and(|n| n == keep);
            count += 1;
            bytes = bytes.saturating_add(len);
            if !kept && (count > MAX_FILES || bytes > MAX_BYTES) {
                let _ = fs::remove_file(&path);
                count -= 1;
                bytes -= len;
            }
        }
    }
}

/// A cover file's name: 16 hex digits and `.jpg` or `.png`.
fn is_ours(name: &str) -> bool {
    let Some((stem, ext)) = name.split_once('.') else {
        return false;
    };
    stem.len() == 16 && stem.bytes().all(|b| b.is_ascii_hexdigit()) && matches!(ext, "jpg" | "png")
}

/// Whether the file at `path` holds exactly `bytes` (a file left half-written by a crash does not).
fn same_bytes(path: &Path, bytes: &[u8]) -> bool {
    match fs::metadata(path) {
        Ok(m) if m.len() == bytes.len() as u64 => fs::read(path).is_ok_and(|b| b == bytes),
        _ => false,
    }
}

/// FNV-1a, 64 bits: a stable name for the same bytes in every run.
fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::time::Duration;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("lj-cover-files-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        d
    }

    fn jpeg(n: u32, size: usize) -> Artwork {
        let mut bytes = vec![0xFF, 0xD8, 0xFF];
        bytes.extend_from_slice(&n.to_le_bytes());
        bytes.resize(size, 7);
        Artwork {
            bytes: Arc::from(bytes),
            mime: "image/jpeg".into(),
        }
    }

    fn names(d: &Path) -> Vec<String> {
        let mut n: Vec<String> = fs::read_dir(d)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        n.sort();
        n
    }

    #[test]
    fn the_same_cover_is_one_file() {
        let d = dir("same");
        let covers = CoverFiles::new(d.clone());
        let a = covers.export(&jpeg(1, 100)).unwrap();
        let b = covers.export(&jpeg(1, 100)).unwrap();
        assert_eq!(a, b);
        assert_eq!(fs::read(&a).unwrap(), &jpeg(1, 100).bytes[..]);
        assert!(a.extension().unwrap() == "jpg");
        assert_eq!(names(&d).len(), 1);
        // A damaged file under the right name is written again.
        fs::write(&a, b"half").unwrap();
        covers.export(&jpeg(1, 100)).unwrap();
        assert_eq!(fs::read(&a).unwrap(), &jpeg(1, 100).bytes[..]);
        let png = Artwork {
            bytes: Arc::from(&b"\x89PNG\r\n\x1a\nxx"[..]),
            mime: "image/png".into(),
        };
        assert!(covers
            .export(&png)
            .unwrap()
            .to_string_lossy()
            .ends_with(".png"));
        let gif = Artwork {
            bytes: Arc::from(&b"GIF89a"[..]),
            mime: "image/gif".into(),
        };
        assert!(covers.export(&gif).is_err());
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn the_oldest_go_first_and_the_newest_stays() {
        let d = dir("trim");
        let covers = CoverFiles::new(d.clone());
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("notes.txt"), b"not ours").unwrap();
        let mut paths = Vec::new();
        for n in 0..(MAX_FILES as u32 + 3) {
            paths.push(covers.export(&jpeg(n, 10)).unwrap());
            // Distinct modification times on file systems with coarse clocks.
            std::thread::sleep(Duration::from_millis(15));
        }
        let left = names(&d);
        assert_eq!(left.len(), MAX_FILES + 1, "{left:?}");
        assert!(left.contains(&"notes.txt".to_string()));
        for p in &paths[..3] {
            assert!(!p.exists());
        }
        for p in &paths[3..] {
            assert!(p.exists());
        }
        // Using an old cover again makes it the newest.
        std::thread::sleep(Duration::from_millis(15));
        covers.export(&jpeg(3, 10)).unwrap();
        std::thread::sleep(Duration::from_millis(15));
        covers.export(&jpeg(100, 10)).unwrap();
        assert!(paths[3].exists());
        assert!(!paths[4].exists());
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_cover_over_the_byte_limit_is_kept_alone() {
        let d = dir("bytes");
        let covers = CoverFiles::new(d.clone());
        let small = covers.export(&jpeg(1, 1000)).unwrap();
        std::thread::sleep(Duration::from_millis(15));
        let big = covers.export(&jpeg(2, MAX_BYTES as usize)).unwrap();
        assert!(big.exists());
        assert!(!small.exists());
        fs::remove_dir_all(&d).unwrap();
    }
}
