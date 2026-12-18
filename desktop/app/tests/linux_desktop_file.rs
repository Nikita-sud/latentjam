// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// The Linux package's launcher, tools/desktop/linux/latentjam.desktop, and its icons, held to the
// program: the file's name is the id the window and MPRIS give, its types are the ones the
// program opens, and every line is one a desktop reads. Text and bytes only, the same on every
// system.

use std::collections::BTreeSet;
use std::path::PathBuf;

use lj_platform::desktop_entry::{opened_mime_types, APP_ID, PLAYLIST_MIME_TYPES};

fn linux_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("desktop/app sits in the repository")
        .join("tools")
        .join("desktop")
        .join("linux")
}

fn desktop_file() -> PathBuf {
    linux_dir().join(format!("{APP_ID}.desktop"))
}

/// The `[Desktop Entry]` group's keys and values, after every line was checked.
fn entries() -> Vec<(String, String)> {
    let path = desktop_file();
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        .replace("\r\n", "\n");
    let mut group: Option<String> = None;
    let mut out = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let n = n + 1;
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            assert!(
                !name.is_empty()
                    && name
                        .chars()
                        .all(|c| (c.is_ascii_graphic() || c == ' ') && c != '[' && c != ']'),
                "line {n}: group {line:?}"
            );
            assert!(
                group.is_some() || name == "Desktop Entry",
                "line {n}: the first group must be [Desktop Entry]"
            );
            group = Some(name.to_string());
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            panic!("line {n}: neither a group, a comment nor Key=Value: {line:?}");
        };
        assert!(group.is_some(), "line {n}: a key before any group");
        // `Key` or `Key[locale]`, the key of A-Z, a-z, 0-9 and `-`, no space around `=`.
        let (name, locale) = match key.split_once('[') {
            Some((name, rest)) => (name, rest.strip_suffix(']')),
            None => (key, Some("")),
        };
        assert!(
            !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'),
            "line {n}: key {key:?}"
        );
        let locale = locale.unwrap_or_else(|| panic!("line {n}: key {key:?}"));
        assert!(
            locale
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "_@.".contains(c)),
            "line {n}: locale of {key:?}"
        );
        assert_eq!(value.trim(), value, "line {n}: space around the value");
        if group.as_deref() == Some("Desktop Entry") {
            assert!(
                !out.iter().any(|(k, _): &(String, String)| k == key),
                "line {n}: {key} twice"
            );
            out.push((key.to_string(), value.to_string()));
        }
    }
    assert!(!out.is_empty(), "no [Desktop Entry] group");
    out
}

fn value(key: &str) -> String {
    entries()
        .into_iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v)
        .unwrap_or_else(|| panic!("no {key}= in {}", desktop_file().display()))
}

/// A `;`-separated list, which ends in `;`.
fn list(key: &str) -> Vec<String> {
    let v = value(key);
    let items = v
        .strip_suffix(';')
        .unwrap_or_else(|| panic!("{key} does not end in ';': {v:?}"));
    items.split(';').map(str::to_string).collect()
}

#[test]
fn the_file_is_named_by_the_id_the_window_and_mpris_give() {
    let path = desktop_file();
    assert!(path.is_file(), "{}", path.display());
    assert_eq!(
        path.file_stem().and_then(|s| s.to_str()),
        Some(APP_ID),
        "the .desktop file's id"
    );
    assert_eq!(value("StartupWMClass"), APP_ID);
    assert_eq!(value("Icon"), APP_ID);
    // The window takes the same id as its Wayland app id and X11 class (lj-ui's `run`).
    let ui = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("desktop/")
        .join("crates/lj-ui/src/lib.rs");
    let ui = std::fs::read_to_string(&ui).expect("lj-ui's lib.rs");
    assert!(
        ui.contains("application_id: lj_platform::desktop_entry::APP_ID"),
        "the window's application id is not APP_ID"
    );
}

#[test]
fn the_types_are_exactly_the_ones_the_program_opens() {
    let listed = list("MimeType");
    let unique: BTreeSet<&String> = listed.iter().collect();
    assert_eq!(unique.len(), listed.len(), "a type twice: {listed:?}");
    let program = opened_mime_types();
    let missing: Vec<&String> = program.iter().filter(|t| !listed.contains(t)).collect();
    let extra: Vec<&String> = listed.iter().filter(|t| !program.contains(t)).collect();
    assert!(
        missing.is_empty() && extra.is_empty(),
        "MimeType differs from opened_mime_types(): missing {missing:?}, extra {extra:?}"
    );
    for t in &listed {
        let (kind, sub) = t.split_once('/').unwrap_or_else(|| panic!("{t:?}"));
        assert!(
            !kind.is_empty() && !sub.is_empty() && !t.contains(' '),
            "{t:?}"
        );
    }
}

#[test]
fn the_playlist_types_are_the_files_the_program_imports() {
    // A file of each playlist extension is one the program hands to the playlist import
    // (`main.rs`: `playlists_to_window`), and an audio file is not.
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("linux-desktop-file");
    std::fs::create_dir_all(&dir).expect("a temporary folder");
    for (ext, types) in PLAYLIST_MIME_TYPES {
        assert!(!types.is_empty());
        let file = dir.join(format!("list.{ext}"));
        std::fs::write(&file, "#EXTM3U\n").expect("a playlist file");
        assert!(lj_ui::is_playlist_file(&file), "{}", file.display());
    }
    let song = dir.join("song.flac");
    std::fs::write(&song, b"fLaC").expect("an audio file");
    assert!(!lj_ui::is_playlist_file(&song));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_launcher_has_what_a_desktop_needs() {
    assert_eq!(value("Type"), "Application");
    assert_eq!(value("Name"), "LatentJam");
    assert!(!value("GenericName").is_empty());
    assert!(!value("Comment").is_empty());
    assert_eq!(value("Terminal"), "false");
    // The program, with the files a file manager hands it as arguments (`main.rs` opens them).
    assert_eq!(value("Exec"), "latentjam %F");
    let categories = list("Categories");
    for c in ["AudioVideo", "Audio", "Player"] {
        assert!(categories.iter().any(|x| x == c), "{c} in {categories:?}");
    }
}

/// The width and height of a PNG, from its header.
fn png_size(bytes: &[u8]) -> (u32, u32) {
    assert!(
        bytes.len() > 24 && bytes.starts_with(b"\x89PNG\r\n\x1a\n") && &bytes[12..16] == b"IHDR"
    );
    let be = |at: usize| u32::from_be_bytes(bytes[at..at + 4].try_into().expect("4 bytes"));
    (be(16), be(20))
}

#[test]
fn every_icon_is_the_size_its_folder_says() {
    let hicolor = linux_dir().join("icons").join("hicolor");
    let mut sizes = Vec::new();
    for entry in std::fs::read_dir(&hicolor).expect("icons/hicolor") {
        let dir = entry.expect("an entry").path();
        let name = dir
            .file_name()
            .and_then(|n| n.to_str())
            .expect("a name")
            .to_string();
        let (w, h) = name.split_once('x').unwrap_or_else(|| panic!("{name}"));
        let side: u32 = w.parse().unwrap_or_else(|_| panic!("{name}"));
        assert_eq!(w, h, "{name}");
        let png = dir.join("apps").join(format!("{APP_ID}.png"));
        let bytes = std::fs::read(&png).unwrap_or_else(|e| panic!("{}: {e}", png.display()));
        assert_eq!(png_size(&bytes), (side, side), "{}", png.display());
        sizes.push(side);
    }
    // The icon theme spec's one size every application should install.
    assert!(sizes.contains(&48), "{sizes:?}");
}
