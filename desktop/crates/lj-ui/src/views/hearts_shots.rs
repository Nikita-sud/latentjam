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
    answer_clear_history(&mut a);
    assert_eq!(on_disk(&a), []);
    assert!(a.x.stores.is_favorite(&songs[2].id.0), "the hearts stay");
}

/// Waits for the player's answer to the "Clear history" the window sent, and gives the window
/// the report that carries it, as the player's reports reach it.
pub(super) fn answer_clear_history(a: &mut App) {
    let state = player_answer(a);
    let _ = a.update(Message::Player(Box::new(state)));
}

/// Waits for the player's answer to the "Clear history" the window sent, and gives the state
/// that carries it without handing it to the window.
fn player_answer(a: &App) -> lj_player::PlayerState {
    let asked = a.x.clearing_history.expect("a clearing was asked for");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        let state = a.deps.player.state();
        if state.history_clearing.is_some_and(|c| c.request == asked) {
            return state;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the player never answered"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// Clear history refused by the player (the held listens' file can be neither removed nor
/// emptied): the window clears nothing of its own as if it had worked (the heart times, the
/// play counts, For You's memory and the statistics stay, the history being all still on disk)
/// and tells the listener; once the file is free, the clearing goes through.
#[test]
fn a_refused_clear_history_keeps_what_the_window_shows_and_says_so() {
    let root = scratch("hearts-clear-refused");
    let data = root.join("data");
    std::fs::create_dir_all(&data).unwrap();
    // A folder where the held listens' file goes: the player can neither remove nor empty it.
    let held = data.join(lj_player::history::HELD_LISTENS_FILE);
    std::fs::create_dir(&held).unwrap();
    // One listen in the log.
    lj_history::history::ListeningHistory::new(lj_history::files::FileHistoryStore::in_directory(
        &data,
    ))
    .record(lj_history::types::ListenEvent {
        track_id: lj_history::types::TrackId::new("s00"),
        started_at_ms: 1_000,
        played_ms: 200_000,
        track_duration_ms: Some(200_000),
        completed: true,
        ..Default::default()
    })
    .unwrap();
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
    let _ = a.update(Message::X(X::Favorite(Arc::from([at(&songs[1].id.0)]))));
    assert_eq!(on_disk(&a), [(songs[1].id.0.clone(), now)]);
    a.x.plays = Arc::new(crate::app::data::Plays::read(&data));
    assert_eq!(a.x.plays.events, 1);
    a.x.stats = Some(Err("shown".to_string()));
    let offer = ("shown".to_string(), "hero", 1);
    a.fy.reported_for_tests().insert(offer.clone());

    let _ = a.update(Message::X(X::ClearHistory));
    answer_clear_history(&mut a);
    assert_eq!(
        on_disk(&a),
        [(songs[1].id.0.clone(), now)],
        "the heart time stays"
    );
    assert_eq!(a.hearts.times.all().len(), 1, "and the window keeps it");
    assert_eq!(a.x.plays.events, 1, "the counts stay");
    assert!(a.x.stats.is_some(), "the statistics stay");
    assert!(
        a.fy.reported_for_tests().contains(&offer),
        "For You keeps its memory"
    );
    assert_eq!(
        crate::app::data::Plays::read(&data).events,
        1,
        "the log stays"
    );
    assert!(
        a.x.snack
            .as_ref()
            .is_some_and(|s| s.text.contains(crate::strings::history_clear_failed())),
        "{:?}",
        a.x.snack.as_ref().map(|s| &s.text)
    );
    assert_eq!(a.x.clearing_history, None);

    // The file is free again: the next clearing goes through, and the window follows it.
    std::fs::remove_dir(&held).unwrap();
    let _ = a.update(Message::X(X::ClearHistory));
    answer_clear_history(&mut a);
    assert_eq!(on_disk(&a), []);
    assert_eq!(a.x.plays.events, 0);
    assert!(a.x.stats.is_none());
    assert!(!a.fy.reported_for_tests().contains(&offer));
    assert_eq!(crate::app::data::Plays::read(&data).events, 0);
}

/// A favourites file that could not be read is not an empty list of hearts: nothing is diffed
/// against it, so no heart's time is dropped, and once it reads the hearts and times are there.
#[test]
fn favourites_that_could_not_be_read_drop_no_heart_time() {
    let root = scratch("hearts-unread");
    let data = root.join("data");
    let times = FavoriteTimes::new(LinesFile::new(data.join(names::FAVORITE_TIMES)));
    times.update(&[lj_history::types::TrackId::new("s01")], &[], 100);
    times.update(&[lj_history::types::TrackId::new("s02")], &[], 200);
    let times_before = std::fs::read(data.join(names::FAVORITE_TIMES)).unwrap();
    // A folder where the file is: its read fails (not "missing") on every system.
    let favorites = data.join(names::FAVORITES);
    std::fs::create_dir_all(&favorites).unwrap();
    let songs = tracks();
    let (mut a, _) = App::boot(deps(&root));
    a.set_clock(super::smart_shots::stand_clock());
    a.x.scanned = Arc::from(songs.clone());
    let _ = a.update(Message::LibraryReady(
        a.scan_generation,
        Arc::new(Lib::build(Arc::from(songs.clone()))),
    ));
    assert_eq!(
        std::fs::read(data.join(names::FAVORITE_TIMES)).unwrap(),
        times_before,
        "a heart time was dropped"
    );
    // The file reads again (the disk came back): the next look at the lists finds the hearts.
    std::fs::remove_dir(&favorites).unwrap();
    std::fs::write(&favorites, "s01\ns02").unwrap();
    a.x.stores.reload();
    let _ = a.update(Message::Nothing);
    assert!(a.x.stores.is_favorite("s01") && a.x.stores.is_favorite("s02"));
    assert_eq!(
        on_disk(&a),
        [("s01".to_owned(), 100), ("s02".to_owned(), 200)]
    );
}

/// The favourites could not be read when the window opened, then could (`recovered`: the file
/// reads again with its hearts; otherwise it is gone, kept aside, and the list starts empty).
/// The first heart given after that gets its time, as every later one does: the list it is
/// diffed against is the one read before it was given, not the one it is already in.
fn first_heart_after_unreadable_favourites(name: &str, recovered: bool) {
    let root = scratch(name);
    let data = root.join("data");
    let favorites = data.join(names::FAVORITES);
    std::fs::create_dir_all(&favorites).unwrap();
    let songs = tracks();
    let (mut a, _) = App::boot(deps(&root));
    a.set_clock(super::smart_shots::stand_clock());
    let now = a.clock.now_ms();
    a.x.scanned = Arc::from(songs.clone());
    let _ = a.update(Message::LibraryReady(
        a.scan_generation,
        Arc::new(Lib::build(Arc::from(songs.clone()))),
    ));
    assert!(!a.x.stores.favorites_known);
    let core: Vec<String> = a.lib.core.iter().map(|t| t.id.0.clone()).collect();
    let at = |id: &str| core.iter().position(|c| c == id).unwrap();

    std::fs::remove_dir(&favorites).unwrap();
    if recovered {
        std::fs::write(&favorites, "s01\n").unwrap();
    }
    let _ = a.update(Message::X(X::Favorite(Arc::from([at(&songs[2].id.0)]))));
    assert!(a.x.stores.favorites_known);
    assert!(a.x.stores.is_favorite(&songs[2].id.0));
    assert_eq!(on_disk(&a), [(songs[2].id.0.clone(), now)]);
    if recovered {
        assert!(a.x.stores.is_favorite("s01"));
    }
    // And the next one too.
    let _ = a.update(Message::X(X::Favorite(Arc::from([at(&songs[3].id.0)]))));
    assert_eq!(
        on_disk(&a),
        [(songs[2].id.0.clone(), now), (songs[3].id.0.clone(), now)]
    );
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn the_first_heart_after_the_favourites_read_again_gets_its_time() {
    first_heart_after_unreadable_favourites("hearts-recovered", true);
}

#[test]
fn the_first_heart_after_the_favourites_start_over_gets_its_time() {
    first_heart_after_unreadable_favourites("hearts-fresh", false);
}

/// The time a heart was given cannot be saved (a folder where its file is): the heart is kept,
/// and the listener is told once, not at every heart that follows.
#[test]
fn a_heart_whose_time_cannot_be_saved_is_kept_and_told_once() {
    let root = scratch("hearts-time-unsaved");
    let data = root.join("data");
    std::fs::create_dir_all(data.join(names::FAVORITE_TIMES)).unwrap();
    let songs = tracks();
    let (mut a, _) = App::boot(deps(&root));
    a.x.scanned = Arc::from(songs.clone());
    let _ = a.update(Message::LibraryReady(
        a.scan_generation,
        Arc::new(Lib::build(Arc::from(songs.clone()))),
    ));
    let core: Vec<String> = a.lib.core.iter().map(|t| t.id.0.clone()).collect();
    let at = |id: &str| core.iter().position(|c| c == id).unwrap();
    a.x.snack = None;
    let _ = a.update(Message::X(X::Favorite(Arc::from([at(&songs[0].id.0)]))));
    assert!(a.x.stores.is_favorite(&songs[0].id.0), "the heart is kept");
    let said =
        a.x.snack
            .as_ref()
            .map(|s| s.text.clone())
            .unwrap_or_default();
    assert!(
        said.ends_with(crate::strings::heart_time_failed()),
        "told: {said:?}"
    );
    a.x.snack = None;
    let _ = a.update(Message::X(X::Favorite(Arc::from([at(&songs[1].id.0)]))));
    assert!(a.x.stores.is_favorite(&songs[1].id.0));
    assert!(
        !a.x.snack
            .as_ref()
            .is_some_and(|s| s.text.contains(crate::strings::heart_time_failed())),
        "told again"
    );
    a.deps.player.shutdown();
}

/// One listen of `id` in the log of `data`.
fn one_listen(data: &std::path::Path, id: &str) {
    lj_history::history::ListeningHistory::new(lj_history::files::FileHistoryStore::in_directory(
        data,
    ))
    .record(lj_history::types::ListenEvent {
        track_id: lj_history::types::TrackId::new(id),
        started_at_ms: 1_000,
        played_ms: 200_000,
        track_duration_ms: Some(200_000),
        completed: true,
        ..Default::default()
    })
    .unwrap();
}

/// The heart times and For You's offers are emptied by the player with the log, before the
/// window hears the answer: a window that quits in between leaves neither next to the emptied
/// log. Once it hears it, it shows what the files now hold.
#[test]
fn clear_history_empties_the_heart_times_and_offers_before_the_window_hears_back() {
    let root = scratch("hearts-clear-player-side");
    let data = root.join("data");
    one_listen(&data, "s00");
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
    let at = core.iter().position(|c| *c == songs[1].id.0).unwrap();
    let _ = a.update(Message::X(X::Favorite(Arc::from([at]))));
    assert_eq!(on_disk(&a), [(songs[1].id.0.clone(), now)]);
    let offers = data.join(names::FORYOU_IMPRESSIONS);
    std::fs::write(&offers, "v1|733030|hero|20000").unwrap();

    let _ = a.update(Message::X(X::ClearHistory));
    let answer = player_answer(&a);
    assert_eq!(
        answer.history_clearing.map(|c| c.outcome),
        Some(lj_player::ClearOutcome::Cleared)
    );
    // The window has not heard the answer yet (it could have quit): the files are empty.
    assert_eq!(on_disk(&a), [], "the heart times outlived the log");
    assert_eq!(
        std::fs::read_to_string(&offers).unwrap(),
        "",
        "the offers did"
    );
    let _ = a.update(Message::Player(Box::new(answer)));
    assert!(a.hearts.times.all().is_empty());
    assert_eq!(a.x.plays.events, 0);
    assert!(a.x.stats.is_none());
    assert!(
        a.x.snack.is_none(),
        "{:?}",
        a.x.snack.as_ref().map(|s| &s.text)
    );
    assert!(a.x.stores.is_favorite(&songs[1].id.0), "the hearts stay");
}

/// The log is emptied but SMART's impression log cannot be (a folder stands where it is): the
/// window shows the history as cleared and tells the listener that some of it stays, instead of
/// saying nothing as if all were gone.
#[test]
fn a_partly_cleared_history_is_told() {
    let root = scratch("hearts-clear-partly");
    let data = root.join("data");
    one_listen(&data, "s00");
    let smart = data.join(names::SMART_IMPRESSIONS);
    let _ = std::fs::remove_file(&smart);
    std::fs::create_dir_all(smart.join("busy")).unwrap();
    let (mut a, _) = App::boot(deps(&root));
    a.x.plays = Arc::new(crate::app::data::Plays::read(&data));
    assert_eq!(a.x.plays.events, 1);
    let _ = a.update(Message::X(X::ClearHistory));
    answer_clear_history(&mut a);
    assert_eq!(
        a.deps.player.state().history_clearing.map(|c| c.outcome),
        Some(lj_player::ClearOutcome::Partly)
    );
    assert_eq!(
        crate::app::data::Plays::read(&data).events,
        0,
        "the log is emptied"
    );
    assert_eq!(a.x.plays.events, 0);
    assert!(
        a.x.snack
            .as_ref()
            .is_some_and(|s| s.text.contains(crate::strings::history_clear_partial())),
        "{:?}",
        a.x.snack.as_ref().map(|s| &s.text)
    );
    // The listener is told to try again: the button takes it, though no listen is left.
    assert!(a.can_clear_history(), "Clear cannot be pressed again");
    // Nor is it lost with the program: the next start sees what stayed.
    let left = || crate::app::data::Plays::read(&data);
    a.x.history_left = false;
    a.x.plays = Arc::new(left());
    assert!(a.can_clear_history(), "the next start has nothing to press");
    std::fs::remove_dir_all(&smart).unwrap();
    for name in lj_player::history::CLEARED_FILES {
        std::fs::write(data.join(name), "a line no version reads\n").unwrap();
        assert!(left().to_clear, "{name} is not seen");
        std::fs::remove_file(data.join(name)).unwrap();
        assert!(!left().to_clear);
    }
    std::fs::write(data.join(names::FAVORITE_TIMES), "s00\t5\n").unwrap();
    let _ = a.update(Message::X(X::ClearHistory));
    answer_clear_history(&mut a);
    assert!(!a.can_clear_history(), "nothing is left to clear");
    assert!(!left().to_clear, "a file stays with something in it");
}

/// Statistics whose reading began before a "Clear history" and that come after it are dropped,
/// and the open page reads them again.
#[test]
fn statistics_read_before_a_clear_history_are_not_shown_after_it() {
    let root = scratch("stats-stale");
    one_listen(&root.join("data"), "s00");
    let (mut a, _) = App::boot(deps(&root));
    let _ = a.update(Message::Go(crate::app::Page::Statistics));
    let before = a.x.stats_for;
    a.load_stats_now();
    let old = a.x.stats.clone().unwrap();
    let _ = a.update(Message::X(X::ClearHistory));
    answer_clear_history(&mut a);
    let _ = a.update(Message::X(X::StatsReady(before, old)));
    assert!(a.x.stats.is_none(), "the cleared history is shown again");
    // One number drops the old reading, the next one is the new reading's.
    assert_eq!(a.x.stats_for, before + 2, "the open page is read again");
}

/// A merge's Undo still on screen when the history is cleared: the heart times it moved are
/// cleared too, and undoing it brings none of them back.
#[test]
fn undoing_a_merge_after_a_clear_history_brings_no_heart_time_back() {
    use lj_history::types::TrackId;
    let root = scratch("clear-then-undo-merge");
    let data = root.join("data");
    one_listen(&data, "s00");
    let (mut a, _) = App::boot(deps(&root));
    let (copy, kept) = (TrackId::new("copy"), TrackId::new("kept"));
    a.hearts.times.update(std::slice::from_ref(&copy), &[], 100);
    let moved = a.hearts.times.move_times(&[copy], &kept).unwrap();
    let journal = lj_duplicates::merge::MergeJournal {
        heart_times: vec![moved],
        ..Default::default()
    };
    let _ = a.snack(
        "merged".into(),
        Some(crate::app::extra::Undo::Duplicates(
            crate::app::duplicates::Undone::Merge(Box::new(journal), None),
        )),
    );
    let _ = a.update(Message::X(X::ClearHistory));
    answer_clear_history(&mut a);
    let Some(crate::app::extra::Undo::Duplicates(crate::app::duplicates::Undone::Merge(j, _))) =
        a.x.snack.take().and_then(|s| s.undo)
    else {
        panic!("the Undo stays");
    };
    assert!(a.hearts.times.put_back(&j.heart_times[0]));
    assert_eq!(on_disk(&a), [], "a cleared heart time came back");
}

/// A play count read asked for before a later one (one from before a "Clear history") that
/// lands after it is dropped: the old counts never show over the newer ones.
#[test]
fn a_play_count_read_older_than_the_last_asked_is_dropped() {
    let root = scratch("plays-stale");
    let data = root.join("data");
    one_listen(&data, "s00");
    let (mut a, _) = App::boot(deps(&root));
    let old = Arc::new(crate::app::data::Plays::read(&data));
    assert_eq!(old.events, 1);
    a.x.plays = Arc::new(crate::app::data::Plays::default());
    let _ = a.load_plays();
    let stale = a.x.plays_asked;
    let _ = a.load_plays();
    let latest = a.x.plays_asked;
    let _ = a.update(Message::X(X::PlaysReady(stale, old.clone())));
    assert_eq!(a.x.plays.events, 0, "a stale read was shown");
    let _ = a.update(Message::X(X::PlaysReady(latest, old)));
    assert_eq!(a.x.plays.events, 1);
}

/// Only damaged copies of the history's files are left: the button takes them, the question says
/// they go, and after it nothing is left to clear. A copy of another file is not one of them.
#[test]
fn clear_history_can_be_pressed_for_damaged_copies_alone() {
    let root = scratch("hearts-clear-copies");
    let data = root.join("data");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("favorites.txt.bad"), "hearts").unwrap();
    std::fs::write(data.join("listening_history.log.bad.old"), "mine").unwrap();
    let (mut a, _) = App::boot(deps(&root));
    let read = |a: &mut App| a.x.plays = Arc::new(crate::app::data::Plays::read(&data));
    read(&mut a);
    assert!(!a.can_clear_history());
    for name in lj_player::history::CLEARED_FILES {
        for suffix in [".bad", ".bad.3"] {
            let copy = data.join(format!("{name}{suffix}"));
            std::fs::write(&copy, "damaged").unwrap();
            read(&mut a);
            assert!(a.can_clear_history(), "{} is not seen", copy.display());
            let _ = a.update(Message::X(X::ClearHistory));
            answer_clear_history(&mut a);
            assert!(!copy.exists());
            read(&mut a);
            assert!(!a.can_clear_history());
        }
    }
    assert!(data.join("favorites.txt.bad").exists());
    assert!(data.join("listening_history.log.bad.old").exists());
    a.deps.player.shutdown();
}

/// A clearing the last stop cut off, over a list written anew since: the start leaves that list,
/// and the window says once that something was kept; the button clears it too.
#[test]
fn a_file_an_interrupted_clearing_kept_is_told_once() {
    let root = scratch("hearts-clear-kept");
    let data = root.join("data");
    one_listen(&data, "s00");
    let times = data.join(names::FAVORITE_TIMES);
    std::fs::write(&times, "ft1|733030|5").unwrap();
    lj_backup::clearing::begin(&data).unwrap();
    lj_history::files::atomic_replace_text(&times, "ft1|733030|5\nft1|733031|9").unwrap();
    let (mut a, _) = App::boot(deps(&root));
    let told = |a: &App| {
        a.x.snack
            .as_ref()
            .is_some_and(|s| s.text.contains(crate::strings::history_clear_kept()))
    };
    assert!(told(&a));
    assert!(times.exists());
    assert_eq!(crate::app::data::Plays::read(&data).events, 0);
    assert!(a.can_clear_history());
    a.x.snack = None;
    let _ = a.update(Message::Nothing);
    assert!(!told(&a), "told again");
    let _ = a.update(Message::X(X::ClearHistory));
    answer_clear_history(&mut a);
    assert_eq!(std::fs::read(&times).unwrap_or_default(), b"");
    assert!(!data.join(lj_backup::clearing::MARKER_FILE).exists());
    a.deps.player.shutdown();
}

/// A clearing the last stop cut off and the start cannot finish (here because a restore cut off
/// too comes first, and cannot be finished): the window says so once, the button can be
/// pressed, and once a later write finishes it the window shows the history gone.
#[test]
fn a_clearing_the_start_could_not_finish_is_told_once_and_followed() {
    let root = scratch("hearts-clear-unfinished");
    let data = root.join("data");
    one_listen(&data, "s00");
    lj_backup::clearing::begin(&data).unwrap();
    // A restore's note no build reads: it comes before the clearing, and is left as it is.
    let restore = data.join(lj_backup::device::MANIFEST_FILE);
    std::fs::write(&restore, "of a later build").unwrap();
    let (mut a, _) = App::boot(deps(&root));
    a.x.plays = Arc::new(crate::app::data::Plays::read(&data));
    let told = |a: &App| {
        a.x.snack
            .as_ref()
            .is_some_and(|s| s.text.contains(crate::strings::history_clear_unfinished()))
    };
    assert!(told(&a));
    assert_eq!(a.x.plays.events, 1, "it is still there, and shown");
    assert!(a.can_clear_history());
    a.x.snack = None;
    let _ = a.update(Message::Nothing);
    assert!(!told(&a), "told again");

    std::fs::remove_file(&restore).unwrap();
    drop(lj_backup::device::lock_data());
    let _ = a.update(Message::Nothing);
    assert!(!told(&a));
    assert_eq!(a.x.plays.events, 0);
    assert_eq!(crate::app::data::Plays::read(&data).events, 0);
    assert!(!data.join(lj_backup::clearing::MARKER_FILE).exists());
    a.deps.player.shutdown();
}

/// Settings opened again with Privacy still chosen reads the count again: a listen since the last
/// look is there to clear, and to be asked about.
#[test]
fn settings_opened_again_on_privacy_reads_the_history_again() {
    use crate::app::extra::Section;
    use crate::app::Page;
    let root = scratch("privacy-again");
    let (mut a, _) = App::boot(deps(&root));
    let _ = a.update(Message::Go(Page::Settings));
    let _ = a.update(Message::X(X::Section(Section::Privacy)));
    let _ = a.update(Message::Go(Page::Tracks));
    let asked = a.x.plays_asked;
    let _ = a.update(Message::Go(Page::Settings));
    assert_eq!(a.x.section, Section::Privacy);
    assert_eq!(a.x.plays_asked, asked + 1, "the count is not read again");
    a.deps.player.shutdown();
    let _ = std::fs::remove_dir_all(&root);
}

/// A log that cannot be read is not an empty one: the last good count stays, and with none yet
/// "no history" is not said and switching the history off still asks what happens to it.
#[test]
fn an_unreadable_log_is_not_shown_as_an_empty_one() {
    use crate::app::extra::Dialog;
    let root = scratch("privacy-unreadable");
    let data = root.join("data");
    one_listen(&data, "s00");
    let (mut a, _) = App::boot(deps(&root));
    let read = |a: &mut App| {
        let _ = a.load_plays();
        let answer = Arc::new(crate::app::data::Plays::read(&data));
        let _ = a.update(Message::X(X::PlaysReady(a.x.plays_asked, answer)));
    };
    let log = data.join(names::LISTENING_HISTORY);
    let aside = root.join("aside");
    let break_log = || {
        std::fs::rename(&log, &aside).unwrap();
        std::fs::create_dir(&log).unwrap();
    };
    break_log();
    read(&mut a);
    let _ = a.update(Message::X(X::HistorySwitch(false)));
    assert!(
        matches!(a.x.dialog, Some(Dialog::HistoryOff)),
        "history nobody could read is not asked about"
    );
    let _ = a.update(Message::X(X::Cancel));

    std::fs::remove_dir(&log).unwrap();
    std::fs::rename(&aside, &log).unwrap();
    read(&mut a);
    assert_eq!(a.x.plays.events, 1);
    break_log();
    read(&mut a);
    assert_eq!(a.x.plays.events, 1, "the last good count is gone");
    assert_eq!(a.x.plays.count.get("s00"), Some(&1));
    a.deps.player.shutdown();
    let _ = std::fs::remove_dir_all(&root);
}
