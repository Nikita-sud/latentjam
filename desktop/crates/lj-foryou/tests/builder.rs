// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `ForYouBuilderTest.kt`, ported: the selection rules, pinned. These decide what a listener is
//! shown, and a wrong comparison produces a page that still looks plausible.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use lj_foryou::rhythm::{self, DaypartAffinity, DAYPART_FRESH_SLOTS};
use lj_foryou::sections::{add_dates_trusted, MAX_PER_ARTIST, MIX_TRACK_LIMIT, ROW_LIMIT};
use lj_foryou::{
    BuildOptions, ForYouCaption, ForYouKicker, ForYouPage, ForYouPlaylist, ForYouSection,
    ForYouSectionKind, Stats,
};
use lj_history::types::{ListenEvent, TrackId, TrackStats};
use lj_history::{HistorySessionTracker, Snapshot};
use lj_smart::cluster::{
    LibraryWorld, LibraryWorldContent, LibraryWorldNameSource, LibraryWorldSemanticTitle,
};
use lj_smart::TrackDescriptor;

const NOW: i64 = 1_000_000_000_000;
const DAY: i64 = 24 * 60 * 60 * 1000;
const HOUR: i64 = 60 * 60 * 1000;

/// The page's day boundary, pinned to the UTC midnight the fixtures are built around.
fn utc_day(at: i64) -> i64 {
    at.div_euclid(DAY)
}

fn utc_hour(at: i64) -> i32 {
    (at.rem_euclid(DAY) / HOUR) as i32
}

fn track(id: &str, artist: &str) -> TrackDescriptor {
    added(id, artist, 0)
}

fn added(id: &str, artist: &str, added_at: i64) -> TrackDescriptor {
    TrackDescriptor {
        title: Some(format!("T{id}")),
        artist: Some(artist.to_owned()),
        added_at_ms: Some(added_at),
        ..TrackDescriptor::new(id)
    }
}

fn on_album(id: &str, artist: &str, album: &str) -> TrackDescriptor {
    TrackDescriptor {
        title: Some(format!("T{id}")),
        artist: Some(artist.to_owned()),
        album: Some(album.to_owned()),
        ..TrackDescriptor::new(id)
    }
}

fn stats(plays: i32, completions: i32, skips: i32, last: i64) -> TrackStats {
    TrackStats::new(plays, completions, skips, 0, last)
}

fn played(plays: i32, last: i64) -> TrackStats {
    stats(plays, plays, 0, last)
}

fn stats_map<'a>(entries: impl IntoIterator<Item = (&'a str, TrackStats)>) -> Stats {
    entries
        .into_iter()
        .map(|(id, s)| (Arc::from(id), s))
        .collect()
}

fn each(tracks: &[TrackDescriptor], s: TrackStats) -> Stats {
    stats_map(tracks.iter().map(|t| (t.id.as_str(), s)))
}

fn listen(
    id: &str,
    at: i64,
    played_ms: i64,
    duration: i64,
    completed: bool,
    skipped: bool,
) -> Arc<ListenEvent> {
    Arc::new(ListenEvent::new(
        id,
        at,
        played_ms,
        Some(duration),
        completed,
        skipped,
    ))
}

fn build_with<'a>(
    library: &'a [TrackDescriptor],
    stats: &'a Stats,
    events: &'a [Arc<ListenEvent>],
    now: i64,
    worlds: &'a [LibraryWorld],
    day_of: &'a dyn Fn(i64) -> i64,
    setup: impl FnOnce(&mut BuildOptions<'a>),
) -> ForYouPage {
    let mut o = BuildOptions::new(&utc_hour, day_of);
    o.worlds = worlds;
    setup(&mut o);
    lj_foryou::build(library, stats, events, now, &o)
}

fn page(library: &[TrackDescriptor], stats: &Stats, events: &[Arc<ListenEvent>]) -> ForYouPage {
    build_with(library, stats, events, NOW, &[], &utc_day, |_| {})
}

fn with_playlists(
    library: &[TrackDescriptor],
    stats: &Stats,
    playlists: Vec<ForYouPlaylist>,
) -> ForYouPage {
    build_with(library, stats, &[], NOW, &[], &utc_day, |o| {
        o.playlists = playlists
    })
}

fn with_worlds(library: &[TrackDescriptor], stats: &Stats, worlds: &[LibraryWorld]) -> ForYouPage {
    build_with(library, stats, &[], NOW, worlds, &utc_day, |_| {})
}

fn section(page: &ForYouPage, kind: ForYouSectionKind) -> Option<&ForYouSection> {
    page.sections.iter().find(|s| s.kind == kind)
}

fn has(page: &ForYouPage, kind: ForYouSectionKind) -> bool {
    section(page, kind).is_some()
}

fn card_ids(section: &ForYouSection) -> Vec<String> {
    section.cards.iter().map(|c| c.track.id.clone()).collect()
}

fn hero_id(page: &ForYouPage) -> Option<&str> {
    page.hero.as_ref().map(|h| h.track.id.as_str())
}

fn numbered(prefix: &str, n: usize, artist: impl Fn(usize) -> String) -> Vec<TrackDescriptor> {
    (1..=n)
        .map(|i| track(&format!("{prefix}{i}"), &artist(i)))
        .collect()
}

fn playlist(id: &str, name: &str, members: &[TrackDescriptor]) -> ForYouPlaylist {
    ForYouPlaylist {
        id: id.into(),
        name: name.into(),
        track_ids: members.iter().map(|t| t.id.clone()).collect(),
    }
}

use ForYouSectionKind::*;

#[test]
fn a_loved_track_gone_quiet_is_worth_revisiting() {
    // Four: the hero claims the strongest, and the shelf needs three more to be a pattern.
    let tracks = numbered("", 4, |i| format!("Artist{i}"));
    let stats = stats_map(
        tracks
            .iter()
            .enumerate()
            .map(|(i, t)| (t.id.as_str(), played(10 - i as i32, NOW - 120 * DAY))),
    );
    let result = page(&tracks, &stats, &[]);
    let row = section(&result, WorthRevisiting).expect("the row");
    let shown: HashSet<String> = card_ids(row).into_iter().collect();
    let hero_claims: Vec<&TrackDescriptor> =
        tracks.iter().filter(|t| !shown.contains(&t.id)).collect();
    assert_eq!(hero_claims.len(), 1);
    let want: Vec<String> = tracks
        .iter()
        .filter(|t| t.id != hero_claims[0].id)
        .map(|t| t.id.clone())
        .collect();
    assert_eq!(card_ids(row), want);
    let first = &row.cards[0].track.id;
    let expected = 10 - tracks.iter().position(|t| &t.id == first).unwrap() as i32;
    assert_eq!(
        row.cards[0].caption,
        Some(ForYouCaption::PlayedBefore(expected))
    );
}

#[test]
fn worth_revisiting_waits_for_enough_dormant_evidence() {
    let tracks = numbered("", 3, |i| format!("Artist{i}"));
    let result = page(&tracks, &each(&tracks, played(8, NOW - 120 * DAY)), &[]);
    // The hero may resurface one track, but two remaining records are not a shelf.
    assert!(!has(&result, WorthRevisiting));
}

#[test]
fn a_track_played_last_month_is_not_forgotten() {
    let recent = [track("1", "A")];
    let result = page(&recent, &each(&recent, played(10, NOW - 30 * DAY)), &[]);
    assert!(!has(&result, WorthRevisiting));
}

