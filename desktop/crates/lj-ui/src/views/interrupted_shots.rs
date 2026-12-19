// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Settings → Library → Interrupted saves in the real window, over journal records written into a
//! scratch data folder (no file of the owner's): the rows and their notes, "Finish now", and
//! "Forget" after its question. The window's jobs are run here, as the runtime would run them.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use iced::{Point, Size};
use lj_tags::write::{FileRecoveryDirectory, Journal, JournalRecord, JournalState};

use super::sound_shots::{click, deps, renderer, scratch, texts, tracks};
use crate::app::extra::{Dialog, Section, X};
use crate::app::interrupted::{self, Finished, Is};
use crate::app::library::Lib;
use crate::app::{App, Message, Page};
use crate::strings as s;

/// Reads the journal as the window's job does, until no read is waiting.
fn settle(a: &mut App) {
    for _ in 0..4 {
        if !a.interrupted.busy {
            return;
        }
        let r = interrupted::read(
            &interrupted::recovery_dir(&a.deps.dirs.data),
            true,
            &HashMap::new(),
        );
        let _ = a.update(Message::Interrupted(Is::Read(Arc::new(r))));
    }
    assert!(!a.interrupted.busy, "the reads never settled");
}

fn shown(r: &iced::Renderer, a: &App) -> Vec<String> {
    texts(r, a).into_iter().map(|(t, _)| t).collect()
}

/// The Forget button on the row named `name` (the rows' names are drawn clipped, so the row is
/// found by its place in the list; a row without the button has none).
fn forget_on(r: &iced::Renderer, a: &App, name: &str) -> Vec<Message> {
    let saves = a.interrupted_saves();
    let at = saves
        .iter()
        .position(|x| x.label.as_deref() == Some(name))
        .unwrap_or_else(|| panic!("{name:?} is not listed: {saves:?}"));
    if !saves[at].forgettable {
        assert_eq!(
            buttons(r, a).len(),
            saves.iter().filter(|x| x.forgettable).count()
        );
        return Vec::new();
    }
    let nth = saves[..at].iter().filter(|x| x.forgettable).count();
    let b = buttons(r, a)[nth];
    click(r, a, Point::new(b.center_x(), b.center_y()))
}

fn buttons(r: &iced::Renderer, a: &App) -> Vec<iced::Rectangle> {
    let mut found: Vec<iced::Rectangle> = texts(r, a)
        .into_iter()
        .filter(|(t, _)| t == s::forget())
        .map(|(_, b)| b)
        .collect();
    found.sort_by(|x, y| x.y.total_cmp(&y.y));
    found
}

fn journal(data: &Path, records: &[JournalRecord]) {
    let dir = interrupted::recovery_dir(data);
    std::fs::create_dir_all(&dir).unwrap();
    let store = FileRecoveryDirectory::new(&dir);
    for r in records {
        Journal::new(&store).append(r).unwrap();
    }
}

