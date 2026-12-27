// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The listener's lists in the window when a file cannot be read or another writer changed it:
//! a heart given before the window has heard of a restore keeps the restored heart times, hidden
//! tracks that cannot be read are said and read again at the next natural moment, and an export
//! that leaves something out says how much.

use std::sync::Arc;

use lj_history::favorite_times::FavoriteTimes;
use lj_history::files::{names, LinesFile};

use super::sound_shots::{deps, scratch, tracks};
use crate::app::backup::Bk;
use crate::app::extra::X;
use crate::app::library::Lib;
use crate::app::m3u::M3;
use crate::app::{App, Message};
use crate::strings as s;

fn on_disk(a: &App) -> Vec<(String, i64)> {
    FavoriteTimes::new(LinesFile::new(a.deps.dirs.data.join(names::FAVORITE_TIMES)))
        .all()
        .iter()
        .map(|(id, at)| (id.as_str().to_owned(), *at))
        .collect()
}

fn booted(root: &std::path::Path) -> App {
    let songs = tracks();
    let (mut a, _) = App::boot(deps(root));
    a.set_clock(super::smart_shots::stand_clock());
    a.x.scanned = Arc::from(songs.clone());
    let _ = a.update(Message::LibraryReady(
        a.scan_generation,
        Arc::new(Lib::build(Arc::from(songs))),
    ));
    a
}

fn hex(text: &str) -> String {
    text.bytes().map(|b| format!("{b:02x}")).collect()
}