#[test]
fn a_track_skipped_more_than_finished_is_not_resurfaced() {
    let disliked = [track("1", "A")];
    let result = page(
        &disliked,
        &each(&disliked, stats(10, 2, 8, NOW - 200 * DAY)),
        &[],
    );
    assert!(!has(&result, WorthRevisiting));
}

#[test]
fn one_artist_cannot_own_a_row() {
    let library = numbered("", 6, |_| "Same".into());
    let result = page(&library, &each(&library, played(5, NOW - 200 * DAY)), &[]);
    assert_eq!(
        section(&result, WorthRevisiting).unwrap().cards.len(),
        MAX_PER_ARTIST
    );
}

#[test]
fn a_track_shown_in_one_section_is_not_repeated_in_another() {
    let shared = [track("1", "A")];
    let events = [Arc::new(
        ListenEvent::new("1", NOW - 400 * DAY, 1000, Some(1000), true, false)
            .with_shuffle_mode("SMART"),
    )];
    let result = page(&shared, &each(&shared, played(5, NOW - 200 * DAY)), &events);
    let appearances = result
        .sections
        .iter()
        .map(|s| s.cards.iter().filter(|c| c.track.id == "1").count())
        .sum::<usize>()
        + usize::from(hero_id(&result) == Some("1"));
    assert_eq!(appearances, 1);
}

#[test]
fn an_empty_history_yields_only_what_needs_no_history() {
    let library = [track("1", "A"), track("2", "B")];
    let result = page(&library, &Stats::new(), &[]);
    assert_eq!(
        result.sections.iter().map(|s| s.kind).collect::<Vec<_>>(),
        vec![NeverPlayed]
    );
}

#[test]
fn an_interrupted_track_becomes_the_hero_with_its_resume_point() {
    let library = [track("1", "A")];
    let events = [listen("1", NOW - DAY, 90_000, 600_000, false, false)];
    let result = page(&library, &Stats::new(), &events);
    assert_eq!(hero_id(&result), Some("1"));
    assert_eq!(result.hero.unwrap().resume_at_ms, Some(90_000));
}

#[test]
fn each_unfinished_recording_under_the_hero_keeps_the_place_it_was_left_at() {
    let library = [track("1", "A"), track("2", "B")];
    let events = [
        listen("1", NOW - DAY, 900_000, 4_800_000, false, false),
        listen("2", NOW - 2 * DAY, 1_500_000, 4_800_000, false, false),
    ];
    let result = page(&library, &Stats::new(), &events);
    assert_eq!(hero_id(&result), Some("1"));
    let row = section(&result, Continue).unwrap();
    assert_eq!(row.cards.len(), 1);
    assert_eq!(
        (row.cards[0].track.id.as_str(), row.cards[0].resume_at_ms),
        ("2", Some(1_500_000))
    );
}

/// The page after the recording "1", twelve hours long, was heard at `positions` (its place and
/// the time since it began) and other music followed 1,000 ms after the last of them.
fn page_after_a_recording(positions: &[(i64, i64)]) -> ForYouPage {
    let library = [track("1", "A"), track("2", "B")];
    let (book, music) = (TrackId::new("1"), TrackId::new("2"));
    let began = NOW - DAY;
    let mut tracker = HistorySessionTracker::default();
    let mut ended = began;
    for &(position, after) in positions {
        ended = began + after;
        let snapshot = Snapshot::new(Some(&book), position, 12 * HOUR, Some("OFF"), ended);
        assert!(tracker.on_snapshot(&snapshot).is_none());
    }
    let left = tracker
        .on_snapshot(&Snapshot::new(
            Some(&music),
            0,
            200_000,
            Some("OFF"),
            ended + 1_000,
        ))
        .expect("the recording's listen");
    page(&library, &Stats::new(), &[Arc::new(left)])
}

#[test]
fn a_recording_goes_on_from_where_the_listener_went_back_to_and_not_from_the_furthest_point() {
    const MINUTE: i64 = 60_000;
    // Asleep until 3:00:00, back to 2:30:00, awake until 2:40:00, then other music.
    let result = page_after_a_recording(&[
        (0, 0),
        (3 * HOUR, 3 * HOUR),
        (150 * MINUTE, 3 * HOUR + 1_000),
        (160 * MINUTE, 3 * HOUR + 10 * MINUTE + 1_000),
    ]);
    assert_eq!(hero_id(&result), Some("1"));
    assert_eq!(result.hero.unwrap().resume_at_ms, Some(160 * MINUTE));
}

#[test]
fn a_recording_restarted_on_the_way_to_the_row_before_keeps_the_place_it_had_reached() {
    // Previous restarts the recording, and pressed again within three seconds it goes to the row
    // before.
    let result =
        page_after_a_recording(&[(0, 0), (HOUR, HOUR), (0, HOUR + 100), (400, HOUR + 500)]);
    assert_eq!(hero_id(&result), Some("1"));
    assert_eq!(result.hero.unwrap().resume_at_ms, Some(HOUR));
}

#[test]
fn a_place_too_early_to_go_on_from_gives_way_to_the_furthest_point() {
    let library = [track("1", "A"), track("2", "B"), track("3", "C")];
    let left = |id: &str, at: i64, left_at_ms: i64| {
        Arc::new(ListenEvent {
            left_at_ms: Some(left_at_ms),
            ..ListenEvent::new(id, at, 900_000, Some(4_800_000), false, false)
        })
    };
    let events = [
        left("1", NOW - DAY, 44_999),
        left("2", NOW - 2 * DAY, 45_000),
        left("3", NOW - 3 * DAY, 600_000),
    ];
    let result = page(&library, &Stats::new(), &events);
    assert_eq!(hero_id(&result), Some("1"));
    assert_eq!(result.hero.as_ref().unwrap().resume_at_ms, Some(900_000));
    // The cards under the hero go on from the same kind of place.
    let row = section(&result, Continue).unwrap();
    let places: Vec<(&str, Option<i64>)> = row
        .cards
        .iter()
        .map(|c| (c.track.id.as_str(), c.resume_at_ms))
        .collect();
    assert_eq!(places, [("2", Some(45_000)), ("3", Some(600_000))]);
}

#[test]
fn a_recording_finished_after_it_was_abandoned_is_no_longer_resumable() {
    let library = [track("1", "A")];
    // Newest first: abandoned two days ago, then played through.
    let events = [
        listen("1", NOW - DAY, 600_000, 600_000, true, false),
        listen("1", NOW - 2 * DAY, 90_000, 600_000, false, false),
    ];
    let result = page(&library, &Stats::new(), &events);
    assert_eq!(result.hero.as_ref().and_then(|h| h.resume_at_ms), None);
    assert!(!has(&result, Continue));
}

#[test]
fn an_interruption_older_than_the_resume_window_is_not_offered() {
    let library = [track("1", "A")];
    let events = [listen("1", NOW - 15 * DAY, 90_000, 600_000, false, false)];
    let result = page(&library, &Stats::new(), &events);
    assert_eq!(result.hero.as_ref().and_then(|h| h.resume_at_ms), None);
    assert!(!has(&result, Continue));
}

#[test]
fn a_track_barely_started_is_not_offered_as_resumable() {
    let library = [track("1", "A")];
    let events = [listen("1", NOW - DAY, 20_000, 240_000, false, true)];
    let result = page(&library, &Stats::new(), &events);
    assert!(!has(&result, Continue));
    assert_eq!(result.hero.as_ref().and_then(|h| h.resume_at_ms), None);
}

