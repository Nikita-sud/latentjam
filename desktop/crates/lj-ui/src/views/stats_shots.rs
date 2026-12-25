// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The Statistics page over a long log, driven without a screen.

use super::sound_shots::{click, deps, renderer, scratch, texts, tracks};
use crate::app::extra::X;
use crate::app::library::Lib;
use crate::app::stats::{chart, Period};
use crate::app::{App, Message, Page};
use crate::strings as s;
use iced::{Point, Size};
use lj_history::insights::{TrackPlays, TrackSequence};
use lj_history::types::{ListenEvent, ListenOrigin, TrackId};
use std::path::Path;
use std::sync::Arc;

const DAY: i64 = 86_400_000;

/// Listens of (track, days ago), each heard whole and started from `parent`.
pub(super) fn log(data: &Path, now: i64, parent: &str, listens: &[(&str, i64)]) {
    let mut events: Vec<_> = (listens.iter().enumerate())
        .map(|(i, (id, days))| ListenEvent {
            track_id: TrackId::new(*id),
            started_at_ms: now - days * DAY - 3_600_000 - i as i64 * 210_000,
            played_ms: 200_000,
            track_duration_ms: Some(200_000),
            completed: true,
            skipped: false,
            shuffle_mode: Some(Arc::from("OFF")),
            listened_ms: Some(200_000),
            left_at_ms: None,
            origin: Some(ListenOrigin {
                parent_id: Some(parent.into()),
                ..Default::default()
            }),
        })
        .collect();
    events.sort_by_key(|e| e.started_at_ms);
    lj_history::ListeningHistory::new(lj_history::files::FileHistoryStore::in_directory(data))
        .replace(events)
        .expect("history written");
}

pub(super) fn page(root: &Path, period: Period) -> App {
    let (mut a, _) = App::boot(deps(root));
    a.set_clock(super::smart_shots::stand_clock());
    let lib = Arc::new(Lib::build(Arc::from(tracks())));
    let _ = a.update(Message::LibraryReady(a.scan_generation, lib));
    a.size = Size::new(1280.0, 6000.0);
    let _ = a.update(Message::Go(Page::Statistics));
    let _ = a.update(Message::X(X::Period(period)));
    a.load_stats_now();
    a
}

/// Where the last text saying `words` lies: the side panel, which has page names too, is first.
fn at(r: &iced::Renderer, a: &App, words: &str) -> Option<iced::Rectangle> {
    let all = texts(r, a);
    all.iter().rfind(|(t, _)| t == words).map(|(_, b)| *b)
}

fn press(r: &iced::Renderer, a: &mut App, words: &str) -> Vec<Message> {
    let b = at(r, a, words).unwrap_or_else(|| panic!("no {words:?}"));
    let m = click(r, a, Point::new(b.center_x(), b.center_y()));
    for m in m.clone() {
        let _ = a.update(m);
    }
    m
}