#[test]
fn a_heart_given_before_the_window_hears_of_a_restore_keeps_the_restored_heart_times() {
    let root = scratch("lists-restored-times");
    let mut a = booted(&root);
    let now = a.clock.now_ms();
    let ids: Vec<String> = a.lib.core.iter().map(|t| t.id.0.clone()).collect();
    let _ = a.update(Message::X(X::Favorite(Arc::from([0]))));
    assert_eq!(on_disk(&a), [(ids[0].clone(), now)]);

    // A restore commits from its worker: the hearts and their times of the backup.
    let data = a.deps.dirs.data.clone();
    let read = lj_backup::device::read_files(&data).unwrap();
    let times = format!("ft1|{}|5\nft1|{}|3\nft9|later", hex(&ids[1]), hex(&ids[0]));
    lj_backup::device::commit(
        &data,
        &read,
        &[
            (
                names::FAVORITES,
                format!("{}\n{}", ids[1], ids[0]).into_bytes(),
            ),
            (names::FAVORITE_TIMES, times.into_bytes()),
        ],
        &mut |x, y| std::fs::rename(x, y),
    )
    .unwrap();
    // A heart given before the window has the restore's message: the times are read again
    // first, so the restored ones stay and only the new heart gets a time.
    let _ = a.update(Message::X(X::Favorite(Arc::from([2]))));
    assert_eq!(
        a.x.stores.favorite_list,
        [ids[2].clone(), ids[1].clone(), ids[0].clone()]
    );
    assert_eq!(
        on_disk(&a),
        [
            (ids[1].clone(), 5),
            (ids[0].clone(), 3),
            (ids[2].clone(), now)
        ]
    );
    let text = std::fs::read_to_string(data.join(names::FAVORITE_TIMES)).unwrap();
    assert!(text.ends_with("ft9|later"), "{text}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn hidden_tracks_that_cannot_be_read_are_said_once_and_read_again_when_the_window_comes_back() {
    let root = scratch("lists-hidden-unread");
    let hidden = root
        .join("data")
        .join(lj_library::hidden_tracks::HIDDEN_TRACKS_FILE_NAME);
    // A folder where the file is: its read fails (not "missing") on every system.
    std::fs::create_dir_all(&hidden).unwrap();
    let mut a = booted(&root);
    assert!(!a.x.stores.hidden_known);
    a.x.snack = None;
    let _ = a.rebuild_library();
    let _ = a.update(Message::Nothing);
    assert_eq!(
        a.x.snack.as_ref().map(|s| s.text.as_str()),
        Some(s::hidden_unreadable())
    );
    // Said once, not at every rebuild.
    a.x.snack = None;
    let _ = a.rebuild_library();
    let _ = a.update(Message::Nothing);
    assert!(a.x.snack.is_none());
    // Coming back to the window with the file readable again reads it and rebuilds.
    std::fs::remove_dir(&hidden).unwrap();
    let first = a.lib.core[0].id.0.clone();
    std::fs::write(&hidden, &first).unwrap();
    let _ = a.update(Message::Focus(false));
    let _ = a.update(Message::Focus(true));
    assert!(a.x.stores.hidden_known);
    assert!(a.x.stores.hidden_set.contains(&first));
    assert!(!a.x.hidden_unread_said);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn exclusions_that_cannot_be_read_are_said_once_and_read_again_when_the_window_comes_back() {
    let root = scratch("lists-exclusions-unread");
    let file = root.join("data").join(names::SMART_EXCLUSIONS);
    std::fs::create_dir_all(&file).unwrap();
    let mut a = booted(&root);
    a.settings.smart_enabled = true;
    a.x.snack = None;
    let _ = a.rebuild_library();
    let _ = a.update(Message::Nothing);
    let told = |a: &App| a.x.snack.as_ref().map(|s| s.text.clone());
    assert_eq!(told(&a).as_deref(), Some(s::exclusions_unreadable()));
    a.x.snack = None;
    let _ = a.rebuild_library();
    let _ = a.update(Message::Nothing);
    assert_eq!(told(&a), None, "said once");
    // Readable again: another program's folder gone, the file back.
    std::fs::remove_dir(&file).unwrap();
    let song = a.lib.core[0].id.0.clone();
    let mine = lj_history::smart_exclusions::SmartExclusions::new(LinesFile::new(file));
    mine.exclude_track(&lj_history::TrackId::new(&song))
        .unwrap();
    assert!(!a.x.stores.track_excluded(&song));
    let _ = a.update(Message::Focus(false));
    let _ = a.update(Message::Focus(true));
    assert!(a.x.stores.track_excluded(&song));
    let _ = a.rebuild_library();
    let _ = a.update(Message::Nothing);
    assert_eq!(told(&a), None);
    let _ = std::fs::remove_dir_all(&root);
}

/// A file whose tag save stopped while its bytes were replaced is out of SMART's library as it is
/// out of the window's. SMART names the excluded artists that hide a song only for the songs it is
/// not told are hidden: that is how its hidden set is seen here.
#[test]
fn smart_is_not_given_a_file_whose_tag_save_stopped_half_way() {
    use crate::app::interrupted::{self, Is};
    use crate::test_wait::{wait_until, SLOW_MACHINE};
    use lj_tags::write::{FileRecoveryDirectory, Journal, JournalRecord, JournalState};
    let root = scratch("lists-half-saved");
    let mut a = booted(&root);
    // Two songs of one artist, who is excluded.
    let (torn, whole) = ("s00", "s05");
    let _ = a.rebuild_library();
    let song = *a.lib.by_id.get(torn).unwrap();
    let _ = a.update(Message::X(X::ExcludeArtist(song)));
    let hides = |a: &App, id: &str| !a.deps.smart.artists_hiding(id).is_empty();
    wait_until("SMART has both songs", SLOW_MACHINE, || {
        hides(&a, torn) && hides(&a, whole)
    });

    let file = root.join("s00.flac");
    std::fs::write(&file, b"half old, half new").unwrap();
    let mut record = JournalRecord::new("w1", torn, JournalState::Replacing, 10, 10);
    record.path = Some(file.to_string_lossy().into_owned());
    let dir = interrupted::recovery_dir(&a.deps.dirs.data);
    std::fs::create_dir_all(&dir).unwrap();
    let store = FileRecoveryDirectory::new(&dir);
    Journal::new(&store).append(&record).unwrap();
    let read = interrupted::read(&dir, true, &std::collections::HashMap::new());
    let _ = a.update(Message::Interrupted(Is::Read(Arc::new(read))));
    assert!(a.interrupted.repairing().contains(torn));
    let _ = a.rebuild_library();
    wait_until("SMART leaves the song out", SLOW_MACHINE, || {
        !hides(&a, torn)
    });
    assert!(hides(&a, whole));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn excluded_artists_go_by_the_alphabet() {
    use crate::app::extra::Section;
    use crate::app::Page;
    let root = scratch("lists-excluded-artists");
    let r = super::sound_shots::renderer();
    let mut a = booted(&root);
    let names = ["Zebra", "apple", "Élan"].map(String::from);
    a.x.stores.set_artists_excluded(&names, true).unwrap();
    a.size = iced::Size::new(1280.0, 9000.0);
    let _ = a.update(Message::Go(Page::Settings));
    let _ = a.update(Message::X(X::Section(Section::Smart)));
    let mut shown: Vec<(f32, String)> = super::sound_shots::texts(&r, &a)
        .into_iter()
        .filter(|(t, _)| names.contains(t))
        .map(|(t, at)| (at.y, t))
        .collect();
    shown.sort_by(|x, y| x.0.total_cmp(&y.0));
    let shown: Vec<&str> = shown.iter().map(|(_, t)| t.as_str()).collect();
    assert_eq!(shown, ["apple", "Élan", "Zebra"]);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn an_export_that_leaves_something_out_says_how_much() {
    let root = scratch("lists-left-out");
    let mut a = booted(&root);
    let _ = a.update(Message::M3u(M3::Exported(Ok(("Mix.m3u8".into(), 0)))));
    assert_eq!(
        a.x.snack.as_ref().map(|s| s.text.as_str()),
        Some("Playlist saved as Mix.m3u8")
    );
    let _ = a.update(Message::M3u(M3::Exported(Ok(("Mix.m3u8".into(), 1)))));
    assert_eq!(
        a.x.snack.as_ref().map(|s| s.text.as_str()),
        Some(
            "Playlist saved as Mix.m3u8. 1 of its tracks isn't on this computer and was left out."
        )
    );
    a.backup.busy = true;
    let _ = a.update(Message::Backup(Bk::Exported(Ok((3, None)))));
    assert!(!a.backup.busy);
    assert_eq!(
        a.x.snack.as_ref().map(|s| s.text.as_str()),
        Some(
            "Backup exported. 3 lines of the listening history, the playlists or the heart times \
             didn't fit in it and were left out; they stay on this computer."
        )
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// Removing a song is the first time the library is built with SMART on and its exclusions
/// unread: the listener is told of both, and the removal keeps its Undo.
#[test]
fn unread_exclusions_are_told_along_with_a_removed_song() {
    let root = scratch("lists-exclusions-unread-song");
    std::fs::create_dir_all(root.join("data").join(names::SMART_EXCLUSIONS)).unwrap();
    let mut a = booted(&root);
    assert!(!a.x.stores.exclusions_known);
    let _ = a.update(Message::X(X::Hide(Arc::from([0]))));
    let snack = a.x.snack.as_ref().expect("a line");
    for words in [s::hidden(1), s::exclusions_unreadable().to_string()] {
        assert!(snack.text.lines().any(|l| l == words), "{}", snack.text);
    }
    assert!(snack.undo.is_some());
    let _ = std::fs::remove_dir_all(&root);
}