#[test]
fn an_ordinary_song_restarts_instead_of_becoming_continue_listening() {
    let library = [track("1", "A")];
    let events = [listen("1", NOW - DAY, 90_000, 240_000, false, false)];
    let result = page(&library, &Stats::new(), &events);
    assert!(!has(&result, Continue));
    assert_eq!(result.hero.as_ref().and_then(|h| h.resume_at_ms), None);
}

#[test]
fn the_hero_falls_back_to_a_forgotten_favourite_then_to_something_unheard() {
    let loved = [track("1", "A")];
    let with_history = page(&loved, &each(&loved, played(7, NOW - 200 * DAY)), &[]);
    assert_eq!(
        with_history.hero.unwrap().kicker,
        ForYouKicker::PlayedTimes(7)
    );
    let fresh = page(&[track("2", "B")], &Stats::new(), &[]);
    assert_eq!(fresh.hero.unwrap().kicker, ForYouKicker::NeverPlayed);
}

#[test]
fn the_hero_is_not_repeated_in_the_rows_below_it() {
    let library = [track("1", "A"), track("2", "B")];
    let stats = stats_map([
        ("1", played(9, NOW - 200 * DAY)),
        ("2", played(4, NOW - 200 * DAY)),
    ]);
    let result = page(&library, &stats, &[]);
    let hero = hero_id(&result).unwrap().to_owned();
    assert!(result
        .sections
        .iter()
        .all(|s| s.cards.iter().all(|c| c.track.id != hero)));
}

#[test]
fn never_played_is_newest_first() {
    let library = [
        added("1", "A", 100),
        added("3", "C", 900),
        added("2", "B", 500),
    ];
    let result = page(&library, &Stats::new(), &[]);
    let row = card_ids(section(&result, NeverPlayed).unwrap());
    let added_of = |id: &str| library.iter().find(|t| t.id == id).unwrap().added_at_ms;
    let mut sorted = row.clone();
    sorted.sort_by_key(|id| std::cmp::Reverse(added_of(id)));
    assert_eq!(row, sorted);
}

#[test]
fn first_open_hero_is_the_newest_unheard_track() {
    let library = [
        added("1", "A", 100),
        added("3", "C", 500),
        added("2", "B", 900),
    ];
    let result = page(&library, &Stats::new(), &[]);
    assert_eq!(hero_id(&result), Some("2"));
    assert_eq!(result.hero.unwrap().kicker, ForYouKicker::NeverPlayed);
}

#[test]
fn a_dormant_playlist_is_offered_as_one_card_and_not_as_its_tracks() {
    let members = numbered("", 4, |i| format!("Artist{i}"));
    let result = with_playlists(
        &members,
        &each(&members, played(6, NOW - 200 * DAY)),
        vec![playlist("p1", "Think", &members)],
    );
    let row = section(&result, WorthRevisiting).unwrap();
    let collections: Vec<_> = row
        .cards
        .iter()
        .filter_map(|c| c.collection.as_ref())
        .collect();
    assert_eq!(
        collections
            .iter()
            .map(|c| c.title.as_str())
            .collect::<Vec<_>>(),
        vec!["Think"]
    );
    assert_eq!(collections[0].playlist_id.as_deref(), Some("p1"));
    // The caption counts what went quiet: the hero claimed one of the four first.
    let card = row.cards.iter().find(|c| c.collection.is_some()).unwrap();
    assert_eq!(card.caption, Some(ForYouCaption::TrackCount(3)));
    let loose: Vec<_> = row
        .cards
        .iter()
        .filter(|c| c.collection.is_none())
        .collect();
    assert!(
        loose
            .iter()
            .all(|c| !members.iter().any(|m| m.id == c.track.id)),
        "absorbed tracks reappeared"
    );
}

#[test]
fn two_dormant_tracks_are_coincidence_and_not_a_playlist_worth_offering() {
    let members = numbered("", 2, |i| format!("Artist{i}"));
    let result = with_playlists(
        &members,
        &each(&members, played(6, NOW - 200 * DAY)),
        vec![playlist("p1", "Think", &members)],
    );
    assert!(section(&result, WorthRevisiting)
        .is_none_or(|row| row.cards.iter().all(|c| c.collection.is_none())));
}

#[test]
fn an_album_collapses_when_enough_of_it_went_quiet() {
    let members: Vec<_> = (1..=4)
        .map(|i| on_album(&i.to_string(), "A", "Gold"))
        .collect();
    let result = page(&members, &each(&members, played(6, NOW - 200 * DAY)), &[]);
    let row = section(&result, WorthRevisiting).unwrap();
    let titles: Vec<_> = row
        .cards
        .iter()
        .filter_map(|c| c.collection.as_ref())
        .map(|c| c.title.as_str())
        .collect();
    assert_eq!(titles, vec!["Gold"]);
}

#[test]
fn a_world_is_one_card_standing_for_the_whole_region() {
    let members = numbered("", 12, |i| format!("Artist{i}"));
    let worlds = [LibraryWorld::new("Hard Rock", members.clone())];
    let result = with_worlds(&members, &Stats::new(), &worlds);
    let row = section(&result, Worlds).unwrap();
    assert_eq!(row.cards.len(), 1);
    assert_eq!(row.cards[0].collection.as_ref().unwrap().title, "Hard Rock");
    assert_eq!(row.cards[0].caption, Some(ForYouCaption::TrackCount(12)));
}

#[test]
fn a_large_region_becomes_a_focused_mix_rather_than_a_hundred_track_dump() {
    let members = numbered("", 120, |i| format!("Artist{i}"));
    let worlds = [LibraryWorld::new("Focused", members.clone())];
    let result = with_worlds(&members, &Stats::new(), &worlds);
    let card = &section(&result, Worlds).unwrap().cards[0];
    assert_eq!(
        card.collection.as_ref().unwrap().tracks.len(),
        MIX_TRACK_LIMIT
    );
    assert_eq!(
        card.caption,
        Some(ForYouCaption::TrackCount(MIX_TRACK_LIMIT))
    );
}

#[test]
fn a_genre_mix_balances_its_primary_artists_and_keeps_the_cover_first() {
    let members = vec![
        track("e1", "Eminem"),
        track("e2", "Eminem feat. Nate Dogg"),
        track("e3", "Eminem featuring D-12"),
        track("e4", "Eminem"),
        track("p1", "2Pac"),
        track("b1", "The Notorious B.I.G."),
        track("n1", "Nas"),
        track("j1", "Jay-Z"),
    ];
    let worlds = [LibraryWorld::new("Rap", members.clone())];
    let result = with_worlds(&members, &each(&members, played(1, NOW - DAY)), &worlds);
    let tracks = &section(&result, Worlds).unwrap().cards[0]
        .collection
        .as_ref()
        .unwrap()
        .tracks;
    let eminem = |t: &TrackDescriptor| t.artist.as_deref().is_some_and(|a| a.starts_with("Eminem"));
    assert_eq!(tracks[0].id, "e1");
    assert_eq!(tracks.iter().filter(|t| eminem(t)).count(), 3);
    assert!(tracks.windows(2).all(|w| !(eminem(&w[0]) && eminem(&w[1]))));
}

