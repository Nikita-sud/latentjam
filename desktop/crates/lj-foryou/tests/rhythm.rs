// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `ForYouRhythmTest.kt`, ported: the timing rules, pinned. These decide when a section may claim
//! something about the listener ("your mornings", "on repeat"), so the gates matter as much as
//! the picks.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use lj_foryou::rhythm::{self, Binge, ForYouDaypart, DAYPART_FRESH_SLOTS};
use lj_foryou::Stats;
use lj_history::types::{ListenEvent, TrackStats};
use lj_smart::cluster::LibraryWorld;
use lj_smart::TrackDescriptor;

const HOUR: i64 = 60 * 60 * 1000;
const DAY: i64 = 24 * HOUR;
const NOW: i64 = 1_000_000_000_000;

fn track(id: &str) -> TrackDescriptor {
    track_by(id, Some("A"))
}

fn track_by(id: &str, artist: Option<&str>) -> TrackDescriptor {
    TrackDescriptor {
        title: Some(format!("T{id}")),
        artist: artist.map(str::to_owned),
        ..TrackDescriptor::new(id)
    }
}

fn event(id: &str, at: i64) -> Arc<ListenEvent> {
    event_with(id, at, true, false)
}

fn event_with(id: &str, at: i64, completed: bool, skipped: bool) -> Arc<ListenEvent> {
    Arc::new(ListenEvent::new(
        id,
        at,
        60_000,
        Some(120_000),
        completed,
        skipped,
    ))
}

fn stats(plays: i32, completions: i32, last_played_at_ms: i64) -> TrackStats {
    TrackStats::new(
        plays,
        completions,
        0,
        i64::from(plays) * 60_000,
        last_played_at_ms,
    )
}

fn plays(n: i32) -> TrackStats {
    stats(n, n, 0)
}

fn stats_of(entries: &[(&str, TrackStats)]) -> Stats {
    entries.iter().map(|(id, s)| (Arc::from(*id), *s)).collect()
}

fn world(name: &str, tracks: Vec<TrackDescriptor>) -> LibraryWorld {
    LibraryWorld::new(name, tracks)
}

/// Hour of day is the epoch hour modulo 24, so tests pick the daypart by timestamp.
fn hour_of(ms: i64) -> i32 {
    ((ms / HOUR) % 24) as i32
}

fn at_hour(day_index: i64, hour_of_day: i64) -> i64 {
    day_index * DAY + hour_of_day * HOUR
}

fn by_id(tracks: &[TrackDescriptor]) -> HashMap<&str, &TrackDescriptor> {
    tracks.iter().map(|t| (t.id.as_str(), t)).collect()
}

fn ids(row: &[&TrackDescriptor]) -> Vec<String> {
    row.iter().map(|t| t.id.clone()).collect()
}

fn named(prefix: &str, n: usize) -> Vec<TrackDescriptor> {
    (1..=n).map(|i| track(&format!("{prefix}{i}"))).collect()
}

/// The proven tracks' morning plays: the i-th track (from 0) played i+1 times, one per day at 7.
fn ladder(proven: &[TrackDescriptor]) -> Vec<Arc<ListenEvent>> {
    proven
        .iter()
        .enumerate()
        .flat_map(|(index, t)| (0..=index as i64).map(move |n| event(&t.id, at_hour(n, 7))))
        .collect()
}

fn morning(events: &[Arc<ListenEvent>]) -> HashMap<Arc<str>, rhythm::DaypartAffinity> {
    rhythm::daypart_affinity(events, ForYouDaypart::Morning, &hour_of)
}

#[derive(Default)]
struct Row<'a> {
    cooled: HashSet<&'a str>,
    recently: HashSet<&'a str>,
    ignored: HashMap<&'a str, i64>,
    far: Option<&'a TrackDescriptor>,
}

