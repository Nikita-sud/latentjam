// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The window keeps when each heart was given as the phone does (`launchFavoriteRecorder`,
//! SmartLogRecorder.kt:236-282): a heart given while the history is kept gets the time, one given
//! with it off gets none, one taken back loses it, and Clear listening history forgets them all.

use std::sync::Arc;

use lj_history::favorite_times::FavoriteTimes;
use lj_history::files::{names, LinesFile};

use super::sound_shots::{deps, scratch, tracks};
use crate::app::extra::X;
use crate::app::library::Lib;
use crate::app::{App, Message};

fn on_disk(a: &App) -> Vec<(String, i64)> {
    FavoriteTimes::new(LinesFile::new(a.deps.dirs.data.join(names::FAVORITE_TIMES)))
        .all()
        .iter()
        .map(|(id, at)| (id.as_str().to_owned(), *at))
        .collect()
}

#[test]
fn hearts_given_in_the_window_keep_their_time_while_the_history_is_kept() {
    let root = scratch("hearts");
    let songs = tracks();
    let (mut a, _) = App::boot(deps(&root));
    a.set_clock(super::smart_shots::stand_clock());
    let now = a.clock.now_ms();
    a.x.scanned = Arc::from(songs.clone());
    let _ = a.update(Message::LibraryReady(
        a.scan_generation,
        Arc::new(Lib::build(Arc::from(songs.clone()))),
    ));
    let core: Vec<String> = a.lib.core.iter().map(|t| t.id.0.clone()).collect();
    let at = |id: &str| core.iter().position(|c| c == id).unwrap();

    let _ = a.update(Message::X(X::Favorite(Arc::from([at(&songs[0].id.0)]))));
    assert_eq!(on_disk(&a), [(songs[0].id.0.clone(), now)]);

    // History off: the heart is kept, its time is not.
    a.settings.save_history = false;
    let _ = a.update(Message::X(X::Favorite(Arc::from([at(&songs[1].id.0)]))));
    assert!(a.x.stores.is_favorite(&songs[1].id.0));
    assert_eq!(on_disk(&a), [(songs[0].id.0.clone(), now)]);

    // A heart taken back loses its time whatever the switch says.
    let _ = a.update(Message::X(X::Favorite(Arc::from([at(&songs[0].id.0)]))));
    assert_eq!(on_disk(&a), []);

    a.settings.save_history = true;
    let _ = a.update(Message::X(X::Favorite(Arc::from([at(&songs[2].id.0)]))));
    assert_eq!(on_disk(&a), [(songs[2].id.0.clone(), now)]);
    let _ = a.update(Message::X(X::ClearHistory));
    assert_eq!(on_disk(&a), []);
    assert!(a.x.stores.is_favorite(&songs[2].id.0), "the hearts stay");
}