#[test]
fn generic_mix_labels_are_localized_and_numbered_without_borrowing_a_track_title() {
    let first = numbered("a", 6, |i| format!("Artist A{i}"));
    let second = numbered("b", 6, |i| format!("Artist B{i}"));
    let library: Vec<_> = first.iter().chain(&second).cloned().collect();
    let worlds = [
        LibraryWorld::new("ignored title", first).with_source(LibraryWorldNameSource::Generic),
        LibraryWorld::new("another ignored title", second)
            .with_source(LibraryWorldNameSource::Generic),
    ];
    let result = build_with(&library, &Stats::new(), &[], NOW, &worlds, &utc_day, |o| {
        o.discovery_mix_label = "Микс открытий".into();
    });
    let names: Vec<_> = section(&result, Worlds)
        .unwrap()
        .cards
        .iter()
        .filter_map(|c| c.collection.as_ref().map(|c| c.title.clone()))
        .collect();
    assert_eq!(names, vec!["Микс открытий 1", "Микс открытий 2"]);
}

#[test]
fn novelty_and_effects_are_hidden_by_default_and_explicit_opt_in_reveals_localized_titles() {
    let novelty = numbered("n", 5, |i| format!("Creator N{i}"));
    let effects = numbered("e", 5, |i| format!("Creator E{i}"));
    let library: Vec<_> = novelty.iter().chain(&effects).cloned().collect();
    let worlds = [
        LibraryWorld::new("Meme & Viral Audio", novelty)
            .with_source(LibraryWorldNameSource::Semantic)
            .with_content(LibraryWorldContent::Novelty)
            .with_semantic_title(LibraryWorldSemanticTitle::MemeViralAudio),
        LibraryWorld::new("Sound Effects", effects)
            .with_source(LibraryWorldNameSource::Semantic)
            .with_content(LibraryWorldContent::SoundEffects)
            .with_semantic_title(LibraryWorldSemanticTitle::SoundEffects),
    ];
    let hidden = with_worlds(&library, &Stats::new(), &worlds);
    assert!(!has(&hidden, Worlds));
    let visible = build_with(&library, &Stats::new(), &[], NOW, &worlds, &utc_day, |o| {
        o.include_novelty_mixes = true;
        o.semantic_mix_labels = HashMap::from([
            (
                LibraryWorldSemanticTitle::MemeViralAudio,
                "Мемы и вирусное аудио".to_owned(),
            ),
            (
                LibraryWorldSemanticTitle::SoundEffects,
                "Звуковые эффекты".to_owned(),
            ),
        ]);
    });
    let titles: HashSet<String> = section(&visible, Worlds)
        .unwrap()
        .cards
        .iter()
        .filter_map(|c| c.collection.as_ref().map(|c| c.title.clone()))
        .collect();
    assert_eq!(
        titles,
        HashSet::from([
            "Мемы и вирусное аудио".to_owned(),
            "Звуковые эффекты".to_owned()
        ])
    );
}

#[test]
fn a_trimmed_world_stays_short_instead_of_borrowing_unrelated_library_tracks() {
    let core = numbered("core", 11, |i| format!("Core Artist {i}"));
    let unrelated = numbered("other", 40, |i| format!("Other Artist {i}"));
    let library: Vec<_> = core.iter().chain(&unrelated).cloned().collect();
    let worlds = [LibraryWorld::new("Coherent core", core.clone())];
    let result = with_worlds(&library, &Stats::new(), &worlds);
    let card = &section(&result, Worlds).unwrap().cards[0];
    let mix = &card.collection.as_ref().unwrap().tracks;
    assert_eq!(mix.len(), 11);
    assert_eq!(card.caption, Some(ForYouCaption::TrackCount(11)));
    let want: HashSet<&str> = core.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(
        mix.iter().map(|t| t.id.as_str()).collect::<HashSet<_>>(),
        want
    );
}

#[test]
fn the_world_the_listener_actually_lives_in_comes_first() {
    let quiet = numbered("q", 5, |i| format!("Quiet{i}"));
    let loved = numbered("l", 5, |i| format!("Loved{i}"));
    let library: Vec<_> = quiet.iter().chain(&loved).cloned().collect();
    let worlds = [
        LibraryWorld::new("Quiet", quiet),
        LibraryWorld::new("Loved", loved.clone()),
    ];
    let result = with_worlds(&library, &each(&loved, played(20, NOW - DAY)), &worlds);
    let titles: Vec<_> = section(&result, Worlds)
        .unwrap()
        .cards
        .iter()
        .filter_map(|c| c.collection.as_ref().map(|c| c.title.clone()))
        .collect();
    assert_eq!(titles, vec!["Loved", "Quiet"]);
}

#[test]
fn a_completed_member_leads_an_equally_fresh_skipped_member() {
    let hero = track("hero", "Hero");
    let skipped = track("skipped", "Skipped");
    let completed = track("completed", "Completed");
    let library = [hero, skipped.clone(), completed.clone()];
    let stats = stats_map([
        ("hero", stats(20, 20, 0, NOW - 200 * DAY)),
        ("skipped", stats(8, 0, 8, NOW - DAY)),
        ("completed", stats(8, 8, 0, NOW - DAY)),
    ]);
    let worlds = [LibraryWorld::new("Feedback", vec![skipped, completed])];
    let result = with_worlds(&library, &stats, &worlds);
    let card = &section(&result, Worlds).unwrap().cards[0];
    assert_eq!(card.track.id, "completed");
    assert_eq!(card.collection.as_ref().unwrap().tracks[0].id, "completed");
}

#[test]
fn a_world_does_not_retire_its_members_from_the_rows_below_it() {
    let members = numbered("", 6, |i| format!("Artist{i}"));
    let worlds = [LibraryWorld::new("Disco", members.clone())];
    let result = with_worlds(&members, &Stats::new(), &worlds);
    assert!(
        !section(&result, NeverPlayed).unwrap().cards.is_empty(),
        "the worlds row swallowed the library"
    );
}

#[test]
fn a_world_whose_centre_is_already_on_the_page_shows_the_next_track_in_and_starts_there() {
    let members = numbered("", 6, |i| format!("Artist{i}"));
    let worlds = [LibraryWorld::new("Disco", members.clone())];
    let result = with_worlds(&members, &Stats::new(), &worlds);
    let hero = hero_id(&result).unwrap().to_owned();
    assert!(
        members.iter().any(|t| t.id == hero),
        "the fixture needs a member as the hero"
    );
    let card = &section(&result, Worlds).unwrap().cards[0];
    assert_eq!(
        card.track.id,
        members.iter().find(|t| t.id != hero).unwrap().id
    );
    let mix = &card.collection.as_ref().unwrap().tracks;
    assert_eq!(mix[0].id, card.track.id);
    assert_eq!(mix.len(), members.len());
}

#[test]
fn a_mix_prefers_an_unheard_central_track_over_one_played_this_week() {
    let hero = track("hero", "Hero");
    let recent = track("recent", "Recent");
    let unheard = track("unheard", "Unheard");
    let older = track("older", "Older");
    let world = vec![recent.clone(), unheard, older];
    let mut library = vec![hero];
    library.extend(world.iter().cloned());
    let stats = stats_map([
        ("hero", played(20, NOW - 200 * DAY)),
        ("recent", played(8, NOW - DAY)),
    ]);
    let worlds = [LibraryWorld::new("Focused mix", world)];
    let result = build_with(&library, &stats, &[], NOW, &worlds, &utc_day, |o| {
        o.excluded = HashSet::from(["older".to_owned()]);
    });
    let card = &section(&result, Worlds).unwrap().cards[0];
    assert_eq!(card.track.id, "unheard");
    let mix = &card.collection.as_ref().unwrap().tracks;
    assert_eq!(mix[0].id, "unheard");
    assert!(
        mix.iter().all(|t| t.id != "older"),
        "an excluded track remained playable inside the mix"
    );
}