fn row<'a>(
    affinity: &HashMap<Arc<str>, rhythm::DaypartAffinity>,
    by_id: &HashMap<&'a str, &'a TrackDescriptor>,
    worlds: &'a [LibraryWorld],
    stats: &Stats,
    day_index: i64,
    extra: &Row<'a>,
) -> Vec<&'a TrackDescriptor> {
    rhythm::daypart_row(
        affinity,
        by_id,
        worlds,
        stats,
        &HashSet::new(),
        day_index,
        &extra.cooled,
        &extra.recently,
        &extra.ignored,
        extra.far,
    )
}

#[test]
fn daypart_boundaries_match_the_published_phases() {
    use ForYouDaypart::*;
    for (hour, want) in [
        (0, Night),
        (5, Night),
        (6, Morning),
        (11, Morning),
        (12, Day),
        (17, Day),
        (18, Evening),
        (23, Evening),
    ] {
        assert_eq!(rhythm::daypart_of(hour), want, "hour {hour}");
    }
}

#[test]
fn daypart_affinity_counts_only_its_own_phase_and_ignores_skips() {
    let events = vec![
        event("m", at_hour(0, 7)),
        event("m", at_hour(1, 8)),
        event("e", at_hour(0, 20)),
        event_with("skipped", at_hour(2, 7), false, true),
    ];
    let affinity = morning(&events);
    assert_eq!(affinity.keys().map(|k| &**k).collect::<Vec<_>>(), vec!["m"]);
    assert_eq!(affinity["m"].plays, 2);
    // Completions count double in the ranking weight.
    assert_eq!(affinity["m"].weight, 4);
}

#[test]
fn daypart_row_blends_proven_with_unheard_from_the_same_worlds() {
    let proven = named("p", 8);
    let unheard = named("u", 6);
    let all: Vec<TrackDescriptor> = proven.iter().chain(&unheard).cloned().collect();
    let by_id = by_id(&all);
    let affinity = morning(&ladder(&proven));
    let stats: Stats = proven
        .iter()
        .map(|t| (Arc::from(t.id.as_str()), plays(3)))
        .collect();
    let worlds = [world(
        "W",
        proven[..2].iter().chain(&unheard).cloned().collect(),
    )];
    let row = ids(&row(&affinity, &by_id, &worlds, &stats, 0, &Row::default()));
    assert!(!row.is_empty());
    assert_eq!(
        row.iter().filter(|id| id.starts_with('u')).count(),
        DAYPART_FRESH_SLOTS
    );
    // Sandwich: opens on a proven track, and no two unheard tracks sit together while anchors
    // remain.
    assert!(row[0].starts_with('p'));
    for index in 0..row.len() - 1 {
        if row[index].starts_with('u') && row[index + 1].starts_with('u') {
            assert!(
                row[index + 1..].iter().all(|id| id.starts_with('u')),
                "unheard pair before anchors ran out at {index} in {row:?}"
            );
        }
    }
}

#[test]
fn daypart_row_rotates_across_days() {
    let proven = named("p", 20);
    let by_id = by_id(&proven);
    let events: Vec<_> = proven
        .iter()
        .enumerate()
        .flat_map(|(index, t)| (0..=index as i64).map(move |n| event(&t.id, at_hour(n % 5, 9))))
        .collect();
    let affinity = morning(&events);
    let stats: Stats = proven
        .iter()
        .map(|t| (Arc::from(t.id.as_str()), plays(2)))
        .collect();
    let day0 = ids(&row(&affinity, &by_id, &[], &stats, 0, &Row::default()));
    let day1 = ids(&row(&affinity, &by_id, &[], &stats, 1, &Row::default()));
    assert_ne!(day0, day1, "the row must not be identical day after day");
}

fn artists_of(map: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
    let map: HashMap<String, String> = map
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    move |id| map.get(id).cloned()
}

fn lower(s: &str) -> String {
    lj_library::kt::lowercase(s)
}

