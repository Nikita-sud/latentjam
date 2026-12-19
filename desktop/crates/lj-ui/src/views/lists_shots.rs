// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The listener's lists in the window when a file cannot be read or another writer changed it:
//! a heart given before the window has heard of a restore keeps the restored heart times, and an
//! export that leaves something out says how much.

use std::sync::Arc;

use lj_history::favorite_times::FavoriteTimes;
use lj_history::files::{names, LinesFile};

use super::sound_shots::{deps, scratch, tracks};
use crate::app::backup::Bk;
use crate::app::extra::X;
use crate::app::library::Lib;
use crate::app::m3u::M3;
use crate::app::{App, Message};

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
    let _ = a.update(Message::Backup(Bk::Exported(Ok(3))));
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