#[test]
fn no_worlds_means_no_row() {
    let result = page(&[track("1", "A"), track("2", "B")], &Stats::new(), &[]);
    assert!(!has(&result, Worlds));
}

#[test]
fn a_playlist_claims_its_tracks_before_the_album_does() {
    let members: Vec<_> = (1..=4)
        .map(|i| on_album(&i.to_string(), "A", "Gold"))
        .collect();
    let result = with_playlists(
        &members,
        &each(&members, played(6, NOW - 200 * DAY)),
        vec![playlist("p1", "Think", &members)],
    );
    let row = section(&result, WorthRevisiting).unwrap();
    let titles: Vec<_> = row
        .cards
        .iter()
        .filter_map(|c| c.collection.as_ref())
        .map(|c| c.title.as_str())
        .collect();
    assert_eq!(titles, vec!["Think"]);
}

#[test]
fn a_young_log_shrinks_the_quiet_window_so_the_shelf_exists_from_week_one() {
    let tracks = numbered("", 4, |i| format!("Artist{i}"));
    let result = page(&tracks, &each(&tracks, played(6, NOW - 12 * DAY)), &[]);
    assert!(has(&result, WorthRevisiting));
}

fn thirty() -> Vec<TrackDescriptor> {
    (1..=30)
        .map(|i| added(&i.to_string(), &format!("Artist{i}"), i))
        .collect()
}

#[test]
fn the_page_rotates_across_days_but_holds_still_within_one() {
    let tracks = thirty();
    let at = |now: i64| build_with(&tracks, &Stats::new(), &[], now, &[], &utc_day, |_| {});
    assert_eq!(
        at(NOW),
        at(NOW + HOUR),
        "two openings on one day must agree"
    );
    assert_ne!(
        at(NOW),
        at(NOW + DAY),
        "consecutive days must not show an identical page"
    );
}

#[test]
fn the_daily_rotation_turns_over_on_the_local_day_rather_than_the_utc_day() {
    let tracks = thirty();
    // A fixed UTC+13 zone: local midnight falls at 11:00 UTC.
    let offset = 13 * HOUR;
    let local_day = move |at: i64| (at + offset).div_euclid(DAY);
    let page_at = |at: i64| build_with(&tracks, &Stats::new(), &[], at, &[], &local_day, |_| {});
    let day_start = NOW - NOW % DAY;
    let before_local = day_start + 10 * HOUR + 30 * 60_000;
    let after_local = day_start + 11 * HOUR + 30 * 60_000;
    assert_eq!(before_local / DAY, after_local / DAY);
    assert_eq!(local_day(before_local) + 1, local_day(after_local));
    assert_ne!(
        page_at(before_local),
        page_at(after_local),
        "the listener's own day turned over"
    );
    let before_utc = day_start + 23 * HOUR + 30 * 60_000;
    let after_utc = day_start + 24 * HOUR + 30 * 60_000;
    assert_eq!(before_utc / DAY + 1, after_utc / DAY);
    assert_eq!(local_day(before_utc), local_day(after_utc));
    assert_eq!(
        page_at(before_utc),
        page_at(after_utc),
        "UTC midnight is not this listener's midnight"
    );
}

#[test]
fn a_loved_world_cannot_be_outranked_off_the_page_by_untouched_ones() {
    let loved = numbered("loved", 3, |i| format!("Loved{i}"));
    let mut worlds: Vec<LibraryWorld> = (1..=9)
        .map(|w| {
            LibraryWorld::new(
                format!("Filler {w}"),
                (1..=4)
                    .map(|i| track(&format!("f{w}-{i}"), &format!("F{w}-{i}")))
                    .collect(),
            )
        })
        .collect();
    let mut library: Vec<TrackDescriptor> = worlds.iter().flat_map(|w| w.tracks.clone()).collect();
    library.extend(loved.iter().cloned());
    worlds.push(LibraryWorld::new("Home", loved.clone()));
    let result = with_worlds(
        &library,
        &each(&loved, stats(12, 11, 0, NOW - 2 * DAY)),
        &worlds,
    );
    let shown: Vec<_> = section(&result, Worlds)
        .unwrap()
        .cards
        .iter()
        .filter_map(|c| c.collection.as_ref().map(|c| c.title.clone()))
        .collect();
    assert!(
        shown.contains(&"Home".to_owned()),
        "the listener's own region fell off the page: {shown:?}"
    );
}

#[test]
fn loved_members_anchor_their_mix_even_when_exploration_outranks_them() {
    let loved = track("loved", "Loved");
    let mut library = numbered("fresh", 40, |i| format!("Fresh{i}"));
    library.push(loved);
    let worlds = [LibraryWorld::new("Region", library.clone())];
    let result = with_worlds(
        &library,
        &stats_map([("loved", stats(9, 9, 0, NOW - 40 * DAY))]),
        &worlds,
    );
    let mix = &section(&result, Worlds).unwrap().cards[0]
        .collection
        .as_ref()
        .unwrap()
        .tracks;
    assert!(
        mix.iter().any(|t| t.id == "loved"),
        "a loved member fell out of its own region's mix"
    );
}

#[test]
fn never_played_walks_its_strangers_before_the_cooling_tail() {
    let strangers: Vec<_> = (1..=8)
        .map(|i| added(&format!("new{i}"), &format!("New{i}"), 500))
        .collect();
    let cooled_tracks: Vec<_> = (1..=8)
        .map(|i| added(&format!("cooled{i}"), &format!("Cooled{i}"), 900))
        .collect();
    let library: Vec<_> = strangers.iter().chain(&cooled_tracks).cloned().collect();
    let cooled: HashSet<String> = cooled_tracks.iter().map(|t| t.id.clone()).collect();
    // Day fourteen lands on the last slot of the fifteen-track pool the row walks.
    let day14 = |_: i64| 14;
    let result = build_with(&library, &Stats::new(), &[], NOW, &[], &day14, |o| {
        o.cooled_discoveries = cooled.clone();
    });
    let shown = card_ids(section(&result, NeverPlayed).unwrap());
    let stranger_count = shown.iter().filter(|id| !cooled.contains(*id)).count();
    let first_cooled = shown.iter().position(|id| cooled.contains(id));
    assert!(stranger_count > 0, "the row offered nobody new: {shown:?}");
    assert!(
        first_cooled.is_none_or(|i| i == stranger_count),
        "a cooled repeat was shown ahead of a stranger: {shown:?}"
    );
}

