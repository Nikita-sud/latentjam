// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Turns a path into a text string and back without losing anything, even when the path is not
//! valid UTF-8. Stored files (folder list, scan cache) and track ids use this string.
//!
//! Valid Unicode stays readable; `%` becomes `%25`; anything that is not Unicode is escaped. How the
//! raw form of a path looks differs by OS, so that part lives in one small module per OS family.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

#[cfg(unix)]
#[path = "pathcodec/unix.rs"]
mod os;
#[cfg(windows)]
#[path = "pathcodec/windows.rs"]
mod os;
#[cfg(not(any(unix, windows)))]
#[path = "pathcodec/other.rs"]
mod os;

/// Lossless text form of a path.
pub fn encode(path: &Path) -> String {
    os::encode(path.as_os_str())
}

/// Reverses [`encode`]. Returns `None` for text that `encode` cannot have produced on this OS.
pub fn decode(text: &str) -> Option<PathBuf> {
    os::decode(text).map(PathBuf::from)
}

/// Escapes `%` in a valid Unicode piece so that `%` can introduce escapes.
fn push_escaped_str(out: &mut String, s: &str) {
    for c in s.chars() {
        if c == '%' {
            out.push_str("%25");
        } else {
            out.push(c);
        }
    }
}

#[allow(dead_code)]
fn from_plain(text: &str) -> Option<OsString> {
    if text.contains('%') {
        None
    } else {
        Some(OsString::from(text))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unicode_paths_round_trip_and_stay_readable() {
        for p in [
            "Music/Кино/Группа крови.mp3",
            "音楽/曲.flac",
            "a%b/100%.ogg",
            "plain.wav",
        ] {
            let enc = encode(Path::new(p));
            assert_eq!(decode(&enc).unwrap(), PathBuf::from(p));
            if !p.contains('%') {
                assert_eq!(enc, p);
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn non_utf8_unix_path_round_trips() {
        use std::os::unix::ffi::OsStringExt;
        let raw = OsString::from_vec(vec![b'a', 0xff, b'/', 0xc3, b'%']);
        let enc = encode(Path::new(&raw));
        assert_eq!(decode(&enc).unwrap().into_os_string(), raw);
    }
}