#[test]
fn a_long_log_fills_every_section_and_its_songs_play() {
    let root = scratch("stats-long");
    let now = super::smart_shots::stand_clock().now_ms();
    let mut listens = Vec::new();
    for d in 0..30 {
        listens.push(("s01", d));
        listens.push(("s06", d));
    }
    listens.extend([("s02", 365), ("s02", 366), ("s02", 364), ("s03", 900)]);
    let mut stores = crate::app::data::Stores::open(&root.join("data"));
    let own = stores.create_playlist("Evenings", &["s01".into()]).unwrap();
    stores.wait_written();
    let parent = format!("playlist:{}", own.id);
    log(&root.join("data"), now, &parent, &listens);
    let r = renderer();
    let mut a = page(&root, Period::Month);
    // What needs months of one listener's choices, stated outright: the page's part is under test.
    let mut d = (*a.x.stats.clone().unwrap().unwrap()).clone();
    d.habits.slipping_away = vec![lj_history::insights::SlippingTrack {
        track_id: TrackId::new("s05"),
        chosen_plays: 9,
        last_start_ms: now - 200 * DAY,
    }];
    d.habits.year_ago = vec![TrackPlays {
        track_id: TrackId::new("s02"),
        plays: 3,
    }];
    d.habits.pick_steps = 40;
    d.habits.same_artist_picks = 10;
    d.habits.sequences = vec![TrackSequence {
        from: TrackId::new("s01"),
        to: TrackId::new("s06"),
        sessions: 4,
        smart_placed: true,
    }];
    a.x.stats = Some(Ok(Arc::new(d)));
    let shown: Vec<String> = texts(&r, &a).into_iter().map(|(t, _)| t).collect();
    for words in [
        s::stats_new_and_familiar().to_string(),
        s::stats_over_time().to_string(),
        s::stats_slipping_away().to_string(),
        s::stats_year_ago().to_string(),
        s::stats_patterns().to_string(),
        s::stats_of_100(25),
        s::stats_sessions(4),
        s::stats_smart_placed().to_string(),
        s::stats_library().to_string(),
        s::stats_x_of_y(4, tracks().len() as i32),
        s::stats_decade(2020),
        s::tab_playlists().to_string(),
        s::stats_calendar_days(30),
    ] {
        assert!(shown.contains(&words), "no {words:?} in {shown:?}");
    }
    a.size = Size::new(1280.0, 2400.0);
    super::smart_shots::draw(&mut renderer(), &a, "stats-wide");
    a.size = Size::new(1280.0, 6000.0);
    // A bar of the chart: its numbers under it, once.
    let bar = chart(a.x.stats.as_ref().unwrap().as_ref().unwrap())[29];
    let line = s::stats_bar_summary(&s::days_ago(0), bar.plays, bar.played_ms);
    assert!(at(&r, &a, &line).is_none());
    let foot = at(&r, &a, &s::days_ago(0)).unwrap();
    let sent = click(&r, &a, Point::new(foot.center_x() + 8.0, foot.y - 14.0));
    assert!(
        matches!(sent.as_slice(), [Message::X(X::StatsBar(k))] if *k == bar.key),
        "{sent:?}"
    );
    let _ = a.update(Message::X(X::StatsBar(bar.key)));
    assert!(at(&r, &a, &line).is_some());
    let _ = a.update(Message::X(X::StatsBar(bar.key)));
    assert!(at(&r, &a, &line).is_none());
    // The playlists' own tab (a row's name is drawn by a widget this cannot read).
    assert!(at(&r, &a, s::stats_playlists_note()).is_none());
    press(&r, &mut a, s::tab_playlists());
    assert!(at(&r, &a, s::stats_playlists_note()).is_some());
    // Songs play in the order shown, from the pressed one.
    let head = at(&r, &a, s::stats_slipping_away()).unwrap();
    let row = click(&r, &a, Point::new(head.x + 60.0, head.y + 55.0));
    let song = *a.lib.by_id.get("s05").unwrap();
    assert!(
        matches!(row.as_slice(), [Message::X(X::StatsPlay(songs, 0))] if **songs == [song]),
        "{row:?}"
    );
    for m in row {
        let _ = a.update(m);
    }
    // The narrow window stacks everything.
    a.size = Size::new(420.0, 9000.0);
    let left = at(&r, &a, s::stats_library()).unwrap().x;
    assert_eq!(at(&r, &a, s::stats_patterns()).unwrap().x, left);
    a.size = Size::new(420.0, 3600.0);
    super::smart_shots::draw(&mut renderer(), &a, "stats-narrow");
    a.deps.player.shutdown();
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_young_log_is_not_compared_and_says_what_it_waits_for() {
    let root = scratch("stats-young");
    let now = super::smart_shots::stand_clock().now_ms();
    log(
        &root.join("data"),
        now,
        "auto:FAVORITES",
        &[("s01", 2), ("s02", 1)],
    );
    let r = renderer();
    let mut a = page(&root, Period::Month);
    let has = |a: &App, words: &str| texts(&r, a).iter().any(|(t, _)| t == words);
    assert!(
        !has(&a, &s::comparison_first(30)),
        "nothing to compare with"
    );
    assert!(has(&a, &s::stats_locked_plays(20)));
    assert!(has(&a, s::stats_locked_sessions()));
    assert!(has(&a, s::stats_unlock_slipping()));
    assert!(has(&a, &s::stats_calendar_days(3)));
    // A year of it over all time is drawn by the month.
    log(
        &root.join("data"),
        now,
        "auto:FAVORITES",
        &[("s01", 300), ("s02", 1)],
    );
    let _ = a.update(Message::X(X::Period(Period::All)));
    a.load_stats_now();
    assert!(has(&a, s::stats_activity_over_time()));
    assert!(has(&a, s::stats_this_month()));
    a.deps.player.shutdown();
    let _ = std::fs::remove_dir_all(&root);
}