#[test]
fn a_fresh_daypart_slot_rotates_strangers_ahead_of_the_cooling_tail() {
    let proven = numbered("proven", 3, |i| format!("Proven{i}"));
    let cooled = track("cooled", "Cooled");
    let strangers = numbered("new", 5, |i| format!("New{i}"));
    let mut members = proven.clone();
    members.push(cooled.clone());
    members.extend(strangers.iter().cloned());
    let stats = each(&proven, played(5, NOW - DAY));
    let affinity: HashMap<Arc<str>, DaypartAffinity> = proven
        .iter()
        .map(|t| {
            (
                Arc::from(t.id.as_str()),
                DaypartAffinity {
                    weight: 4,
                    plays: 4,
                },
            )
        })
        .collect();
    let cooled_set = HashSet::from(["cooled"]);
    let fresh_of = |members: &[TrackDescriptor], day_index: i64| -> Vec<String> {
        let by_id: HashMap<&str, &TrackDescriptor> =
            members.iter().map(|t| (t.id.as_str(), t)).collect();
        let worlds = [LibraryWorld::new("Region", members.to_vec())];
        rhythm::daypart_row(
            &affinity,
            &by_id,
            &worlds,
            &stats,
            &HashSet::new(),
            day_index,
            &cooled_set,
            &HashSet::new(),
            &HashMap::new(),
            None,
        )
        .iter()
        .filter(|t| !stats.contains_key(t.id.as_str()))
        .map(|t| t.id.clone())
        .collect()
    };
    // The cooled track is the pool's last entry, and this day index opened the walk there.
    let fresh = fresh_of(&members, members.len() as i64 - 1);
    assert_eq!(fresh.len(), DAYPART_FRESH_SLOTS);
    assert!(
        !fresh.contains(&"cooled".to_owned()),
        "a cooled repeat took a fresh slot: {fresh:?}"
    );
    // With fewer strangers than slots the tail still fills the row, the stranger first.
    let mut thin = proven.clone();
    thin.push(cooled);
    thin.push(strangers[0].clone());
    assert_eq!(fresh_of(&thin, 0), vec!["new1", "cooled"]);
}

#[test]
fn the_wildcard_slot_prefers_a_stranger_to_a_repeat() {
    let mut tracks = vec![track("anchor", "Anchor"), track("cooled", "Cooled")];
    tracks.extend(numbered("new", 4, |i| format!("New{i}")));
    let worlds = [LibraryWorld::new("Dormant", tracks)];
    let stats = stats_map([("anchor", played(9, NOW - 30 * DAY))]);
    // The cooled track sits last in the pool, and this day index opened the walk there.
    let pick = rhythm::wildcard(
        &worlds,
        &stats,
        NOW,
        &HashSet::new(),
        4,
        &HashSet::from(["cooled"]),
    );
    assert_eq!(pick.map(|w| w.pick.id.as_str()), Some("new1"));
}

#[test]
fn the_hero_yields_to_a_stranger_once_its_whole_unheard_pool_has_been_offered() {
    let mut library: Vec<_> = (1..=5)
        .map(|i| added(&format!("offered{i}"), &format!("Offered{i}"), 900 - i))
        .collect();
    let cooled: HashSet<String> = library.iter().map(|t| t.id.clone()).collect();
    library.push(added("stranger", "Stranger", 1));
    let result = build_with(&library, &Stats::new(), &[], NOW, &[], &utc_day, |o| {
        o.cooled_discoveries = cooled;
    });
    assert_eq!(hero_id(&result), Some("stranger"));
    assert_eq!(result.hero.unwrap().kicker, ForYouKicker::NeverPlayed);
}

fn binge_events(with_old: bool) -> Vec<Arc<ListenEvent>> {
    let mut events: Vec<_> = (1..=12)
        .map(|n| {
            listen(
                "played",
                NOW - (n % 6) * DAY - n * HOUR,
                60_000,
                120_000,
                true,
                false,
            )
        })
        .collect();
    if with_old {
        events.push(listen(
            "long-gone",
            NOW - 30 * DAY,
            60_000,
            120_000,
            true,
            false,
        ));
    }
    events
}

#[test]
fn the_on_a_roll_row_walks_its_strangers_before_the_cooling_tail() {
    let mut library = vec![track("played", "Kanno"), track("a-cooled", "Kanno")];
    library.extend((1..=3).map(|i| track(&format!("b-new{i}"), "Kanno")));
    // The hero claims the newest unheard track, which is not the binged artist's.
    library.push(added("bait", "Bait", 900));
    let stats = stats_map([("played", played(12, NOW - DAY))]);
    let events = binge_events(true);
    let day0 = |_: i64| 0;
    let result = build_with(&library, &stats, &events, NOW, &[], &day0, |o| {
        o.cooled_discoveries = HashSet::from(["a-cooled".to_owned()]);
    });
    let shown = card_ids(section(&result, OnARoll).unwrap());
    let newcomers = shown.iter().filter(|id| *id != "a-cooled").count();
    assert!(newcomers > 0, "the row offered nobody new: {shown:?}");
    assert_eq!(
        shown.iter().position(|id| id == "a-cooled"),
        Some(newcomers),
        "{shown:?}"
    );
}

#[test]
fn a_heavy_listener_with_an_old_log_gets_the_on_a_roll_row_from_its_real_start() {
    let mut library = vec![track("played", "Kanno")];
    library.extend((1..=3).map(|i| track(&format!("cut{i}"), "Kanno")));
    library.push(added("bait", "Bait", 900));
    let stats = stats_map([("played", played(12, NOW - DAY))]);
    let events = binge_events(false);
    let day0 = |_: i64| 0;
    let at = |log_start: Option<i64>| {
        build_with(&library, &stats, &events, NOW, &[], &day0, |o| {
            o.log_start_ms = log_start
        })
    };
    assert!(!has(&at(None), OnARoll));
    assert!(has(&at(Some(NOW - 365 * DAY)), OnARoll));
}

fn ladder_stats(tracks: &[TrackDescriptor], top: i32) -> Stats {
    stats_map(
        tracks
            .iter()
            .enumerate()
            .map(|(i, t)| (t.id.as_str(), played(top - i as i32, NOW - 200 * DAY))),
    )
}

#[test]
fn a_favourite_offered_yesterday_and_not_taken_steps_aside_for_the_next_one() {
    let tracks = numbered("", 4, |i| format!("Artist{i}"));
    let stats = ladder_stats(&tracks, 10);
    let today = utc_day(NOW);
    let hero = |shown: &[(&str, i64)]| {
        let shown: HashMap<String, i64> =
            shown.iter().map(|(k, d)| ((*k).to_owned(), *d)).collect();
        let page = build_with(&tracks, &stats, &[], NOW, &[], &utc_day, |o| {
            o.revisit_shown_days = shown
        });
        hero_id(&page).map(str::to_owned)
    };
    assert_eq!(hero(&[]).as_deref(), Some("1"));
    assert_eq!(hero(&[("1", today - 1)]).as_deref(), Some("2"));
    // A week later it has had its rest and leads again.
    assert_eq!(hero(&[("1", today - 8)]).as_deref(), Some("1"));
}

#[test]
fn worth_revisiting_moves_an_ignored_card_behind_the_rest() {
    let tracks = numbered("", 7, |i| format!("Artist{i}"));
    let stats = ladder_stats(&tracks, 20);
    let today = utc_day(NOW);
    let row = |shown: HashMap<String, i64>| {
        let page = build_with(&tracks, &stats, &[], NOW, &[], &utc_day, |o| {
            o.revisit_shown_days = shown
        });
        card_ids(section(&page, WorthRevisiting).unwrap())
    };
    let before = row(HashMap::new());
    let lead = before[0].clone();
    let after = row(HashMap::from([(lead.clone(), today - 1)]));
    assert_ne!(after[0], lead, "an ignored offer kept the lead: {after:?}");
    assert_eq!(after.last(), Some(&lead));
}

