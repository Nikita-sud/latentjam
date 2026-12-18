// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The answer to "is there a real graphics card?" kept from one start to the next. Asking the
//! system costs the start of the program some tens of milliseconds (41 on an x64 and 75 on an
//! arm64 GitHub runner), and the answer almost never changes. So a start takes the answer of the
//! last one from a small file in the cache folder, and the system is asked again once the window
//! is up, on a thread of its own: a changed answer (another card, a new driver, a remote session)
//! is written down for the next start. A wrong answer lives for one start.
//!
//! No file, or a file that says neither word: the system is asked at the start, as before.
//!
//! Only Windows asks at all; the rules are here for every system so they are tested on any.
#![cfg_attr(not(windows), allow(dead_code))]

use std::path::{Path, PathBuf};

/// The file in the cache folder.
pub const GRAPHICS_CARD_MEMORY_FILE: &str = "graphics-card-v1.txt";

const REAL: &str = "real";
const SOFTWARE: &str = "software";
/// Longer than either word with a line end: a file larger than this is not ours and is not read.
const LONGEST: u64 = 16;

pub(crate) fn file_in(cache: &Path) -> PathBuf {
    cache.join(GRAPHICS_CARD_MEMORY_FILE)
}

pub(crate) fn text_of(real: bool) -> &'static str {
    if real {
        REAL
    } else {
        SOFTWARE
    }
}

pub(crate) fn parse(text: &str) -> Option<bool> {
    match text.trim() {
        REAL => Some(true),
        SOFTWARE => Some(false),
        _ => None,
    }
}

/// The remembered answer; none when there is no file or it is not one of ours.
pub(crate) fn read(cache: &Path) -> Option<bool> {
    let path = file_in(cache);
    if std::fs::metadata(&path).ok()?.len() > LONGEST {
        return None;
    }
    parse(&std::fs::read_to_string(path).ok()?)
}

/// Keeps the answer. A failure costs the next start one question and is not reported.
pub(crate) fn write(cache: &Path, real: bool) {
    let _ = lj_core::atomic_file::write(&file_in(cache), text_of(real).as_bytes());
}

/// What a start knows: the answer, and whether it was only remembered (and is to be asked again
/// once the window is up).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AtStart {
    pub answer: Option<bool>,
    pub remembered: bool,
}

/// The answer for this start: the remembered one, or `ask`'s (kept for the next start when it is
/// one).
pub(crate) fn at_start(cache: &Path, ask: impl FnOnce() -> Option<bool>) -> AtStart {
    if let Some(answer) = read(cache) {
        return AtStart {
            answer: Some(answer),
            remembered: true,
        };
    }
    let answer = ask();
    if let Some(real) = answer {
        write(cache, real);
    }
    AtStart {
        answer,
        remembered: false,
    }
}

/// Asks again after a start that went by the `remembered` answer, and writes the answer down when
/// it has changed. No answer changes nothing. Says whether the file was rewritten.
pub(crate) fn ask_again(
    cache: &Path,
    remembered: bool,
    ask: impl FnOnce() -> Option<bool>,
) -> bool {
    match ask() {
        Some(now) if now != remembered => {
            write(cache, now);
            true
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("lj-card-memory-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn never() -> Option<bool> {
        panic!("the system is not asked when the answer is remembered")
    }

    #[test]
    fn the_first_start_asks_and_the_next_remembers() {
        // The cache folder itself need not exist yet.
        let cache = scratch("first").join("cache");
        for real in [false, true] {
            let _ = std::fs::remove_dir_all(&cache);
            let first = at_start(&cache, || Some(real));
            assert_eq!(
                first,
                AtStart {
                    answer: Some(real),
                    remembered: false
                }
            );
            let next = at_start(&cache, never);
            assert_eq!(
                next,
                AtStart {
                    answer: Some(real),
                    remembered: true
                }
            );
        }
        std::fs::remove_dir_all(cache.parent().unwrap()).unwrap();
    }

    #[test]
    fn no_answer_is_not_remembered() {
        let cache = scratch("none");
        let first = at_start(&cache, || None);
        assert_eq!(
            first,
            AtStart {
                answer: None,
                remembered: false
            }
        );
        assert!(!file_in(&cache).exists());
        let _ = std::fs::remove_dir_all(&cache);
    }

    #[test]
    fn a_spoiled_file_is_as_good_as_none_and_is_put_right() {
        let cache = scratch("spoiled");
        std::fs::create_dir_all(&cache).unwrap();
        let spoiled: [&[u8]; 6] = [
            b"",
            b"yes",
            b"real software",
            b"REAL",
            &[0xFF, 0xFE, 0x00],
            &[b'r'; 4096],
        ];
        for bytes in spoiled {
            std::fs::write(file_in(&cache), bytes).unwrap();
            assert_eq!(read(&cache), None, "{bytes:?}");
            let start = at_start(&cache, || Some(false));
            assert_eq!(
                start,
                AtStart {
                    answer: Some(false),
                    remembered: false
                }
            );
            assert_eq!(read(&cache), Some(false));
        }
        // A folder where the file should be: still no error, the system is asked every start.
        std::fs::remove_file(file_in(&cache)).unwrap();
        std::fs::create_dir(file_in(&cache)).unwrap();
        assert_eq!(at_start(&cache, || Some(true)).answer, Some(true));
        assert_eq!(read(&cache), None);
        std::fs::remove_dir_all(&cache).unwrap();
    }

    #[test]
    fn a_line_end_after_the_word_is_read() {
        assert_eq!(parse("real\r\n"), Some(true));
        assert_eq!(parse("software\n"), Some(false));
        assert_eq!(parse(text_of(true)), Some(true));
        assert_eq!(parse(text_of(false)), Some(false));
    }

    #[test]
    fn a_changed_answer_is_written_down_and_lives_one_start() {
        let cache = scratch("changed");
        // The card was taken out: this start still went by "real".
        write(&cache, true);
        let start = at_start(&cache, never);
        assert_eq!(start.answer, Some(true));
        assert!(start.remembered);
        assert!(ask_again(&cache, true, || Some(false)));
        assert_eq!(at_start(&cache, never).answer, Some(false));
        // The same answer, or none: the file stays as it is.
        assert!(!ask_again(&cache, false, || Some(false)));
        assert!(!ask_again(&cache, false, || None));
        assert_eq!(read(&cache), Some(false));
        std::fs::remove_dir_all(&cache).unwrap();
    }
}
