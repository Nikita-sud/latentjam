// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// "Remove from LatentJam": the file the phones write (MusicLibrary.android.kt readHiddenIds /
// writeHiddenIds), read and written the same way.

use std::fs;
use std::path::PathBuf;

use lj_library::hidden_tracks::{HiddenTracks, HIDDEN_TRACKS_FILE_NAME};

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("lj-library-hidden-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn reads_a_phone_file() {
    let dir = scratch("phone");
    // As an Android phone leaves it: MediaStore ids, sorted as strings, blank lines possible.
    fs::write(dir.join(HIDDEN_TRACKS_FILE_NAME), "1001\n\n42\n7").unwrap();
    let h = HiddenTracks::in_dir(&dir);
    let ids: Vec<String> = h.load().unwrap().into_iter().collect();
    assert_eq!(ids, ["1001", "42", "7"]);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn writes_sorted_lines_without_a_final_newline() {
    let dir = scratch("write");
    let h = HiddenTracks::in_dir(&dir);
    assert!(h.load().unwrap().is_empty());
    h.hide(&[
        "/m/b.flac".into(),
        "/m/a.mp3".into(),
        "/m/a.mp3".into(),
        " ".into(),
    ])
    .unwrap();
    assert_eq!(fs::read_to_string(h.path()).unwrap(), "/m/a.mp3\n/m/b.flac");
    // UTF-16 order, as Kotlin's sorted(): U+1F600 (a surrogate pair, D83D DE00) before U+FF21,
    // the opposite of the order of code points.
    h.hide(&["/m/\u{1F600}".into(), "/m/\u{FF21}".into()])
        .unwrap();
    let text = fs::read_to_string(h.path()).unwrap();
    let lines: Vec<&str> = text.split('\n').collect();
    assert_eq!(
        lines,
        ["/m/a.mp3", "/m/b.flac", "/m/\u{1F600}", "/m/\u{FF21}"]
    );
    h.unhide(&["/m/b.flac".into()]).unwrap();
    assert!(!h.load().unwrap().contains("/m/b.flac"));
    h.unhide_all().unwrap();
    assert!(h.load().unwrap().is_empty());
    assert_eq!(fs::read_to_string(h.path()).unwrap(), "");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn bytes_that_are_not_text_spoil_only_their_own_line() {
    let dir = scratch("not-text");
    let h = HiddenTracks::in_dir(&dir);
    fs::write(h.path(), b"/m/a.mp3\n/m/\xff.mp3").unwrap();
    assert!(h.load().unwrap().contains("/m/a.mp3"));
    h.hide(&["/m/b.mp3".into()]).unwrap();
    h.unhide(&["/m/a.mp3".into()]).unwrap();
    let ids = h.load().unwrap();
    assert!(ids.contains("/m/b.mp3") && !ids.contains("/m/a.mp3"));
    let _ = fs::remove_dir_all(dir);
}

/// A file name may hold a line break (Linux, macOS): it stays one track, and never hides the one
/// its first line names.
#[test]
fn an_id_with_a_line_break_stays_one_id() {
    let dir = scratch("line-break");
    let h = HiddenTracks::in_dir(&dir);
    let ids: Vec<String> = vec![
        "/m/a\nb.mp3".into(),
        "/m/c\rd.mp3".into(),
        "/m/%250A".into(),
    ];
    h.hide(&ids).unwrap();
    assert_eq!(h.load().unwrap(), ids.iter().cloned().collect());
    h.unhide(&ids).unwrap();
    assert!(h.load().unwrap().is_empty());
    let _ = fs::remove_dir_all(dir);
}
