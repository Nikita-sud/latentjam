// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! A page left open: For You, Statistics, the automatic playlists and Settings show what is true
//! when the listener comes back to the window, and what the history says while they look.

use std::path::Path;
use std::sync::Arc;

use lj_history::ListenEvent;
use lj_library::AutoPlaylistKind;
use lj_platform::LocalZone;

use super::library_shots::window;
use super::sound_shots::{deps, scratch, tracks};
use super::transfer_shots::finish;
use crate::app::clock::Clock;
use crate::app::extra::{PlRef, Section, X};
use crate::app::library::Lib;
use crate::app::{App, Message, Page};
use crate::settings::Settings;
use crate::ui::selection::Mods;

const HOUR: i64 = 3_600_000;

fn away_and_back(a: &mut App) -> Vec<Message> {
    let _ = a.update(Message::Focus(false));
    finish(a.update(Message::Focus(true)))
}

/// Gives the window what its own tasks answered.
fn take(a: &mut App, answers: Vec<Message>) {
    for m in answers {
        let _ = a.update(m);
    }
}

fn send(a: &mut App, m: Message) {
    let answers = finish(a.update(m));
    take(a, answers);
}

/// A listen of song `id`, `ago` before the window's time, into the player's own log.
fn listen(a: &App, id: &str, ago: i64) {
    let history = a.deps.player.shared_history().expect("the player's log");
    let at = a.clock.now_ms() - ago;
    history
        .record(ListenEvent::new(
            id,
            at,
            180_000,
            Some(200_000),
            true,
            false,
        ))
        .expect("recorded");
}

fn later(a: &mut App, ms: i64) {
    let clock = Clock::pinned(a.clock.now_ms() + ms, a.clock.zone());
    a.set_clock(clock);
}

fn moscow() -> LocalZone {
    LocalZone::from_posix_rule("EET-2EEST,M3.5.0/3,M10.5.0/4").expect("a rule")
}

fn statistics(a: &App) -> &crate::app::stats::StatsData {
    a.x.stats
        .as_ref()
        .expect("read")
        .as_ref()
        .expect("read well")
}