#[test]
fn binge_requires_volume_share_and_lift() {
    // A steady long-term artist: high volume every week, no lift — not a phase.
    let steady: Vec<_> = (0..28)
        .flat_map(|d| (0..3).map(move |n| event(&format!("steady{n}"), NOW - d * DAY + n * HOUR)))
        .collect();
    let artists = artists_of(&[
        ("steady0", "Steady"),
        ("steady1", "Steady"),
        ("steady2", "Steady"),
        ("new0", "New"),
        ("new1", "New"),
        ("new2", "New"),
        ("new3", "New"),
    ]);
    assert_eq!(
        rhythm::current_binge(&steady, NOW, &artists, &lower, None),
        None,
        "constant listening is taste, not a phase"
    );
    // A new artist spiking this week: 12 plays, zero baseline — the strongest phase signal.
    let mut spike = steady.clone();
    spike.extend((0..12).map(|n| event(&format!("new{}", n % 4), NOW - (n % 6) * DAY + n * HOUR)));
    let binge = rhythm::current_binge(&spike, NOW, &artists, &lower, None).expect("a phase");
    assert_eq!(binge.artist_name, "New");
}

fn kanno() -> Binge {
    Binge {
        artist_key: "kanno".into(),
        artist_name: "Kanno".into(),
        recent_plays: 12,
    }
}

#[test]
fn binge_deep_cuts_prefer_the_worlds_the_phase_actually_touched() {
    let played = track_by("played", Some("Kanno"));
    let same_world = track_by("same-world", Some("Kanno"));
    let other_world = track_by("other-world", Some("Kanno"));
    let library = vec![played.clone(), same_world.clone(), other_world.clone()];
    let events = vec![event("played", NOW - DAY)];
    let worlds = [
        world("phase", vec![played.clone(), same_world]),
        world("elsewhere", vec![other_world]),
    ];
    let cuts = rhythm::binge_deep_cuts(
        &kanno(),
        &library,
        &events,
        &stats_of(&[("played", stats(12, 12, NOW - DAY))]),
        &worlds,
        NOW,
        &HashSet::new(),
        &HashSet::new(),
        &lower,
    );
    assert_eq!(ids(&cuts), vec!["same-world", "other-world"]);
}

#[test]
fn binge_deep_cuts_put_strangers_ahead_of_cooled_repeats() {
    let played = track_by("played", Some("Kanno"));
    // The cooled cut leads the fit order, so the row used to open on yesterday's repeat.
    let cooled = track_by("a-cooled", Some("Kanno"));
    let strangers: Vec<_> = (1..=3)
        .map(|i| track_by(&format!("b-new{i}"), Some("Kanno")))
        .collect();
    let mut library = vec![played, cooled];
    library.extend(strangers.iter().cloned());
    let stats = stats_of(&[("played", stats(12, 12, NOW - DAY))]);
    let events = vec![event("played", NOW - DAY)];
    let cuts = rhythm::binge_deep_cuts(
        &kanno(),
        &library,
        &events,
        &stats,
        &[],
        NOW,
        &HashSet::new(),
        &HashSet::from(["a-cooled"]),
        &lower,
    );
    assert_eq!(ids(&cuts), vec!["b-new1", "b-new2", "b-new3", "a-cooled"]);
    // With nothing but repeats left the row still fills from the cooling tail.
    let all_cooling = rhythm::binge_deep_cuts(
        &kanno(),
        &library,
        &events,
        &stats,
        &[],
        NOW,
        &HashSet::new(),
        &HashSet::from(["a-cooled", "b-new1", "b-new2", "b-new3"]),
        &lower,
    );
    assert_eq!(
        ids(&all_cooling),
        vec!["a-cooled", "b-new1", "b-new2", "b-new3"]
    );
}

#[test]
fn wildcard_comes_from_a_loved_dormant_world_and_rotates() {
    let worlds = [
        world(
            "dormant",
            vec![track("anchor"), track("gem1"), track("gem2")],
        ),
        world("hot", vec![track("recent-fav"), track("recent-gem")]),
    ];
    let stats = stats_of(&[
        ("anchor", stats(9, 9, NOW - 45 * DAY)),
        ("recent-fav", stats(9, 9, NOW - DAY)),
    ]);
    let none = HashSet::new();
    let pick = rhythm::wildcard(&worlds, &stats, NOW, &none, 0, &none).expect("a pick");
    // Only the dormant loved world qualifies; the hot world was touched yesterday.
    assert!(pick.pick.id.starts_with("gem"));
    assert_eq!(pick.anchor.id, "anchor");
    let next_day = rhythm::wildcard(&worlds, &stats, NOW + DAY, &none, 1, &none).expect("a pick");
    assert_ne!(
        pick.pick.id, next_day.pick.id,
        "the wildcard must rotate day to day"
    );
}

