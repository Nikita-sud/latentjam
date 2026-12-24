// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Edit tags end to end on temporary copies: the form, the save through lj-tags' durable writer,
//! a library scan reading the files again, and the audio bytes compared before and after.
//! `LJ_TAG_E2E_FILES=<dir>` adds real files (copied first; the originals are never opened for
//! writing).

use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc};

use super::tagform::{self, BulkForm, Field, Saved, TagForm};
use lj_core::library::{Library, ScanEvent};
use lj_core::AppDirs;

fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("lj-tag-e2e-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn syncsafe(n: usize) -> [u8; 4] {
    [
        ((n >> 21) & 0x7F) as u8,
        ((n >> 14) & 0x7F) as u8,
        ((n >> 7) & 0x7F) as u8,
        (n & 0x7F) as u8,
    ]
}

fn id3_text(id: &str, value: &str) -> Vec<u8> {
    let mut payload = vec![1u8, 0xFF, 0xFE];
    for u in value.encode_utf16() {
        payload.extend_from_slice(&u.to_le_bytes());
    }
    let mut f = id.as_bytes().to_vec();
    f.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    f.extend_from_slice(&[0, 0]);
    f.extend(payload);
    f
}

/// MPEG-1 Layer III frames, 128 kb/s at 44.1 kHz (417 bytes each), with a counting payload.
fn mpeg_frames(n: usize) -> Vec<u8> {
    let mut out = Vec::new();
    for i in 0..n {
        out.extend_from_slice(&[0xFF, 0xFB, 0x90, 0x64]);
        out.extend((0..413).map(|k| ((i * 31 + k) % 251) as u8));
    }
    out
}

pub(super) fn mp3(title: &str, artist: &str, album: &str) -> Vec<u8> {
    let mut body = id3_text("TIT2", title);
    body.extend(id3_text("TPE1", artist));
    body.extend(id3_text("TALB", album));
    body.extend(id3_text("TRCK", "3"));
    let mut out = b"ID3\x03\x00\x00".to_vec();
    out.extend_from_slice(&syncsafe(body.len()));
    out.extend(body);
    out.extend(mpeg_frames(40));
    out
}

/// A FLAC file: STREAMINFO, a Vorbis comment, then frame bytes (sync code first).
fn flac(title: &str, artist: &str) -> Vec<u8> {
    flac_of(&format!("{title}\nARTIST={artist}"))
}

/// A FLAC file with the title, then a `KEY=value` a line.
fn flac_of(title_and_more: &str) -> Vec<u8> {
    let mut out = b"fLaC".to_vec();
    out.push(0);
    out.extend_from_slice(&[0, 0, 34]);
    let mut info = vec![0x10, 0x00, 0x10, 0x00, 0, 0, 0, 0, 0, 0];
    let packed: u64 = (44_100u64 << 44) | (1u64 << 41) | (15u64 << 36) | 44_100;
    info.extend_from_slice(&packed.to_be_bytes());
    info.extend_from_slice(&[0; 16]);
    out.extend(info);
    let vendor = b"test";
    let comments = format!("TITLE={title_and_more}");
    let comments: Vec<&str> = comments.lines().collect();
    let mut vc = (vendor.len() as u32).to_le_bytes().to_vec();
    vc.extend_from_slice(vendor);
    vc.extend_from_slice(&(comments.len() as u32).to_le_bytes());
    for c in &comments {
        vc.extend_from_slice(&(c.len() as u32).to_le_bytes());
        vc.extend_from_slice(c.as_bytes());
    }
    out.push(0x80 | 4);
    out.extend_from_slice(&(vc.len() as u32).to_be_bytes()[1..]);
    out.extend(vc);
    // A frame header, its checksum last.
    out.extend_from_slice(&[0xFF, 0xF8, 0x69, 0x18, 0, 0xFF, 0x4C]);
    out.extend((0..20_000).map(|k| (k % 253) as u8));
    out
}

/// The bytes after the tags: the ID3v2 tag's end for MP3, the last metadata block's for FLAC.
fn audio_of(bytes: &[u8]) -> Vec<u8> {
    if bytes.starts_with(b"ID3") {
        let s = &bytes[6..10];
        let size = ((s[0] as usize) << 21)
            | ((s[1] as usize) << 14)
            | ((s[2] as usize) << 7)
            | s[3] as usize;
        let mut at = 10 + size;
        // Padding after the frames belongs to the tag.
        while at < bytes.len() && bytes[at] == 0 {
            at += 1;
        }
        return bytes[at..].to_vec();
    }
    if bytes.starts_with(b"fLaC") {
        let mut at = 4;
        loop {
            let last = bytes[at] & 0x80 != 0;
            let len = u32::from_be_bytes([0, bytes[at + 1], bytes[at + 2], bytes[at + 3]]) as usize;
            at += 4 + len;
            if last {
                return bytes[at..].to_vec();
            }
        }
    }
    bytes.to_vec()
}