#[test]
fn never_played_leads_with_tracks_added_this_month() {
    let mut library: Vec<_> = (1..=5)
        .map(|i| {
            added(
                &format!("old{i}"),
                &format!("Old{i}"),
                NOW - (400 + i) * DAY,
            )
        })
        .collect();
    library.push(added("recent", "New", NOW - 3 * DAY));
    // Offered yesterday and ignored: a recent addition still leads the row.
    let result = build_with(&library, &Stats::new(), &[], NOW, &[], &utc_day, |o| {
        o.cooled_discoveries = HashSet::from(["recent".to_owned()]);
    });
    assert_eq!(
        section(&result, NeverPlayed).unwrap().cards[0].track.id,
        "recent"
    );
}

#[test]
fn a_mass_add_date_in_the_last_month_is_not_mistaken_for_new_music() {
    let stamped: Vec<_> = (1..=6)
        .map(|i| added(&format!("t{i}"), &format!("A{i}"), NOW - 3 * DAY))
        .collect();
    assert!(!add_dates_trusted(&stamped, NOW, &utc_day));
    let mut copied: Vec<_> = (1..=6)
        .map(|i| added(&format!("t{i}"), &format!("A{i}"), NOW - 300 * DAY))
        .collect();
    copied.push(added("new", "N", NOW - 7 * DAY));
    assert!(add_dates_trusted(&copied, NOW, &utc_day));
}

#[test]
fn a_retired_unheard_track_stays_off_never_played() {
    let tracks: Vec<_> = (1..=4)
        .map(|i| added(&i.to_string(), &format!("Artist{i}"), i))
        .collect();
    let result = build_with(&tracks, &Stats::new(), &[], NOW, &[], &utc_day, |o| {
        o.retired_discoveries = HashSet::from(["4".to_owned()]);
    });
    let shown = card_ids(section(&result, NeverPlayed).unwrap());
    assert!(
        !shown.contains(&"4".to_owned()),
        "retired track offered: {shown:?}"
    );
}

#[test]
fn albums_of_two_artists_with_one_title_are_two_albums() {
    let mut all: Vec<_> = (1..=3)
        .map(|i| on_album(&format!("a{i}"), "A", "Greatest Hits"))
        .collect();
    all.extend((1..=3).map(|i| on_album(&format!("b{i}"), "B", "Greatest Hits")));
    all.push(track("bait", "Z"));
    let mut stats = each(&all, played(6, NOW - 200 * DAY));
    // The hero takes the strongest single; the bait is it, so both albums keep three.
    stats.insert(Arc::from("bait"), played(50, NOW - 200 * DAY));
    let result = page(&all, &stats, &[]);
    let mut keys: Vec<_> = section(&result, WorthRevisiting)
        .unwrap()
        .cards
        .iter()
        .filter_map(|c| c.collection.as_ref().map(|c| c.key.clone()))
        .collect();
    keys.sort();
    assert_eq!(
        keys,
        vec!["collection:Greatest Hits|a", "collection:Greatest Hits|b"]
    );
}

/// The albums offered again from `all`, filed as the Albums page files them (`folder`: where a
/// track lies): each one's key, title and tracks.
fn albums_offered(
    all: &[TrackDescriptor],
    folder: impl Fn(&str) -> Option<String>,
) -> Vec<(String, String, HashSet<String>)> {
    let filed: Vec<lj_library::Track> = all
        .iter()
        .map(|t| {
            Arc::new(lj_library::TrackDescriptor {
                title: t.title.clone(),
                artist: t.artist.clone(),
                album: t.album.clone(),
                track_number: t.track_number,
                folder_path: folder(&t.id),
                ..lj_library::TrackDescriptor::new(t.id.clone())
            })
        })
        .collect();
    let keys = lj_library::catalog::album_keys(&filed);
    // The hero takes the strongest single: the bait.
    let mut library = all.to_vec();
    library.push(track("bait", "Z"));
    let mut stats = each(&library, played(6, NOW - 200 * DAY));
    stats.insert(Arc::from("bait"), played(50, NOW - 200 * DAY));
    let result = build_with(&library, &stats, &[], NOW, &[], &utc_day, |o| {
        o.album_keys = Some(keys.into_iter().map(|(id, key)| (id.0, key)).collect());
    });
    section(&result, WorthRevisiting)
        .unwrap()
        .cards
        .iter()
        .filter_map(|c| c.collection.as_ref())
        .map(|c| {
            let ids = c.tracks.iter().map(|t| t.id.clone()).collect();
            (c.key.clone(), c.title.clone(), ids)
        })
        .collect()
}

fn ids_of(tracks: &[TrackDescriptor]) -> HashSet<String> {
    tracks.iter().map(|t| t.id.clone()).collect()
}

#[test]
fn an_album_spelled_two_ways_is_offered_as_the_one_the_albums_page_shows() {
    let album: Vec<_> = (1..=4)
        .map(|i| {
            let title = if i < 3 { "Abbey Road" } else { "abbey road" };
            on_album(&format!("a{i}"), "A", title)
        })
        .collect();
    let offered = albums_offered(&album, |_| None);
    assert_eq!(offered.len(), 1, "{offered:?}");
    let (_, title, tracks) = &offered[0];
    assert!(title.eq_ignore_ascii_case("Abbey Road"));
    assert_eq!(*tracks, ids_of(&album));
}

#[test]
fn two_albums_of_one_artist_with_one_title_are_offered_apart() {
    let numbered = |prefix: &str| -> Vec<TrackDescriptor> {
        (1..=3)
            .map(|i| TrackDescriptor {
                track_number: Some(i),
                ..on_album(&format!("{prefix}{i}"), "Weezer", "Weezer")
            })
            .collect()
    };
    let (blue, green) = (numbered("blue"), numbered("green"));
    let all = [blue.clone(), green.clone()].concat();
    let offered = albums_offered(&all, |id| {
        let release = if id.starts_with("blue") {
            "Blue"
        } else {
            "Green"
        };
        Some(format!("/music/Weezer/{release}"))
    });
    assert_eq!(offered.len(), 2, "{offered:?}");
    assert_ne!(offered[0].0, offered[1].0, "each is recorded on its own");
    for album in [&blue, &green] {
        assert!(offered.iter().any(|(_, _, ids)| *ids == ids_of(album)));
    }
}

/// The days an album was already shown on are found under its key again.
#[test]
fn an_album_written_one_way_keeps_its_cards_key() {
    let mut all: Vec<_> = (1..=3)
        .map(|i| on_album(&format!("a{i}"), "A", "Greatest Hits"))
        .collect();
    all.extend((1..=3).map(|i| on_album(&format!("b{i}"), "B", "Greatest Hits")));
    let mut keys: Vec<String> = albums_offered(&all, |_| None)
        .into_iter()
        .map(|(key, _, _)| key)
        .collect();
    keys.sort();
    assert_eq!(
        keys,
        vec!["collection:Greatest Hits|a", "collection:Greatest Hits|b"]
    );
}

#[test]
fn a_catch_all_playlist_is_never_offered_whole() {
    let tracks = numbered("", 30, |i| format!("Artist{i}"));
    let result = with_playlists(
        &tracks,
        &each(&tracks, played(6, NOW - 200 * DAY)),
        vec![playlist("all", "All music", &tracks)],
    );
    let row = section(&result, WorthRevisiting).unwrap();
    assert!(row
        .cards
        .iter()
        .all(|c| c.collection.as_ref().and_then(|c| c.playlist_id.as_deref()) != Some("all")));
}