#[test]
fn wildcard_stays_silent_without_proven_love() {
    let worlds = [world("visited", vec![track("once"), track("unheard")])];
    let stats = stats_of(&[("once", stats(2, 2, NOW - 60 * DAY))]);
    let none = HashSet::new();
    assert!(rhythm::wildcard(&worlds, &stats, NOW, &none, 0, &none).is_none());
}

#[test]
fn cooled_offers_yield_their_slots_to_strangers() {
    let proven = named("p", 8);
    let unheard = named("u", 6);
    let all: Vec<TrackDescriptor> = proven.iter().chain(&unheard).cloned().collect();
    let by_id = by_id(&all);
    let affinity = morning(&ladder(&proven));
    let stats: Stats = proven
        .iter()
        .map(|t| (Arc::from(t.id.as_str()), plays(3)))
        .collect();
    let worlds = [world(
        "W",
        proven[..2].iter().chain(&unheard).cloned().collect(),
    )];
    let hot: Vec<String> = ids(&row(&affinity, &by_id, &worlds, &stats, 0, &Row::default()))
        .into_iter()
        .filter(|id| id.starts_with('u'))
        .collect();
    let extra = Row {
        cooled: hot.iter().map(String::as_str).collect(),
        ..Row::default()
    };
    let next: Vec<String> = ids(&row(&affinity, &by_id, &worlds, &stats, 0, &extra))
        .into_iter()
        .filter(|id| id.starts_with('u'))
        .collect();
    let strangers: HashSet<String> = unheard
        .iter()
        .map(|t| t.id.clone())
        .filter(|id| !hot.contains(id))
        .collect();
    let lead: HashSet<String> = next.iter().take(strangers.len()).cloned().collect();
    assert_eq!(
        lead, strangers,
        "the strangers must occupy the earliest fresh slots in {next:?}"
    );
}

#[test]
fn sandwich_opens_familiar_and_separates_discoveries() {
    let known = named("k", 3);
    let unknown = named("n", 3);
    let stats: Stats = known
        .iter()
        .enumerate()
        .map(|(i, t)| (Arc::from(t.id.as_str()), plays(3 - i as i32)))
        .collect();
    let input: Vec<&TrackDescriptor> = unknown.iter().chain(&known).collect();
    let ordered = ids(&rhythm::familiarity_sandwich(&input, &stats, None));
    assert_eq!(ordered[0], "k1");
    for pair in ordered.windows(2) {
        assert!(
            stats.contains_key(pair[0].as_str()) || stats.contains_key(pair[1].as_str()),
            "two unheard tracks adjacent in {ordered:?}"
        );
    }
}

#[test]
fn a_phase_is_named_after_its_artist_not_after_a_collaboration_credit() {
    let primary = |s: &str| {
        let l = lower(s);
        match l.find(" feat.") {
            Some(i) => l[..i].to_owned(),
            None => l,
        }
    };
    let artists = artists_of(&[("solo", "New"), ("duet", "New feat. Guest"), ("old", "Old")]);
    // Newest first; the oldest listen of the week is the collaboration.
    let mut events: Vec<_> = (0..11).map(|n| event("solo", NOW - n * HOUR)).collect();
    events.push(event("duet", NOW - 5 * DAY));
    events.push(event("old", NOW - 30 * DAY));
    let name = |events: &[Arc<ListenEvent>],
                artists: &dyn Fn(&str) -> Option<String>,
                key: &dyn Fn(&str) -> String| {
        rhythm::current_binge(events, NOW, artists, key, None).map(|b| b.artist_name)
    };
    assert_eq!(name(&events, &artists, &primary).as_deref(), Some("New"));
    // A week of collaborations only still names the artist they share.
    let mut duets: Vec<_> = (0..12).map(|n| event("duet", NOW - n * HOUR)).collect();
    duets.push(event("old", NOW - 30 * DAY));
    assert_eq!(name(&duets, &artists, &primary).as_deref(), Some("New"));
    // A band whose name the key cuts keeps its whole name.
    let band = artists_of(&[("solo", "Sleeping with Sirens"), ("old", "Old")]);
    let mut band_week: Vec<_> = (0..12).map(|n| event("solo", NOW - n * HOUR)).collect();
    band_week.push(event("old", NOW - 30 * DAY));
    let cut_with = |s: &str| {
        let l = lower(s);
        match l.find(" with ") {
            Some(i) => l[..i].to_owned(),
            None => l,
        }
    };
    assert_eq!(
        name(&band_week, &band, &cut_with).as_deref(),
        Some("Sleeping with Sirens")
    );
}