fn scan(folder: &Path, data: &Path) -> Vec<lj_core::Track> {
    let dirs = AppDirs {
        data: data.join("data"),
        cache: data.join("cache"),
    };
    let mut lib = Library::open(&dirs);
    lib.add_folder(folder.to_path_buf()).unwrap();
    let (tx, rx) = mpsc::channel();
    lib.start_scan(Arc::new(lj_audio::OwnTagReader), move |e| {
        if let ScanEvent::Finished(r) = e {
            let _ = tx.send(r.tracks);
        }
    })
    .join()
    .unwrap();
    rx.recv().unwrap()
}

/// Text an older tagger garbled reads right in the library, the editor shows what the file holds,
/// and an edit of another field leaves it there.
#[test]
fn garbled_text_is_repaired_in_the_library_and_kept_in_the_file() {
    let root = scratch("garbled");
    let music = root.join("music");
    std::fs::create_dir_all(&music).unwrap();
    let garbled = "Beyonc\u{c3}\u{a9}";
    let files = [music.join("a.mp3"), music.join("b.flac")];
    std::fs::write(&files[0], mp3(garbled, garbled, garbled)).unwrap();
    let more = format!("{garbled}\nARTIST={garbled} & X\nARTISTS={garbled}\nARTISTS=X\nALBUM={garbled}\nALBUMARTIST={garbled}\nGENRE={garbled}");
    std::fs::write(&files[1], flac_of(&more)).unwrap();
    let right = |t: &lj_core::Track| {
        assert_eq!(t.title, "Beyoncé");
        assert_eq!(t.artists[0], "Beyoncé");
        assert_eq!(t.album.as_deref(), Some("Beyoncé"));
    };
    let tracks = scan(&music, &root);
    tracks.iter().for_each(right);
    let b = &tracks[1];
    assert_eq!(b.artists, ["Beyoncé", "X"]);
    assert_eq!(b.credit_line(), "Beyoncé & X");
    assert_eq!(b.album_artist.as_deref(), Some("Beyoncé"));
    assert_eq!(b.genre.as_deref(), Some("Beyoncé"));

    for path in &files {
        let snap = tagform::read(path).unwrap();
        assert_eq!(snap.title.as_deref(), Some(garbled));
        let mut form = TagForm::new(path.clone(), "id".into(), &snap);
        form.set(Field::Year, "1999".into());
        let saved = tagform::save(
            &root.join("tag-recovery"),
            path,
            "id",
            &form.edits(),
            &form.seen,
        );
        assert_eq!(saved, Saved::Done);
        let after = tagform::read(path).unwrap();
        assert_eq!(after.year.as_deref(), Some("1999"));
        assert_eq!(
            (after.title, after.artist, after.album),
            (snap.title, snap.artist, snap.album)
        );
    }
    let again = scan(&music, &root);
    again.iter().for_each(right);
    assert!(again.iter().all(|t| t.year == Some(1999)));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn edit_save_rescan_keeps_the_audio() {
    let root = scratch("one");
    let music = root.join("music");
    std::fs::create_dir_all(&music).unwrap();
    let a = music.join("a.mp3");
    let b = music.join("b.flac");
    std::fs::write(&a, mp3("Old title", "Old artist", "Old album")).unwrap();
    std::fs::write(&b, flac("Flac title", "Flac artist")).unwrap();
    let before_a = audio_of(&std::fs::read(&a).unwrap());
    let before_b = audio_of(&std::fs::read(&b).unwrap());
    // The first scan, as the window has it before the edit.
    let first = scan(&music, &root);
    assert_eq!(first.len(), 2);

    let recovery = root.join("tag-recovery");
    for (path, title) in [(&a, "Новое название"), (&b, "New FLAC title")] {
        let snap = tagform::read(path).unwrap();
        let mut form = TagForm::new(path.clone(), "id".into(), &snap);
        form.set(Field::Title, title.into());
        form.set(Field::Year, "1999".into());
        form.set(Field::Lyrics, "La la".into());
        assert!(form.can_save());
        assert_eq!(
            tagform::save(
                &recovery,
                path,
                &path.display().to_string(),
                &form.edits(),
                &form.seen
            ),
            Saved::Done
        );
    }
    // Removing a field: emptied = removed.
    let snap = tagform::read(&a).unwrap();
    let mut form = TagForm::new(a.clone(), "id".into(), &snap);
    form.set(Field::Album, String::new());
    assert_eq!(
        tagform::save(&recovery, &a, "a", &form.edits(), &form.seen),
        Saved::Done
    );

    assert_eq!(
        audio_of(&std::fs::read(&a).unwrap()),
        before_a,
        "MP3 audio unchanged"
    );
    assert_eq!(
        audio_of(&std::fs::read(&b).unwrap()),
        before_b,
        "FLAC audio unchanged"
    );

    let again = scan(&music, &root);
    let by = |p: &Path| again.iter().find(|t| t.path == p).unwrap().clone();
    let ta = by(&a);
    assert_eq!(ta.title, "Новое название");
    assert_eq!(ta.artists, ["Old artist"]);
    assert!(
        ta.album.as_deref().unwrap_or("").is_empty(),
        "album removed"
    );
    assert_eq!(ta.year, Some(1999));
    let tb = by(&b);
    assert_eq!(tb.title, "New FLAC title");
    assert_eq!(tb.artists, ["Flac artist"]);
    let lyrics = tagform::read(&b).unwrap();
    assert_eq!(Field::Lyrics.of(&lyrics), "La la");
    let _ = std::fs::remove_dir_all(&root);
}

/// A reissue: the album is of the year it first came out, as the Year sort has it.
#[test]
fn a_scan_keeps_the_original_year_beside_the_editions() {
    let root = scratch("original-year");
    let music = root.join("music");
    std::fs::create_dir_all(&music).unwrap();
    let dates = "A\nDATE=2011\nORIGINALDATE=1973-03-01\nALBUM=B";
    std::fs::write(music.join("a.flac"), flac_of(dates)).unwrap();
    let t = scan(&music, &root).remove(0);
    assert_eq!((t.year, t.original_year), (Some(2011), Some(1973)));
    let lib = super::library::Lib::build([t].into());
    let year = lj_library::catalog::album_year(&lib.catalog.albums[0].tracks);
    assert_eq!(year, Some(1973));
    let _ = std::fs::remove_dir_all(&root);
}

/// Lines pasted, typed and left alone in the lyrics' box, through the file and back.
#[test]
fn lyrics_keep_their_lines() {
    use iced::widget::text_editor::{Action, Edit, Motion};
    let root = scratch("lyrics");
    std::fs::create_dir_all(&root).unwrap();
    let recovery = root.join("tag-recovery");
    for (name, file) in [
        ("a.mp3", mp3("Title", "Artist", "Album")),
        ("b.flac", flac("Title", "Artist")),
    ] {
        let path = root.join(name);
        std::fs::write(&path, file).unwrap();
        let form = || TagForm::new(path.clone(), "id".into(), &tagform::read(&path).unwrap());
        let save = |f: &TagForm| {
            assert!(f.can_save());
            let saved = tagform::save(&recovery, &path, name, &f.edits(), &f.seen);
            assert_eq!(saved, Saved::Done);
        };
        let paste = |s: &str| Action::Edit(Edit::Paste(Arc::new(s.to_string())));

        let mut f = form();
        f.edit_lyrics(paste("[00:01.00]One\r\n\r\nТри"));
        f.edit_lyrics(Action::Edit(Edit::Enter));
        f.edit_lyrics(Action::Edit(Edit::Insert('4')));
        save(&f);
        let lines = "[00:01.00]One\n\nТри\n4";
        assert_eq!(form().get(Field::Lyrics), lines);

        // Read again, moved about in, typed and taken back: nothing to save.
        let mut f = form();
        f.edit_lyrics(Action::Move(Motion::DocumentEnd));
        f.edit_lyrics(Action::SelectAll);
        assert!(!f.changed());
        f.edit_lyrics(Action::Move(Motion::DocumentEnd));
        f.edit_lyrics(Action::Edit(Edit::Insert('!')));
        assert!(f.changed());
        f.edit_lyrics(Action::Edit(Edit::Backspace));
        assert!(!f.changed() && f.edits().lyrics.is_none());
        // Another field saved leaves the lines as they are.
        f.set(Field::Title, "Other".into());
        save(&f);
        assert_eq!(form().get(Field::Lyrics), lines);

        // A file that breaks its lines the Windows way goes on doing so.
        let mut f = form();
        f.set(Field::Lyrics, "One\r\nTwo\r\nThree".into());
        save(&f);
        let mut f = form();
        let kept = f.get(Field::Lyrics).to_string();
        f.edit_lyrics(Action::Edit(Edit::Insert('_')));
        assert_eq!(f.get(Field::Lyrics), format!("_{kept}"));
        f.edit_lyrics(Action::Move(Motion::DocumentEnd));
        f.edit_lyrics(paste("\nFour"));
        let breaks = |s: &str| (s.matches("\r\n").count(), s.matches('\n').count());
        let (crlf, all) = breaks(f.get(Field::Lyrics));
        assert_eq!(all, 3);
        assert!(
            crlf == 3 || !kept.contains('\r'),
            "{:?}",
            f.get(Field::Lyrics)
        );
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn bulk_edit_writes_every_file_and_keeps_their_own_titles() {
    let root = scratch("bulk");
    let files: Vec<PathBuf> = (0..3)
        .map(|i| {
            let p = root.join(format!("{i}.mp3"));
            std::fs::write(
                &p,
                mp3(&format!("Song {i}"), "Artist", &format!("Album {i}")),
            )
            .unwrap();
            p
        })
        .collect();
    let audio: Vec<Vec<u8>> = files
        .iter()
        .map(|p| audio_of(&std::fs::read(p).unwrap()))
        .collect();
    let read: Vec<_> = files
        .iter()
        .map(|p| {
            (
                p.clone(),
                p.display().to_string(),
                tagform::read(p).unwrap(),
            )
        })
        .collect();
    let mut form = BulkForm::new(read);
    // Different albums: no common value; set one for all.
    let album = form.field_mut(Field::Album).unwrap();
    assert!(album.common.is_none());
    album.value = "One album".into();
    form.field_mut(Field::Genre).unwrap().value = "Rock".into();
    assert_eq!(form.changed_count(), 2);
    assert!(form.can_save());
    let edits = form.edits();
    assert_eq!(edits.title, None, "titles are never in a bulk edit");
    let recovery = root.join("rec");
    for ((p, id), seen) in form.files.iter().zip(&form.seen) {
        assert_eq!(tagform::save(&recovery, p, id, &edits, seen), Saved::Done);
    }
    for (i, p) in files.iter().enumerate() {
        let t = tagform::read(p).unwrap();
        assert_eq!(t.album.as_deref(), Some("One album"));
        assert_eq!(t.title.as_deref(), Some(format!("Song {i}").as_str()));
        assert_eq!(audio_of(&std::fs::read(p).unwrap()), audio[i]);
    }
    let _ = std::fs::remove_dir_all(&root);
}

/// Real files from `LJ_TAG_E2E_FILES`, each copied to a scratch folder first.
#[test]
fn real_files_when_given() {
    let Some(dir) = std::env::var_os("LJ_TAG_E2E_FILES").map(PathBuf::from) else {
        return;
    };
    let root = scratch("real");
    let mut n = 0;
    for entry in std::fs::read_dir(&dir).unwrap().flatten() {
        let src = entry.path();
        if !src.is_file() {
            continue;
        }
        let copy = root.join(src.file_name().unwrap());
        std::fs::copy(&src, &copy).unwrap();
        let Ok(snap) = tagform::read(&copy) else {
            continue;
        };
        let before = audio_of(&std::fs::read(&copy).unwrap());
        let mut form = TagForm::new(copy.clone(), "x".into(), &snap);
        if form.refused.is_some() {
            continue;
        }
        form.set(Field::Title, "E2E title".into());
        assert_eq!(
            tagform::save(&root.join("rec"), &copy, "x", &form.edits(), &form.seen),
            Saved::Done,
            "{}",
            src.display()
        );
        assert_eq!(
            tagform::read(&copy).unwrap().title.as_deref(),
            Some("E2E title")
        );
        if copy.extension().is_some_and(|e| e == "mp3" || e == "flac") {
            assert_eq!(
                audio_of(&std::fs::read(&copy).unwrap()),
                before,
                "{}",
                src.display()
            );
        }
        n += 1;
    }
    eprintln!("[tag e2e] {n} real files edited");
    let _ = std::fs::remove_dir_all(&root);
}