#[test]
fn a_collection_card_is_recorded_under_its_own_key() {
    let members = numbered("", 4, |i| format!("Artist{i}"));
    let result = with_playlists(
        &members,
        &each(&members, played(6, NOW - 200 * DAY)),
        vec![playlist("p1", "Think", &members)],
    );
    let row = section(&result, WorthRevisiting).unwrap();
    let card = row.cards.iter().find(|c| c.collection.is_some()).unwrap();
    assert_eq!(card.impression_key(), "collection:p1");
}

#[test]
fn a_generic_mix_keeps_its_number_from_day_to_day() {
    let worlds: Vec<LibraryWorld> = (1..=7)
        .map(|w| {
            LibraryWorld::new(
                format!("ignored {w}"),
                (1..=4)
                    .map(|i| track(&format!("w{w}-{i}"), &format!("W{w}-{i}")))
                    .collect(),
            )
            .with_source(LibraryWorldNameSource::Generic)
        })
        .collect();
    let library: Vec<_> = worlds.iter().flat_map(|w| w.tracks.clone()).collect();
    let titles = |day_key: i64| -> HashMap<String, String> {
        let day = move |_: i64| day_key;
        let page = build_with(&library, &Stats::new(), &[], NOW, &worlds, &day, |o| {
            o.discovery_mix_label = "Mix".into();
        });
        section(&page, Worlds)
            .unwrap()
            .cards
            .iter()
            .map(|c| {
                (
                    c.impression_key().to_owned(),
                    c.collection.as_ref().unwrap().title.clone(),
                )
            })
            .collect()
    };
    let monday = titles(100);
    let tuesday = titles(101);
    let common: Vec<&String> = monday.keys().filter(|k| tuesday.contains_key(*k)).collect();
    assert!(!common.is_empty());
    for key in common {
        assert_eq!(
            monday[key], tuesday[key],
            "mix {key} was renumbered overnight"
        );
    }
}

#[test]
fn when_every_favourite_was_offered_recently_they_take_turns() {
    let tracks = numbered("", 2, |i| format!("Artist{i}"));
    let stats = ladder_stats(&tracks, 10);
    let today = utc_day(NOW);
    let hero = |a: i64, b: i64| {
        let shown = HashMap::from([("1".to_owned(), a), ("2".to_owned(), b)]);
        let page = build_with(&tracks, &stats, &[], NOW, &[], &utc_day, |o| {
            o.revisit_shown_days = shown
        });
        hero_id(&page).map(str::to_owned)
    };
    assert_eq!(hero(today - 2, today - 1).as_deref(), Some("1"));
    assert_eq!(hero(today - 1, today - 2).as_deref(), Some("2"));
}

#[test]
fn hero_and_worth_revisiting_prefer_consistently_completed_favourites_over_high_skip_tracks() {
    let library = [
        track("mixed", "Mixed"),
        track("pure", "Pure"),
        track("third", "Third"),
        track("fourth", "Fourth"),
        track("fifth", "Fifth"),
    ];
    let quiet = NOW - 200 * DAY;
    let stats = stats_map([
        ("mixed", stats(22, 12, 10, quiet)),
        ("pure", stats(10, 10, 0, quiet)),
        ("third", stats(8, 8, 0, quiet)),
        ("fourth", stats(6, 6, 0, quiet)),
        ("fifth", stats(5, 5, 0, quiet)),
    ]);
    let result = page(&library, &stats, &[]);
    let revisit = card_ids(section(&result, WorthRevisiting).unwrap());
    assert_eq!(hero_id(&result), Some("pure"));
    assert_eq!(revisit[0], "third");
    let at = |id: &str| revisit.iter().position(|x| x == id).unwrap();
    assert!(at("fourth") < at("mixed"));
}

#[test]
fn cap_per_artist_merges_featured_and_case_variants_on_for_you_track_rows() {
    let tracks = [
        added("1", "Eminem", NOW - 100 * DAY),
        added("2", "eminem", NOW - 101 * DAY),
        added("3", "Eminem feat. Dido", NOW - 102 * DAY),
        added("4", "Other", NOW - 103 * DAY),
    ];
    let day0 = |_: i64| 0;
    let result = build_with(&tracks, &Stats::new(), &[], NOW, &[], &day0, |_| {});
    let never = card_ids(section(&result, NeverPlayed).unwrap());
    let eminem = ["1", "2", "3"];
    assert!(
        never
            .iter()
            .filter(|id| eminem.contains(&id.as_str()))
            .count()
            <= MAX_PER_ARTIST
    );
    assert!(never.contains(&"4".to_owned()) || hero_id(&result) == Some("4"));
}

#[test]
fn never_played_prefers_unheard_tracks_from_worlds_the_listener_loves() {
    let anchor = added("anchor", "LovedArtist", NOW - 400 * DAY);
    let loved_unheard: Vec<_> = (1..=4)
        .map(|i| added(&format!("inWorld{i}"), &format!("WA{i}"), NOW - 300 * DAY))
        .collect();
    let unrelated: Vec<_> = (1..=30)
        .map(|i| {
            added(
                &format!("other{i}"),
                &format!("OA{i}"),
                NOW - (100 + i) * DAY,
            )
        })
        .collect();
    let mut library = vec![anchor.clone()];
    library.extend(loved_unheard.iter().cloned());
    library.extend(unrelated);
    let mut members = vec![anchor];
    members.extend(loved_unheard);
    let worlds = [LibraryWorld::new("Loved", members)];
    let stats = stats_map([("anchor", stats(15, 15, 0, NOW - 200 * DAY))]);
    let day0 = |_: i64| 0;
    let result = build_with(&library, &stats, &[], NOW, &worlds, &day0, |_| {});
    let never = card_ids(section(&result, NeverPlayed).unwrap());
    assert!(
        never.iter().any(|id| id.starts_with("inWorld")),
        "expected taste-matched unheard picks: {never:?}"
    );
}

#[test]
fn never_played_rotation_window_caps_a_prolific_loved_world_artist_so_eight_cards_survive() {
    let anchor = added("anchor", "LovedAnchor", NOW - 400 * DAY);
    let prolific: Vec<_> = (1..=30)
        .map(|i| added(&format!("prolific{i}"), "OneArtist", NOW - 300 * DAY))
        .collect();
    let diverse: Vec<_> = (1..=12)
        .map(|i| {
            added(
                &format!("diverse{i}"),
                &format!("OtherArtist{i}"),
                NOW - (100 + i) * DAY,
            )
        })
        .collect();
    let mut library = vec![anchor.clone()];
    library.extend(prolific.iter().cloned());
    library.extend(diverse);
    let mut members = vec![anchor];
    members.extend(prolific);
    let worlds = [LibraryWorld::new("Loved", members)];
    let stats = stats_map([("anchor", stats(20, 20, 0, NOW - 200 * DAY))]);
    let day0 = |_: i64| 0;
    let result = build_with(&library, &stats, &[], NOW, &worlds, &day0, |_| {});
    let cards = &section(&result, NeverPlayed).unwrap().cards;
    assert_eq!(
        cards.len(),
        ROW_LIMIT,
        "prolific artist must not starve Never played below 8 cards"
    );
    assert!(
        cards
            .iter()
            .filter(|c| c.track.artist.as_deref() == Some("OneArtist"))
            .count()
            <= MAX_PER_ARTIST
    );
}