#[test]
fn a_phase_needs_two_weeks_of_history_before_it() {
    let artists = artists_of(&[("new0", "New"), ("old", "Old")]);
    let week: Vec<_> = (0..12)
        .map(|n| event("new0", NOW - (n % 6) * DAY + n * HOUR))
        .collect();
    // First week of the log: the row stays silent until there is a baseline to rise above.
    assert_eq!(
        rhythm::current_binge(&week, NOW, &artists, &lower, None),
        None
    );
    // A heavy listener's newest events can all fall inside one week; the log start says older.
    assert_eq!(
        rhythm::current_binge(&week, NOW, &artists, &lower, Some(NOW - 60 * DAY))
            .map(|b| b.artist_name),
        Some("New".to_owned())
    );
    let mut with_history = week.clone();
    with_history.push(event("old", NOW - 30 * DAY));
    assert_eq!(
        rhythm::current_binge(&with_history, NOW, &artists, &lower, None).map(|b| b.artist_name),
        Some("New".to_owned())
    );
}

#[test]
fn demotion_keeps_the_ranking_and_never_removes() {
    let ordered = vec!["a", "b", "c", "d"];
    let days = |map: &'static [(&'static str, i64)]| {
        move |x: &str| map.iter().find(|(k, _)| *k == x).map(|(_, d)| *d)
    };
    assert_eq!(
        rhythm::demote_ignored(ordered.clone(), days(&[("a", 5), ("c", 5)])),
        vec!["b", "d", "a", "c"]
    );
    assert_eq!(rhythm::demote_ignored(ordered.clone(), days(&[])), ordered);
    // All shown recently: they take turns, the one that has waited longest leads.
    assert_eq!(
        rhythm::demote_ignored(ordered, days(&[("a", 6), ("b", 9), ("c", 5), ("d", 8)])),
        vec!["c", "a", "d", "b"]
    );
}

#[test]
fn an_unheard_track_retires_after_three_ignored_days_and_comes_back() {
    assert_eq!(rhythm::retired_until(&[1, 2]), None);
    assert_eq!(rhythm::retired_until(&[1, 2, 5]), Some(65));
    // Shown again during its retirement counts nothing; after it, three more days retire it again.
    assert_eq!(rhythm::retired_until(&[1, 2, 5, 30, 70, 71, 72]), Some(132));
    assert_eq!(rhythm::retired_until(&[5, 2, 2, 1]), Some(65));
}

#[test]
fn daypart_row_keeps_yesterday_and_ignored_tracks_out_of_the_lead() {
    let proven = named("p", 8);
    let unheard = named("u", 6);
    let all: Vec<TrackDescriptor> = proven.iter().chain(&unheard).cloned().collect();
    let by_id = by_id(&all);
    // p8 is the phase's strongest track (most plays), p7 the next.
    let affinity = morning(&ladder(&proven));
    let stats: Stats = proven
        .iter()
        .map(|t| (Arc::from(t.id.as_str()), plays(3)))
        .collect();
    let worlds = [world(
        "W",
        proven[..2].iter().chain(&unheard).cloned().collect(),
    )];
    let make = |extra: Row<'_>| ids(&row(&affinity, &by_id, &worlds, &stats, 0, &extra));
    assert_eq!(make(Row::default())[0], "p8");
    // Played yesterday: memory, not a pick for this morning.
    let recent = make(Row {
        recently: HashSet::from(["p8"]),
        ..Row::default()
    });
    assert!(!recent.contains(&"p8".to_owned()));
    // Shown and not played: it steps out of the lead, not out of the row.
    let demoted = make(Row {
        ignored: HashMap::from([("p8", 1)]),
        ..Row::default()
    });
    assert_eq!(demoted[0], "p7");
    assert!(demoted.contains(&"p8".to_owned()));
}

