// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The end of the program while the window works on music files, over real files in a scratch
//! folder: the file at hand is finished, no other is begun, and the next start says what was not
//! done. Nothing plays.

#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use super::delete::{Ask, Target};
use super::delete_tests::{finish, scratch, window};
use super::extra::{BulkScope, Dialog, X};
use super::tagform::{self, BulkForm, Field};
use super::{interrupted, App, Message};
use crate::i18n::{fmt, tmpl};
use crate::settings::Settings;
use crate::strings as s;

fn songs(root: &Path) -> Vec<PathBuf> {
    (0..3)
        .map(|i| {
            let p = root.join(format!("music/{i}.mp3"));
            std::fs::write(
                &p,
                super::tag_e2e::mp3(&format!("Song {i}"), "Artist", "Old"),
            )
            .unwrap();
            p
        })
        .collect()
}

fn album(p: &Path) -> String {
    tagform::read(p).unwrap().album.unwrap()
}

/// What the next start over the same folders says at once.
fn next_start_says(a: App, root: &Path) -> Option<String> {
    a.deps.player.shutdown();
    drop(a);
    let (next, _) = window(root, &[], &[]);
    let said = next.x.snack.as_ref().map(|s| s.text.clone());
    next.deps.player.shutdown();
    said
}

#[test]
fn ending_in_a_bulk_save_finishes_the_file_at_hand_and_the_next_start_says_the_rest() {
    let root = scratch("exit-bulk");
    let files = songs(&root);
    let (mut a, _) = window(&root, &[], &[]);
    let mut form = BulkForm::new(
        files
            .iter()
            .map(|p| {
                (
                    p.clone(),
                    p.display().to_string(),
                    tagform::read(p).unwrap(),
                )
            })
            .collect(),
    );
    form.field_mut(Field::Album).unwrap().value = "New".into();
    a.x.dialog = Some(Dialog::Bulk {
        count: 3,
        scope: BulkScope::Tracks,
        form: Some(Box::new(form)),
        error: None,
        saving: false,
        discard: false,
        reading: Arc::default(),
    });
    // The first file's save waits for this lock: the program ends while it is at that file.
    let held = interrupted::store();
    let save = a.update(Message::X(X::Submit));
    let task = std::thread::spawn(move || finish(save));
    a.deps.writing.wait_for_a_file();
    a.deps.writing.end();
    assert!(a.deps.writing.busy());
    drop(held);
    a.deps.writing.wait();
    let after: Vec<String> = files.iter().map(|p| album(p)).collect();
    task.join().unwrap();
    assert_eq!(after, ["New", "Old", "Old"]);
    assert_eq!(next_start_says(a, &root), Some(s::bulk_result(1, 3)));
    let (again, _) = window(&root, &[], &[]);
    assert!(again.x.snack.is_none(), "said once");
}

#[test]
fn ending_in_a_finish_leaves_the_files_not_come_to_waiting() {
    let root = scratch("exit-finish");
    let files: Vec<(String, PathBuf)> = songs(&root)
        .into_iter()
        .map(|p| (p.display().to_string(), p))
        .collect();
    let asked = AtomicUsize::new(0);
    let done = interrupted::finish_until(&root.join("data/tag-recovery"), &files, &|| {
        asked.fetch_add(1, Ordering::SeqCst) > 0
    });
    let ends: Vec<interrupted::Finished> = done.iter().map(|d| d.1).collect();
    use interrupted::Finished::{Unchanged, Waiting};
    assert_eq!(ends, [Unchanged, Waiting, Waiting]);
}

#[test]
fn ending_in_a_delete_moves_no_further_file_to_the_trash() {
    let root = scratch("exit-delete");
    let files = songs(&root);
    let (mut a, _) = window(&root, &[], &[]);
    // The program ends while the first file is on its way.
    let writing = a.deps.writing.clone();
    let real = Arc::clone(&a.x.delete.trash);
    a.x.delete.trash = Arc::new(move |p: &Path| {
        writing.end();
        real(p)
    });
    let targets = files
        .iter()
        .map(|p| Target {
            id: p.display().to_string(),
            path: p.clone(),
        })
        .collect();
    let task = a.confirm_delete(Ask {
        targets,
        title: None,
    });
    a.deps.writing.wait();
    finish(task);
    let there: Vec<bool> = files.iter().map(|p| p.exists()).collect();
    assert_eq!(there, [false, true, true]);
    assert_eq!(
        next_start_says(a, &root),
        Some(fmt(
            tmpl::track_delete_summary(),
            &[&1usize, &0usize, &2usize, &0usize]
        ))
    );
}

#[test]
fn artist_variety_is_on_disk_without_waiting_for_smart() {
    let root = scratch("exit-variety");
    let (mut a, _) = window(&root, &[], &[]);
    let _ = a.update(Message::X(X::ArtistVariety(4)));
    let data = root.join("data");
    assert!(Settings::wait_saved(&data));
    assert_eq!(Settings::load(&data).artist_variety, 4);
}