#[test]
fn interrupted_saves_are_listed_finished_and_forgotten_as_on_the_phone() {
    let root = scratch("interrupted");
    let r = renderer();
    let music = root.join("music");
    std::fs::create_dir_all(&music).unwrap();
    let songs = tracks();
    // The first song is mid-replace with nothing left to finish it from; another file's patch
    // was cut off and the file is gone since.
    let here: PathBuf = music.join("s00.flac");
    std::fs::write(&here, b"half old, half new").unwrap();
    let mut replacing = JournalRecord::new("w1", &songs[0].id.0, JournalState::Replacing, 10, 10);
    replacing.path = Some(here.to_string_lossy().into_owned());
    let mut patched = JournalRecord::new("w2", "gone-key", JournalState::PatchPrepared, 10, 10);
    patched.path = Some(music.join("gone.flac").to_string_lossy().into_owned());
    journal(&root.join("data"), &[replacing, patched]);

    let (mut a, _) = App::boot(deps(&root));
    a.set_clock(super::smart_shots::stand_clock());
    a.x.scanned = Arc::from(songs.clone());
    let _ = a.update(Message::LibraryReady(
        a.scan_generation,
        Arc::new(Lib::build(Arc::from(songs.clone()))),
    ));
    a.size = Size::new(1280.0, 3200.0);
    let _ = a.update(Message::Go(Page::Settings));
    let _ = a.update(Message::X(X::Section(Section::Library)));
    settle(&mut a);

    // Both files, by the song's title and by the file's name; the one mid-replace is left out of
    // the library and cannot be forgotten before a Finish has tried it.
    let t = shown(&r, &a);
    let caption = s::interrupted_saves().to_uppercase();
    assert!(t.contains(&caption), "{t:?}");
    assert!(t.contains(&s::interrupted_saves_body(2)));
    let names: Vec<Option<String>> = a.interrupted_saves().into_iter().map(|x| x.label).collect();
    assert_eq!(
        names,
        [Some("gone.flac".into()), Some(songs[0].title.clone())]
    );
    assert!(t.iter().any(|x| x == s::interrupted_being_repaired()));
    // The gone file was looked at: it says so already.
    assert!(t.iter().any(|x| x == s::tag_missing()), "{t:?}");
    assert!(a.interrupted.repairing().contains(&songs[0].id.0));
    assert!(forget_on(&r, &a, &songs[0].title).is_empty());

    // Finish now: nothing to finish the first from, the second not there.
    let finished = interrupted::finish(
        &interrupted::recovery_dir(&root.join("data")),
        &[
            (songs[0].id.0.clone(), here.clone()),
            ("gone-key".into(), music.join("gone.flac")),
        ],
    );
    assert_eq!(
        finished,
        [
            (songs[0].id.0.clone(), Finished::Waiting),
            ("gone-key".to_string(), Finished::Missing),
        ]
    );
    assert_eq!(
        interrupted::finish_words(&finished),
        Some(s::tag_recovery_waiting(2))
    );
    let _ = a.update(Message::Interrupted(Is::Finished(Arc::new(finished))));
    settle(&mut a);
    let t = shown(&r, &a);
    assert!(t.iter().any(|x| x == s::tag_missing()), "{t:?}");
    // The file stayed exactly as it was.
    assert_eq!(std::fs::read(&here).unwrap(), b"half old, half new");

    // Now the first can be forgotten, after the question for a damaged file.
    let asked = forget_on(&r, &a, &songs[0].title);
    assert!(
        matches!(asked.as_slice(), [Message::Interrupted(Is::AskForget(_))]),
        "{asked:?}"
    );
    for m in asked {
        let _ = a.update(m);
    }
    assert!(matches!(a.x.dialog, Some(Dialog::ForgetSave(_))));
    let t = shown(&r, &a);
    assert!(t.iter().any(|x| x == s::interrupted_forget_title()));
    assert!(t.iter().any(|x| x == s::interrupted_forget_keep_body()));
    let _ = a.update(Message::Interrupted(Is::Forget));
    assert!(a.x.dialog.is_none());
    // Nothing whole was kept to put beside it: the file there is all there is, and it stays.
    let forgot = interrupted::forget(
        &interrupted::recovery_dir(&root.join("data")),
        &songs[0].id.0,
        Some(&here),
    );
    assert_eq!(forgot, interrupted::Forgot::Forgotten);
    assert_eq!(std::fs::read(&here).unwrap(), b"half old, half new");
    assert!(!music.join("s00 (original).flac").exists());
    let _ = a.update(Message::Interrupted(Is::Forgotten(
        songs[0].id.0.clone(),
        Arc::new(forgot),
    )));
    settle(&mut a);

    // Only the missing file waits; the song is back in the library. The missing file's patch may
    // have been cut off, and nothing can prove it whole while it is not there: still under repair.
    let t = shown(&r, &a);
    assert!(t.contains(&s::interrupted_saves_body(1)), "{t:?}");
    assert_eq!(
        a.interrupted.repairing(),
        ["gone-key".to_string()].into_iter().collect()
    );
    assert_eq!(a.interrupted.records.len(), 1);
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn a_save_of_a_file_whose_interrupted_save_cannot_be_finished_waits_for_it() {
    let root = scratch("save-after");
    let data = root.join("data");
    let file = root.join("a.flac");
    std::fs::write(&file, b"not a tagged file").unwrap();
    // Cut off before a byte was written, with nothing to undo it from: it cannot be finished, so
    // the new save waits for it, in the phone's words.
    let mut r = JournalRecord::new("w1", "a", JournalState::PatchPrepared, 17, 17);
    r.path = Some(file.to_string_lossy().into_owned());
    journal(&data, &[r]);
    let edits = lj_tags::tag_model::TagEdits {
        title: Some("New".into()),
        ..Default::default()
    };
    assert_eq!(
        crate::app::tagform::save(
            &interrupted::recovery_dir(&data),
            &file,
            "a",
            &edits,
            &lj_tags::TagSnapshot::new(lj_tags::TagFormat::Flac, "FLAC")
        ),
        crate::app::tagform::Saved::Failed(s::tag_recovery_pending().to_string())
    );
    let _ = std::fs::remove_dir_all(&root);
}