#[test]
fn the_far_pick_takes_the_last_discovery_slot() {
    let proven = named("p", 8);
    let unheard = named("u", 6);
    let far = track("far");
    let all: Vec<TrackDescriptor> = proven
        .iter()
        .chain(&unheard)
        .chain([&far])
        .cloned()
        .collect();
    let by_id = by_id(&all);
    let affinity = morning(&ladder(&proven));
    let stats: Stats = proven
        .iter()
        .map(|t| (Arc::from(t.id.as_str()), plays(3)))
        .collect();
    let worlds = [world(
        "W",
        proven[..2].iter().chain(&unheard).cloned().collect(),
    )];
    let far_ref = by_id["far"];
    let row = ids(&row(
        &affinity,
        &by_id,
        &worlds,
        &stats,
        0,
        &Row {
            far: Some(far_ref),
            ..Row::default()
        },
    ));
    let discoveries: Vec<&String> = row.iter().filter(|id| !id.starts_with('p')).collect();
    assert_eq!(discoveries.len(), DAYPART_FRESH_SLOTS);
    assert_eq!(discoveries.last().map(|s| s.as_str()), Some("far"));
}

#[test]
fn the_far_pick_never_takes_the_first_discovery_slot() {
    let proven = named("p", 8);
    let far = track("far");
    let all: Vec<TrackDescriptor> = proven.iter().chain([&far]).cloned().collect();
    let by_id = by_id(&all);
    let affinity = morning(&ladder(&proven));
    let stats: Stats = proven
        .iter()
        .map(|t| (Arc::from(t.id.as_str()), plays(3)))
        .collect();
    let row = ids(&row(
        &affinity,
        &by_id,
        &[],
        &stats,
        0,
        &Row {
            far: Some(by_id["far"]),
            ..Row::default()
        },
    ));
    assert!(
        !row.contains(&"far".to_owned()),
        "far pick shown without a time-of-day pick: {row:?}"
    );
}

#[test]
fn daypart_row_draws_fresh_picks_round_robin_across_matching_worlds() {
    let proven1: Vec<_> = (1..=6).map(|i| track(&format!("p1-{i}"))).collect();
    let proven2: Vec<_> = (1..=2).map(|i| track(&format!("p2-{i}"))).collect();
    let u1 = named("w1u", 4);
    let u2 = named("w2u", 4);
    let all: Vec<TrackDescriptor> = proven1
        .iter()
        .chain(&proven2)
        .chain(&u1)
        .chain(&u2)
        .cloned()
        .collect();
    let by_id = by_id(&all);
    let mut events: Vec<_> = proven1
        .iter()
        .flat_map(|t| (0..4).map(move |n| event(&t.id, at_hour(n, 7))))
        .collect();
    events.extend(
        proven2
            .iter()
            .flat_map(|t| (0..2).map(move |n| event(&t.id, at_hour(n, 7)))),
    );
    let stats: Stats = proven1
        .iter()
        .chain(&proven2)
        .map(|t| (Arc::from(t.id.as_str()), plays(4)))
        .collect();
    let worlds = [
        world("Top", proven1.iter().chain(&u1).cloned().collect()),
        world("Second", proven2.iter().chain(&u2).cloned().collect()),
    ];
    let row = ids(&row(
        &morning(&events),
        &by_id,
        &worlds,
        &stats,
        0,
        &Row::default(),
    ));
    assert!(
        row.iter().any(|id| id.starts_with("w1u")),
        "expected top world fresh pick in {row:?}"
    );
    assert!(
        row.iter().any(|id| id.starts_with("w2u")),
        "expected second world fresh pick in {row:?}"
    );
}
