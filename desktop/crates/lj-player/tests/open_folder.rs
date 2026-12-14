// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Opening a folder plays the audio files directly in it, in natural name order.

use std::path::PathBuf;

#[test]
fn a_folder_opens_as_its_audio_files_in_name_order() {
    let dir = std::env::temp_dir().join(format!("lj-open-folder-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    for name in [
        "10 Outro.flac",
        "2 Intro.MP3",
        "cover.jpg",
        "notes.txt",
        "1 Start.opus",
    ] {
        std::fs::write(dir.join(name), b"x").unwrap();
    }
    std::fs::write(dir.join("sub").join("deep.mp3"), b"x").unwrap();
    let single = dir.join("notes.txt");
    let got = lj_player::expand_opened(&[dir.clone(), single.clone()]);
    let want: Vec<PathBuf> = ["1 Start.opus", "2 Intro.MP3", "10 Outro.flac"]
        .iter()
        .map(|n| dir.join(n))
        .chain([single])
        .collect();
    assert_eq!(got, want);
    let _ = std::fs::remove_dir_all(&dir);
}