#[test]
fn for_you_is_built_again_on_coming_back_only_when_the_day_or_the_history_moved() {
    let root = scratch("return-foryou");
    let mut a = window(&root, tracks());
    let _ = a.update(Message::Go(Page::ForYou));
    a.foryou_build_now();
    assert!(!a.fy.shown.as_ref().unwrap().page.is_empty());
    let back = |a: &mut App| {
        let _ = a.update(Message::Focus(false));
        let _ = a.update(Message::Focus(true));
        let builds = a.foryou_building();
        if builds {
            a.foryou_build_now();
        }
        builds
    };
    assert!(!back(&mut a), "nothing changed");
    // Read all along: the page does not regroup under the reader.
    later(&mut a, 24 * HOUR);
    let _ = a.update(Message::Nothing);
    assert!(!a.foryou_building());
    assert!(back(&mut a), "a new day");
    assert!(!back(&mut a));
    later(&mut a, 6 * HOUR);
    assert!(back(&mut a), "a new part of the day");
    listen(&a, "s03", HOUR);
    assert!(back(&mut a), "a listen");
    assert!(!back(&mut a));
    let elsewhere = Clock::pinned(a.clock.now_ms(), moscow());
    a.set_clock(elsewhere);
    assert!(back(&mut a), "another zone");
    assert!(!back(&mut a));

    // On screen again without the keyboard changing hands (macOS: uncovered).
    later(&mut a, 24 * HOUR);
    let _ = a.update(Message::Returned);
    assert!(a.foryou_building());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn statistics_left_open_follow_the_history_and_the_day() {
    let root = scratch("return-stats");
    let mut a = window(&root, tracks());
    listen(&a, "s00", HOUR);
    send(&mut a, Message::Go(Page::Statistics));
    assert_eq!(statistics(&a).overview.plays, 1);
    a.list.scroll = 300.0;
    a.x.stats_bar = Some(statistics(&a).today);

    listen(&a, "s01", HOUR / 2);
    let answers = finish(a.update(Message::HistoryChanged));
    assert_eq!(statistics(&a).overview.plays, 1, "the page stays meanwhile");
    take(&mut a, answers);
    assert_eq!(statistics(&a).overview.plays, 2);
    assert_eq!(a.list.scroll, 300.0);
    assert!(a.x.stats_bar.is_some());

    // Back to the window: read again only for a new day or another zone.
    let (day, read) = (statistics(&a).today, a.x.stats_for);
    let answers = away_and_back(&mut a);
    take(&mut a, answers);
    assert_eq!(a.x.stats_for, read, "nothing changed");
    later(&mut a, 24 * HOUR);
    let answers = away_and_back(&mut a);
    take(&mut a, answers);
    assert_eq!(statistics(&a).today, day + 1);
    let read = a.x.stats_for;
    let elsewhere = Clock::pinned(a.clock.now_ms(), moscow());
    a.set_clock(elsewhere);
    let answers = away_and_back(&mut a);
    take(&mut a, answers);
    assert_eq!(a.x.stats_for, read + 1);

    // Out of sight nothing is read; on screen again, what was missed is.
    let shown = a.x.window_shown.clone();
    shown.store(false, std::sync::atomic::Ordering::Relaxed);
    listen(&a, "s02", HOUR);
    send(&mut a, Message::HistoryChanged);
    assert_eq!(a.x.stats_for, read + 1);
    shown.store(true, std::sync::atomic::Ordering::Relaxed);
    send(&mut a, Message::Returned);
    assert_eq!(statistics(&a).overview.plays, 3);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn statistics_as_the_opening_page_are_read_and_follow_the_library() {
    let root = scratch("return-stats-opening");
    let data = root.join("data");
    std::fs::create_dir_all(&data).unwrap();
    Settings {
        start_page: "statistics".into(),
        ..Settings::default()
    }
    .save(&data);
    let (mut a, _) = App::boot(deps(&root));
    assert_eq!(a.page, Page::Statistics);
    assert_eq!(a.x.stats_for, 1, "read at the start");
    a.set_clock(super::smart_shots::stand_clock());
    listen(&a, "s00", HOUR);
    let lib = Arc::new(Lib::build(Arc::from(tracks())));
    let ready = Message::LibraryReady(a.scan_generation, lib);
    send(&mut a, ready);
    assert_eq!(statistics(&a).overview.plays, 1);
    let _ = std::fs::remove_dir_all(&root);
}

fn ids(a: &App) -> Vec<String> {
    a.ids(&a.page_songs())
}

#[test]
fn an_automatic_playlist_follows_the_history_and_is_read_on_the_way_back() {
    let root = scratch("return-auto");
    let mut a = window(&root, tracks());
    for (id, ago) in [("s00", 3), ("s01", 4), ("s02", 5)] {
        listen(&a, id, ago * HOUR);
    }
    let recent = Page::Playlist(PlRef::Auto(AutoPlaylistKind::RecentlyPlayed));
    send(&mut a, Message::Go(recent.clone()));
    assert_eq!(ids(&a), ["s00", "s01", "s02"]);
    let press = crate::app::RowEvent::Press(1, Mods::default());
    let _ = a.update(Message::Row(press));
    let _ = a.update(Message::Row(crate::app::RowEvent::Context(
        1,
        iced::Point::ORIGIN,
    )));
    a.list.scroll = 40.0;

    listen(&a, "s03", 2 * HOUR);
    let answers = finish(a.update(Message::HistoryChanged));
    assert_eq!(ids(&a), ["s00", "s01", "s02"], "the page stays meanwhile");
    take(&mut a, answers);
    assert_eq!(ids(&a), ["s03", "s00", "s01", "s02"]);
    assert_eq!(a.list.sel.cursor(), Some(2), "the same song is selected");
    assert!(a.menu.is_some(), "its menu stays open");
    assert_eq!(a.list.scroll, 40.0);

    // Another page meanwhile: nothing of the history is read for it.
    let _ = a.update(Message::CloseMenu);
    let album = a.lib.album_key(0).unwrap();
    send(&mut a, Message::Go(Page::Album(album)));
    listen(&a, "s04", HOUR);
    let asked = a.x.plays_asked;
    send(&mut a, Message::HistoryChanged);
    assert_eq!(a.x.plays_asked, asked);
    send(&mut a, Message::Back);
    assert_eq!(a.page, recent);
    assert_eq!(ids(&a), ["s04", "s03", "s00", "s01", "s02"]);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn privacy_counts_a_listen_recorded_while_it_is_open() {
    let root: &Path = &scratch("return-privacy");
    let mut a = window(root, tracks());
    let _ = a.update(Message::Go(Page::Settings));
    send(&mut a, Message::X(X::Section(Section::Privacy)));
    assert_eq!(a.x.plays.events, 0);
    listen(&a, "s00", HOUR);
    send(&mut a, Message::HistoryChanged);
    assert_eq!(a.x.plays.events, 1);
    let _ = std::fs::remove_dir_all(root);
}

/// Information counts a listen made since the window last read the history.
#[test]
fn information_counts_the_listens_there_are_now() {
    use crate::app::extra::Dialog;
    use crate::strings as s;
    let root = scratch("return-info");
    let mut a = window(&root, tracks());
    send(&mut a, Message::Go(Page::Tracks));
    let id = a.lib.core[0].id.0.clone();
    listen(&a, &id, HOUR);
    send(&mut a, Message::X(X::Info(0)));
    let Some(Dialog::Info(info)) = &a.x.dialog else {
        panic!("no Information");
    };
    let plays = info.rows.iter().find(|(name, _)| *name == s::info_plays());
    assert_eq!(plays.map(|(_, n)| n.as_str()), Some("1"));
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

/// With the window closed the player's reports do not reach it: the menu bar's Favorite is for
/// the song that plays now, not for the one that played then nor for a selection out of sight.
#[test]
fn a_menu_command_with_the_window_closed_is_for_the_song_that_plays_now() {
    use crate::app::keys::Action;
    use lj_player::Command;
    let root = scratch("return-menu");
    let mut a = window(&root, tracks());
    send(&mut a, Message::Go(Page::Tracks));
    let songs: Vec<_> = (a.lib.core.iter().take(3))
        .map(lj_player::TrackDescriptor::from)
        .collect();
    let ids: Vec<String> = songs.iter().map(|t| t.id.0.clone()).collect();
    a.ps.track = Some(songs[0].clone());
    a.list.sel.click(2, Mods::default());
    a.x.window_shown
        .store(false, std::sync::atomic::Ordering::Relaxed);
    a.deps.player.send(Command::PlayTracks {
        tracks: vec![songs[1].clone()],
        index: 0,
    });
    crate::test_wait::wait_until("the song", crate::test_wait::SLOW_MACHINE, || {
        (a.deps.player.state().track).is_some_and(|t| t.id.0 == ids[1])
    });
    let _ = a.update(Message::MenuAction(Action::Favorite));
    let hearts: Vec<bool> = ids.iter().map(|t| a.x.stores.is_favorite(t)).collect();
    assert_eq!(hearts, [false, true, false]);
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

/// The volume brought to nothing by its line, the wheel, the keys or the system's panel comes back
/// to where it rested before, not to a level of long ago.
#[test]
fn a_volume_brought_to_nothing_comes_back_quietly() {
    use crate::app::keys::Action;
    let root = scratch("return-volume");
    let mut a = window(&root, tracks());
    a.set_clock(Clock::pinned(a.clock.now_ms(), a.clock.zone()));
    let near = |a: &App, v: f32| assert!((a.ps.volume - v).abs() < 1e-4, "{}", a.ps.volume);
    let key = |d: f32| Message::MenuAction(Action::Volume(d));
    let outside = |v: f32| Message::Outside(crate::Outside::Volume(v));
    a.ps.volume = 0.1;
    for _ in 0..3 {
        let _ = a.update(key(-0.05));
    }
    near(&a, 0.0);
    let _ = a.update(key(0.05));
    near(&a, 0.05);
    // A drag passes every level on its way: Unmute is for the one it began at.
    a.ps.volume = 0.3;
    later(&mut a, 2_000);
    for v in [0.2, 0.1, 0.01, 0.0] {
        let _ = a.update(Message::Volume(v));
        later(&mut a, 100);
    }
    let _ = a.update(Message::Mute);
    near(&a, 0.3);
    // By Mute: up from the level before it.
    let _ = a.update(Message::Mute);
    let _ = a.update(key(0.05));
    near(&a, 0.35);
    // From the system's panel, long after a Mute.
    later(&mut a, 2_000);
    let _ = a.update(outside(0.0));
    let _ = a.update(Message::Mute);
    near(&a, 0.35);
    let _ = a.update(outside(0.0));
    let _ = a.update(key(0.05));
    near(&a, 0.05);
    // The wheel, then a drag from where it left the volume.
    a.ps.volume = 1.0;
    later(&mut a, 2_000);
    let _ = a.update(Message::Volume(0.2));
    later(&mut a, 2_000);
    let _ = a.update(Message::Volume(0.1));
    let _ = a.update(Message::Volume(0.0));
    let _ = a.update(Message::Mute);
    near(&a, 0.2);
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

/// The Favorites card follows a playlist whose songs all get a heart.
#[test]
fn the_favorites_card_follows_a_playlist_added_whole() {
    let root = scratch("return-hearts");
    let mut a = window(&root, tracks());
    let ids: Vec<String> = (a.lib.core.iter().take(2))
        .map(|t| t.id.0.clone())
        .collect();
    let id =
        a.x.stores
            .create_playlist("Two", &ids)
            .expect("a playlist")
            .id;
    send(&mut a, Message::Go(Page::Playlists));
    send(&mut a, Message::X(X::AddAllFavorites(id)));
    let card = a.auto(AutoPlaylistKind::Favorites).expect("the card");
    assert_eq!(card.tracks.len(), 2);
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

/// A heart given while For You is read leaves the page as it is; a new playlist does not.
#[test]
fn a_heart_does_not_lay_for_you_out_anew() {
    let root = scratch("return-foryou-heart");
    let mut a = window(&root, tracks());
    send(&mut a, Message::Go(Page::ForYou));
    a.foryou_build_now();
    let _ = a.update(Message::X(X::Favorite(Arc::from([0]))));
    assert!(!a.foryou_building(), "for a heart");
    a.x.stores.create_playlist("New", &[]).expect("a playlist");
    let _ = a.update(Message::Focus(true));
    assert!(a.foryou_building(), "for a playlist");
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

/// What went wrong while the window was closed is told when it is back, not to nobody.
#[test]
fn a_player_error_waits_for_the_window() {
    let root = scratch("return-error");
    let mut a = window(&root, tracks());
    let shown = a.x.window_shown.clone();
    let mut failed = a.ps.clone();
    failed.last_error = Some(lj_player::DEVICE_ERROR.to_string());
    for on in [false, true] {
        shown.store(on, std::sync::atomic::Ordering::Relaxed);
        let _ = a.update(Message::Player(Box::new(failed.clone())));
        assert_eq!(a.x.snack.is_some(), on);
    }
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}
