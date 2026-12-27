// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `ListeningInsightsTest.kt`.
//!
//! Not ported (they build SMART's real `PersonalModel`, which belongs to the SMART port):
//! `strongLinksCountOwnPicksAcrossSessions`, `repeatedAcceptedContinuationsMakeALink`,
//! `linksWithinOneSessionDoNotQualify`, `smartPlacedLinksShowMarkedAndOwnOnesStayUnmarked`,
//! `skippingASmartPlacedLinkEmptiesIt`, `albumAndPlaylistOrderDoNotFillTheCard`,
//! `skipsWeakenALink`. In their place, the `personal_*` tests below check `habits`' side of the
//! contract with a fake [PersonalLinks].

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use lj_history::insights::{
    civil_year_month, habits as insights_habits, period as insights_period, ActivityScale,
    DecadePlays, HabitInsights, InsightsOptions, PeriodInsights, PersonalLink, PersonalLinks,
    RepeatRow, StatsPlaylist,
};
use lj_history::normalization::normalize;
use lj_history::time::{utc_time_point, LocalTimePoint};
use lj_history::types::{ListenEvent, ListenOrigin, ListenStart, TrackDescriptor, TrackId};

const MINUTE: i64 = 60_000;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;
const TODAY: i64 = 1_000;
const NOW: i64 = TODAY * DAY + 20 * HOUR;

fn utc(ms: i64) -> LocalTimePoint {
    utc_time_point(ms)
}

/// Tracks "<artist>-<album>-<n>"; tracks whose id starts with "gone" are no longer in the library.
fn catalog(id: &TrackId) -> Option<TrackDescriptor> {
    if id.as_str().starts_with("gone") {
        return None;
    }
    let parts: Vec<&str> = id.as_str().split('-').collect();
    let notag = parts.first() == Some(&"notag");
    Some(TrackDescriptor {
        id: id.clone(),
        title: Some(id.as_str().to_owned()),
        artist: parts.first().map(|p| p.to_uppercase()),
        album: parts
            .get(1)
            .filter(|it| **it != "x")
            .map(|it| (*it).to_owned()),
        genre: if notag { None } else { Some("Rock".to_owned()) },
        year: if notag { None } else { Some(1994) },
        track_number: parts.get(2).and_then(|it| it.parse().ok()),
        ..TrackDescriptor::default()
    })
}

/// The Kotlin `play(...)` helper with its defaults, as a builder.
#[derive(Clone)]
struct Play {
    track: String,
    at_ms: i64,
    start: Option<ListenStart>,
    skipped: bool,
    completed: Option<bool>,
    shuffle_mode: Option<&'static str>,
    smart_position: Option<i32>,
    legacy: bool,
    listened_ms: Option<i64>,
    parent: Option<String>,
}

fn play(track: &str, at_ms: i64) -> Play {
    Play {
        track: track.to_owned(),
        at_ms,
        start: Some(ListenStart::AutoAdvance),
        skipped: false,
        completed: None,
        shuffle_mode: None,
        smart_position: None,
        legacy: false,
        listened_ms: None,
        parent: None,
    }
}

impl Play {
    fn start(mut self, start: ListenStart) -> Self {
        self.start = Some(start);
        self
    }
    fn skipped(mut self, skipped: bool) -> Self {
        self.skipped = skipped;
        self
    }
    fn shuffle(mut self, mode: &'static str) -> Self {
        self.shuffle_mode = Some(mode);
        self
    }
    fn smart(mut self, position: Option<i32>) -> Self {
        self.smart_position = position;
        self
    }
    fn legacy(mut self) -> Self {
        self.legacy = true;
        self
    }
    fn parent(mut self, parent: &str) -> Self {
        self.parent = Some(parent.to_owned());
        self
    }

    fn event(&self) -> ListenEvent {
        let listened = self
            .listened_ms
            .unwrap_or(if self.skipped { 10_000 } else { 3 * MINUTE });
        let completed = self.completed.unwrap_or(!self.skipped);
        let mut event = ListenEvent::new(
            self.track.as_str(),
            self.at_ms,
            listened,
            Some(200_000),
            completed,
            self.skipped,
        );
        if let Some(mode) = self.shuffle_mode {
            event = event.with_shuffle_mode(mode);
        }
        if !self.legacy {
            event.listened_ms = Some(listened);
            event.origin = Some(ListenOrigin::new(
                self.start,
                self.smart_position,
                self.parent.as_deref(),
            ));
        }
        event
    }
}

fn day_at(days_ago: i64) -> i64 {
    day_at_hm(days_ago, 9, 0)
}

fn day_at_m(days_ago: i64, minute_offset: i64) -> i64 {
    day_at_hm(days_ago, 9, minute_offset)
}

fn day_at_hm(days_ago: i64, hour_of_day: i64, minute_offset: i64) -> i64 {
    (TODAY - days_ago) * DAY + hour_of_day * HOUR + minute_offset * MINUTE
}

fn cat(plays: &[Vec<Play>]) -> Vec<Play> {
    plays.concat()
}

fn events_of(plays: &[Play]) -> Vec<Arc<ListenEvent>> {
    plays.iter().map(|p| Arc::new(p.event())).collect()
}

/// The library the tests' catalog function describes, over the tracks the log names.
fn library(
    plays: &[Play],
    describe: &dyn Fn(&TrackId) -> Option<TrackDescriptor>,
) -> HashMap<TrackId, TrackDescriptor> {
    let mut map = HashMap::new();
    for p in plays {
        let id = TrackId::new(&p.track);
        if let Some(descriptor) = describe(&id) {
            map.insert(id, descriptor);
        }
    }
    map
}

fn habits_full(
    plays: &[Play],
    library_size: i32,
    playlists: &[StatsPlaylist],
    personal: Option<&dyn PersonalLinks>,
) -> HabitInsights {
    let mut options = InsightsOptions::new(&utc);
    options.playlists = playlists;
    options.personal = personal;
    insights_habits(
        &normalize(&events_of(plays), NOW),
        &library(plays, &catalog),
        library_size,
        NOW,
        &options,
    )
}

fn habits(plays: &[Play]) -> HabitInsights {
    habits_full(plays, 100, &[], None)
}

fn period(plays: &[Play], since_days: Option<i64>) -> PeriodInsights {
    insights_period(
        &normalize(&events_of(plays), NOW),
        &library(plays, &catalog),
        since_days.map(|it| NOW - it * DAY),
        NOW,
        &InsightsOptions::new(&utc),
    )
}

/// One session: [from] picked, then [to] started as [start] four minutes later (Kotlin `step` with
/// its defaults: started by a pick, shuffle "ON", not skipped, at 9 o'clock).
fn step(days_ago: i64, from: &str, to: &str, hour_of_day: i64) -> Vec<Play> {
    vec![
        play(from, day_at_hm(days_ago, hour_of_day, 0))
            .start(ListenStart::UserPick)
            .shuffle("ON"),
        play(to, day_at_hm(days_ago, hour_of_day, 4))
            .start(ListenStart::UserPick)
            .shuffle("ON"),
    ]
}

fn repeat_track_ids(result: &HabitInsights) -> Vec<String> {
    result
        .on_repeat
        .iter()
        .filter_map(|row| match row {
            RepeatRow::Track { track_id, .. } => Some(track_id.as_str().to_owned()),
            RepeatRow::Playlist { .. } => None,
        })
        .collect()
}

fn has_playlist_row(result: &HabitInsights) -> bool {
    result
        .on_repeat
        .iter()
        .any(|row| matches!(row, RepeatRow::Playlist { .. }))
}

#[test]
fn on_repeat_ranks_by_days_with_a_play_not_by_loops() {
    let mut loops: Vec<Play> = (0..12)
        .map(|it| play("a-one-1", day_at_m(1, it * 4)))
        .collect();
    loops.push(play("a-one-1", day_at(2)));
    loops.push(play("a-one-1", day_at(3)));
    let steady: Vec<Play> = (0..6).map(|it| play("b-two-1", day_at(it * 2))).collect();
    let third: Vec<Play> = (0..4)
        .map(|it| play("c-three-1", day_at(it * 3 + 1)))
        .collect();
    let result = habits(&cat(&[loops, steady, third]));
    assert_eq!(
        vec!["b-two-1", "c-three-1", "a-one-1"],
        repeat_track_ids(&result)
    );
    let loop_row = result
        .on_repeat
        .iter()
        .rfind(|row| matches!(row, RepeatRow::Track { .. }))
        .unwrap();
    match loop_row {
        RepeatRow::Track { days, plays, .. } => {
            assert_eq!(3, *days);
            assert_eq!(14, *plays);
        }
        RepeatRow::Playlist { .. } => unreachable!(),
    }
    assert!(result.on_repeat_artists.is_empty());
}

#[test]
fn on_repeat_needs_two_days_and_keeps_one_track_per_album() {
    let one_day: Vec<Play> = (0..5)
        .map(|it| play("a-one-1", day_at_m(1, it * 4)))
        .collect();
    let album: Vec<Play> = (1..=3)
        .flat_map(|n| (0..3).map(move |it| play(&format!("b-two-{n}"), day_at_m(it + n, n))))
        .collect();
    let others: Vec<Play> = ["c-three-1", "d-four-1"]
        .iter()
        .flat_map(|id| (0..3).map(move |it| play(id, day_at(it * 2))))
        .collect();
    let result = habits(&cat(&[one_day, album, others]));
    let ids = repeat_track_ids(&result);
    assert!(!ids.contains(&"a-one-1".to_owned()));
    assert_eq!(1, ids.iter().filter(|it| it.starts_with("b-two")).count());
}

#[test]
fn shuffle_heavy_listeners_fall_back_to_artists() {
    // Forty different tracks of two artists, each played once: no track repeats, artists do.
    let events: Vec<Play> = (0..40)
        .map(|n| {
            let artist = if n % 2 == 0 { "a" } else { "b" };
            play(&format!("{artist}-x-{n}"), day_at_m(n % 20, n))
        })
        .collect();
    let result = habits(&events);
    assert!(repeat_track_ids(&result).is_empty());
    assert_eq!(
        HashSet::from(["A".to_owned(), "B".to_owned()]),
        result
            .on_repeat_artists
            .iter()
            .map(|it| it.artist.clone())
            .collect::<HashSet<_>>()
    );
    assert!(!result.on_repeat_locked);
}

#[test]
fn an_old_big_log_where_nothing_repeats_is_not_locked() {
    let events: Vec<Play> = (0..400)
        .map(|n| play(&format!("u{n}-x-{n}"), day_at(400 - n)))
        .collect();
    let result = habits(&events);
    assert!(repeat_track_ids(&result).is_empty() && result.on_repeat_artists.is_empty());
    assert!(!result.on_repeat_locked);
    assert!(!result.slipping_away_locked);
}

#[test]
fn a_fresh_log_locks_on_repeat_and_slipping_away() {
    let result = habits(&[play("a-one-1", day_at(2))]);
    assert!(result.on_repeat_locked);
    assert!(result.slipping_away_locked);
}

#[test]
fn streaks_count_only_days_with_a_play() {
    let events = vec![
        play("a-one-1", day_at(3)),
        play("a-one-1", day_at(2)).skipped(true),
        play("a-one-1", day_at(1)),
        play("a-one-1", day_at(0)),
    ];
    let result = habits(&events);
    assert_eq!(2, result.current_streak_days);
    assert_eq!(2, result.longest_streak_days);
    assert_eq!(3, result.play_days_last_week);
}

#[test]
fn slipping_away_is_a_chosen_favourite_not_started_for_two_months() {
    let favourite: Vec<Play> = (0..6)
        .map(|it| play("a-one-1", day_at(200 - it * 5)).start(ListenStart::UserPick))
        .collect();
    let smart_loved: Vec<Play> = (0..8)
        .map(|it| {
            play("b-two-1", day_at_m(200 - it * 5, 5))
                .shuffle("SMART")
                .smart(Some(2))
        })
        .collect();
    let legacy_smart: Vec<Play> = (0..8)
        .map(|it| {
            play("c-three-1", day_at(190 - it * 5))
                .shuffle("SMART")
                .legacy()
        })
        .collect();
    let repeat_one: Vec<Play> = (0..8)
        .map(|it| play("d-four-1", day_at(180 - it * 5)).start(ListenStart::Repeat))
        .collect();
    let mut skipped_recently: Vec<Play> = (0..6)
        .map(|it| play("e-five-1", day_at(200 - it * 5)).start(ListenStart::UserPick))
        .collect();
    skipped_recently.push(play("e-five-1", day_at(3)).skipped(true));
    let keeps_recording: Vec<Play> = (0..20)
        .map(|it| play(&format!("f-six-{it}"), day_at(it)))
        .collect();
    let result = habits(&cat(&[
        favourite,
        smart_loved,
        legacy_smart,
        repeat_one,
        skipped_recently,
        keeps_recording,
    ]));
    assert_eq!(
        vec!["a-one-1"],
        result
            .slipping_away
            .iter()
            .map(|it| it.track_id.as_str())
            .collect::<Vec<_>>()
    );
    assert_eq!(1, result.slipping_away.len());
    assert_eq!(6, result.slipping_away[0].chosen_plays);
}

#[test]
fn a_track_queued_by_hand_in_smart_mode_is_chosen_unless_skipped() {
    // Issue #24: Play next in SMART mode reached the log as a plain automatic advance.
    let queued: Vec<Play> = (0..6)
        .map(|it| {
            play("a-one-1", day_at(200 - it * 5))
                .start(ListenStart::Queued)
                .shuffle("SMART")
        })
        .collect();
    let queued_then_skipped: Vec<Play> = (0..6)
        .map(|it| {
            play("b-two-1", day_at_m(200 - it * 5, 5))
                .start(ListenStart::Queued)
                .shuffle("SMART")
                .skipped(true)
        })
        .collect();
    let smart_advanced: Vec<Play> = (0..6)
        .map(|it| play("c-three-1", day_at_m(200 - it * 5, 10)).shuffle("SMART"))
        .collect();
    let keeps_recording: Vec<Play> = (0..20)
        .map(|it| play(&format!("f-six-{it}"), day_at(it)))
        .collect();
    let result = habits(&cat(&[
        queued,
        queued_then_skipped,
        smart_advanced,
        keeps_recording,
    ]));
    assert_eq!(
        vec!["a-one-1"],
        result
            .slipping_away
            .iter()
            .map(|it| it.track_id.as_str())
            .collect::<Vec<_>>()
    );
    assert_eq!(1, result.slipping_away.len());
    assert_eq!(6, result.slipping_away[0].chosen_plays);
    // Queueing is not a pick-after-pick step: those stay the listener's direct picks.
    assert_eq!(0, result.pick_steps);
}

#[test]
fn slipping_away_waits_while_recording_was_paused() {
    let favourite: Vec<Play> = (0..6)
        .map(|it| play("a-one-1", day_at(200 - it * 5)).start(ListenStart::UserPick))
        .collect();
    let few_recent_days: Vec<Play> = (0..5)
        .map(|it| play(&format!("f-six-{it}"), day_at(it)))
        .collect();
    let result = habits(&cat(&[favourite, few_recent_days]));
    assert!(result.slipping_away.is_empty());
    assert!(!result.slipping_away_locked);
}

#[test]
fn a_year_ago_needs_the_whole_week_covered() {
    let year_ago: Vec<Play> = (0..3)
        .map(|it| play("a-one-1", day_at_m(365, it * 4)))
        .collect();
    assert!(habits(&year_ago).year_ago.is_empty());
    let covered = habits(&cat(&[vec![play("z-old-1", day_at(380))], year_ago]));
    assert_eq!(
        vec!["a-one-1"],
        covered
            .year_ago
            .iter()
            .map(|it| it.track_id.as_str())
            .collect::<Vec<_>>()
    );
}

#[test]
fn same_artist_picks_ignore_unknown_artists_and_need_thirty_steps() {
    let mut events: Vec<Play> = (0..31)
        .flat_map(|n| {
            let to = if n % 3 == 0 {
                format!("b-two-{n}")
            } else {
                format!("a-one-x{n}")
            };
            vec![
                play(&format!("a-one-{n}"), day_at(n)),
                play(&to, day_at_m(n, 4)).start(ListenStart::UserPick),
            ]
        })
        .collect();
    events.push(play("gone-1", day_at(40)));
    events.push(play("a-one-1", day_at_m(40, 4)).start(ListenStart::UserPick));
    let result = habits(&events);
    assert_eq!(31, result.pick_steps);
    assert_eq!(20, result.same_artist_picks);
    assert!(result.same_artist_shown());
    assert!(!habits(&events[..20]).same_artist_shown());
}

#[test]
fn a_smart_only_legacy_log_has_no_patterns_and_no_favourites() {
    let events: Vec<Play> = (0..600)
        .map(|n| {
            play(&format!("a-one-{}", n % 30), day_at(300 - n / 2))
                .shuffle("SMART")
                .legacy()
        })
        .collect();
    let result = habits(&events);
    assert_eq!(0, result.pick_steps);
    assert!(result.sequences.is_empty());
    assert!(result.slipping_away.is_empty());
    assert!(!result.slipping_away_locked);
}

#[test]
fn library_and_decades_use_available_tracks() {
    let events = vec![
        play("a-one-1", day_at(1)),
        play("a-one-1", day_at(2)),
        play("b-two-1", day_at(3)),
        play("gone-1", day_at(4)),
        play("c-three-1", day_at(5)).skipped(true),
    ];
    let result = habits_full(&events, 50, &[], None);
    assert_eq!(2, result.library_tracks_played);
    assert_eq!(50, result.library_size);
    assert_eq!(
        vec![DecadePlays {
            decade: 1990,
            plays: 3
        }],
        result.decades
    );

    let untagged = habits(&cat(&[
        events,
        (0..5)
            .map(|it| play(&format!("notag-x-{it}"), day_at(6)))
            .collect(),
    ]));
    assert!(untagged.decades.is_empty());
}

#[test]
fn new_and_familiar_split_plays_and_agree_with_the_counts() {
    let events = vec![
        play("a-one-1", day_at(60)),
        play("b-two-1", day_at(50)).skipped(true), // first event skipped: its first play comes later
        play("a-one-1", day_at(5)),
        play("b-two-1", day_at(4)),
        play("b-two-1", day_at(3)),
        play("c-three-1", day_at(2)),
        play("gone-1", day_at(1)),
    ];
    let result = period(&events, Some(30));
    assert_eq!(3, result.new_plays);
    assert_eq!(2, result.familiar_plays);
    assert_eq!(3, result.new_tracks);
    assert_eq!(2, result.new_artists); // b's first play is in the period; the gone track has no artist
    assert_eq!(4, result.played_tracks);
    assert_eq!(3, result.played_artists);
    assert!(result.burned_in);
    assert_eq!(None, result.previous_new_share); // the previous 30 days hold no play
}

#[test]
fn comparisons_wait_for_burn_in() {
    let events = vec![play("a-one-1", day_at(40)), play("a-one-1", day_at(1))];
    assert!(!period(&events, Some(30)).burned_in);
    assert_eq!(None, period(&events, Some(30)).previous_new_share);
    assert!(period(&events, Some(7)).burned_in);
    assert_eq!(
        Some(20),
        period(&[play("a-one-1", day_at(19))], Some(30)).log_days_inside_period
    );
}

#[test]
fn stuck_artists_need_burn_in_and_repeat_plays() {
    let old = play("z-old-1", day_at(200));
    let stuck: Vec<Play> = (0..6)
        .map(|it| play(&format!("n-new-{it}"), day_at(20 - it * 3)))
        .collect();
    let one_day: Vec<Play> = (0..6)
        .map(|it| play(&format!("o-once-{it}"), day_at_m(10, it * 4)))
        .collect();
    assert_eq!(
        vec!["N"],
        period(&cat(&[vec![old], stuck.clone(), one_day]), Some(30))
            .stuck_artists
            .iter()
            .map(|it| it.name.as_str())
            .collect::<Vec<_>>()
    );
    // A young log lists favourites, not discoveries.
    assert!(period(&stuck, Some(30)).stuck_artists.is_empty());
}

#[test]
fn sessions_skip_skip_only_runs_and_belong_to_their_first_start() {
    let mut events: Vec<Play> = (0..3)
        .flat_map(|session| {
            (0..3).map(move |it| play(&format!("a-one-{it}"), day_at_m(session + 1, it * 4)))
        })
        .collect();
    events.push(play("b-two-1", day_at_hm(1, 15, 0)).skipped(true));
    let result = period(&events, Some(7));
    let sessions = result.sessions.expect("sessions");
    assert_eq!(3, sessions.sessions);
    assert_eq!(3, sessions.median_plays);
    assert_eq!(9 * MINUTE, sessions.median_listened_ms);
    assert_eq!(None, period(&events[..6], Some(7)).sessions);
}

#[test]
fn hours_measure_listening_time_including_skips() {
    let result = period(
        &[
            play("a-one-1", day_at_hm(1, 7, 0)),
            play("a-one-1", day_at_hm(1, 22, 0)).skipped(true),
        ],
        Some(7),
    );
    assert_eq!(3 * MINUTE, result.listened_ms_by_hour[7]);
    assert_eq!(10_000i64, result.listened_ms_by_hour[22]);
}

#[test]
fn a_long_listen_counts_in_every_hour_it_went_on_through() {
    let long = |start: i64, listened: i64, from: i64, origin: Option<ListenOrigin>| {
        let mut event = ListenEvent::new(
            "a-one-1",
            start,
            from + listened,
            Some(6 * HOUR),
            false,
            false,
        );
        event.listened_ms = Some(listened);
        event.origin = origin;
        Arc::new(event)
    };
    let week = |events: &[Arc<ListenEvent>]| {
        let library: HashMap<TrackId, TrackDescriptor> = HashMap::new();
        insights_period(
            &normalize(events, NOW),
            &library,
            Some(NOW - 7 * DAY),
            NOW,
            &InsightsOptions::new(&utc),
        )
        .listened_ms_by_hour
    };
    let night = week(&[long(day_at_hm(1, 23, 30), 6 * HOUR, 0, None)]);
    assert_eq!(30 * MINUTE, night[23]);
    for (hour, heard) in night.iter().enumerate().take(5) {
        assert_eq!(HOUR, *heard, "hour {hour}");
    }
    assert_eq!(30 * MINUTE, night[5]);
    assert_eq!(6 * HOUR, night.iter().sum::<i64>());
    // Paused and gone on with hours later: one listen, heard at both times.
    let twice = week(&[
        long(day_at_hm(1, 8, 0), 30 * MINUTE, 0, None),
        long(
            day_at_hm(1, 13, 30),
            30 * MINUTE,
            30 * MINUTE,
            Some(ListenOrigin::default()),
        ),
    ]);
    assert_eq!(30 * MINUTE, twice[8]);
    assert_eq!(30 * MINUTE, twice[13]);
    assert_eq!(HOUR, twice.iter().sum::<i64>());
    // A length no listen has is walked through for a week; the rest stands in one hour.
    let absurd = week(&[long(day_at_hm(1, 8, 0), i64::MAX, 0, None)]);
    assert_eq!(7 * HOUR, absurd[7]);
    assert_eq!(i64::MAX - 7 * DAY + 7 * HOUR, absurd[8]);
}

#[test]
fn an_album_is_counted_as_the_library_files_it() {
    // One album, two credits on its tracks and no album artist: by itself the log would count two albums.
    let plays = cat(&[
        (0..3)
            .map(|it| play(&format!("a-one-{it}"), day_at_m(1, it * 4)))
            .collect(),
        (0..3)
            .map(|it| play(&format!("b-one-{it}"), day_at_m(2, it * 4)))
            .collect(),
    ]);
    let top = |album_of: &dyn Fn(&TrackDescriptor) -> Option<String>| {
        let mut options = InsightsOptions::new(&utc);
        options.album_of = album_of;
        insights_period(
            &normalize(&events_of(&plays), NOW),
            &library(&plays, &catalog),
            Some(NOW - 7 * DAY),
            NOW,
            &options,
        )
        .top_albums
    };
    assert_eq!(
        Some(2),
        period(&plays, Some(7)).top_albums.map(|it| it.len())
    );
    let filed = top(&|_| Some("the library's key for one".to_owned())).expect("albums");
    assert_eq!(
        vec!["one"],
        filed.iter().map(|it| it.name.as_str()).collect::<Vec<_>>()
    );
    assert_eq!(1, filed.len());
    assert_eq!(6, filed[0].plays);
}

#[test]
fn albums_and_genres_need_tags_on_most_plays() {
    let tagged: Vec<Play> = (0..4)
        .map(|it| play(&format!("a-one-{it}"), day_at_m(1, it * 4)))
        .collect();
    let untagged: Vec<Play> = (0..4)
        .map(|it| play(&format!("notag-x-{it}"), day_at_m(2, it * 4)))
        .collect();
    let mostly_tagged = period(&cat(&[tagged.clone(), untagged[..2].to_vec()]), Some(7));
    let albums = mostly_tagged.top_albums.as_ref().expect("albums");
    assert_eq!(
        vec!["one"],
        albums.iter().map(|it| it.name.as_str()).collect::<Vec<_>>()
    );
    assert_eq!(1, albums.len());
    assert_eq!(Some("A"), albums[0].subtitle.as_deref());
    assert_eq!(
        Some(vec!["Rock".to_owned()]),
        mostly_tagged
            .top_genres
            .map(|it| it.into_iter().map(|g| g.name).collect::<Vec<_>>())
    );
    assert_eq!(
        None,
        period(&cat(&[tagged[..2].to_vec(), untagged]), Some(7)).top_albums
    );
}

#[test]
fn top_artists_group_spellings_by_the_engine_key() {
    let custom = |id: &TrackId| {
        Some(TrackDescriptor {
            id: id.clone(),
            artist: Some(
                if id.as_str() == "1" {
                    "The  Band"
                } else {
                    "the band "
                }
                .to_owned(),
            ),
            ..TrackDescriptor::default()
        })
    };
    let events = vec![play("1", day_at(1)), play("2", day_at(2))];
    let result = insights_period(
        &normalize(&events_of(&events), NOW),
        &library(&events, &custom),
        None,
        NOW,
        &InsightsOptions::new(&utc),
    );
    assert_eq!(
        vec![2],
        result
            .top_artists
            .iter()
            .map(|it| it.plays)
            .collect::<Vec<_>>()
    );
}

#[test]
fn all_time_activity_picks_its_scale_from_the_log_span() {
    assert_eq!(
        ActivityScale::Day,
        period(&[play("a-one-1", day_at(30))], None).activity_scale
    );
    let months = period(
        &[play("a-one-1", day_at(100)), play("a-one-1", day_at(0))],
        None,
    );
    assert_eq!(ActivityScale::Month, months.activity_scale);
    assert_eq!(0, months.activity.last().unwrap().ago);
    assert_eq!(1, months.activity.last().unwrap().plays);
    assert!((4..=5).contains(&months.activity.len()));
    let years = period(
        &[play("a-one-1", day_at(1000)), play("a-one-1", day_at(0))],
        None,
    );
    assert_eq!(ActivityScale::Year, years.activity_scale);
    assert_eq!(1, years.activity.first().unwrap().plays);
    assert_eq!(1, years.activity.last().unwrap().plays);
}

fn gym() -> StatsPlaylist {
    StatsPlaylist {
        id: "playlist:gym".to_owned(),
        members: Some(
            (1..=12)
                .map(|it| TrackId::new(format!("p{it}-x-{it}")))
                .collect(),
        ),
    }
}

/// A twelve-track playlist played through every other day: each track repeats on its own too.
fn gym_days(days: &[i64], start: ListenStart, smart: Option<i32>) -> Vec<Play> {
    days.iter()
        .flat_map(|&days_ago| {
            (1..=12).map(move |n| {
                play(&format!("p{n}-x-{n}"), day_at_m(days_ago, n * 4))
                    .start(start)
                    .smart(smart)
                    .parent("playlist:gym")
            })
        })
        .collect()
}

#[test]
fn a_playlist_on_repeat_is_one_row_instead_of_its_tracks() {
    let own: Vec<Play> = (0..4)
        .map(|it| play("a-one-1", day_at(it * 3 + 1)))
        .collect();
    let gym = [gym()];
    let events = cat(&[
        gym_days(&[1, 3, 5, 7], ListenStart::AutoAdvance, None),
        own.clone(),
    ]);
    let result = habits_full(&events, 100, &gym, None);
    let rows = &result.on_repeat;
    assert_eq!(
        1,
        rows.iter()
            .filter(|row| matches!(row, RepeatRow::Playlist { .. }))
            .count()
    );
    match rows.first() {
        Some(RepeatRow::Playlist {
            playlist_id, days, ..
        }) => {
            assert_eq!("playlist:gym", playlist_id);
            assert_eq!(4, *days);
        }
        other => panic!("expected a playlist row first, got {other:?}"),
    }
    assert_eq!(vec!["a-one-1"], repeat_track_ids(&result));
    // Without the playlist the gym tracks would fill the list (two per unknown-album artist cap aside).
    assert!(habits(&events).on_repeat.len() > 2);
}

#[test]
fn smart_picks_and_queued_tracks_do_not_count_for_the_playlist() {
    let gym = [gym()];
    // SMART started from the playlist draws from the whole library: those plays are SMART's.
    let smart = gym_days(&[1, 3, 5, 7], ListenStart::AutoAdvance, Some(2));
    assert!(!has_playlist_row(&habits_full(&smart, 100, &gym, None)));
    // "Play next" into the playlist's queue keeps its source; a non-member is not the playlist's.
    let queued: Vec<Play> = (0..4)
        .map(|it| play("q-queued-1", day_at(it * 2 + 1)).parent("playlist:gym"))
        .collect();
    let result = habits_full(&queued, 100, &gym, None);
    assert!(!has_playlist_row(&result));
    assert_eq!(
        vec!["Q"],
        result
            .on_repeat_artists
            .iter()
            .map(|it| it.artist.as_str())
            .collect::<Vec<_>>()
    );
}

#[test]
fn an_abandoned_playlist_gives_at_most_two_slipping_away_rows() {
    let days: Vec<i64> = (120..=200).step_by(10).collect();
    let old = gym_days(&days, ListenStart::UserPick, None);
    let keeps_recording: Vec<Play> = (0..20)
        .map(|it| play(&format!("f-six-{it}"), day_at(it)))
        .collect();
    let events = cat(&[old, keeps_recording]);
    let result = habits_full(&events, 100, &[gym()], None);
    assert_eq!(2, result.slipping_away.len());
    assert_eq!(5, habits(&events).slipping_away.len());
}

#[test]
fn playlists_in_your_top_need_a_fifth_of_the_plays() {
    let from_gym = gym_days(&[1, 2], ListenStart::AutoAdvance, None);
    let own: Vec<Play> = (0..40)
        .map(|it| play(&format!("a-one-{it}"), day_at_m(3, it)))
        .collect();
    let gym = [gym()];
    let run = |plays: &[Play]| {
        let mut options = InsightsOptions::new(&utc);
        options.playlists = &gym;
        insights_period(
            &normalize(&events_of(plays), NOW),
            &library(plays, &catalog),
            Some(NOW - 7 * DAY),
            NOW,
            &options,
        )
    };
    let shown = run(&cat(&[from_gym.clone(), own.clone()]));
    let top = shown.top_playlists.expect("playlists");
    assert_eq!(
        vec!["playlist:gym"],
        top.iter().map(|it| it.name.as_str()).collect::<Vec<_>>()
    );
    assert_eq!(1, top.len());
    assert_eq!(24, top[0].plays);
    let few = run(&cat(&[from_gym[..5].to_vec(), own]));
    assert_eq!(None, few.top_playlists);
}

#[test]
fn genres_count_under_the_genre_the_app_derives() {
    let tagged = |id: &TrackId| {
        Some(TrackDescriptor {
            id: id.clone(),
            artist: Some("A".to_owned()),
            genre: Some(
                if id.as_str() == "1" {
                    "Rock; Pop"
                } else {
                    "Rock"
                }
                .to_owned(),
            ),
            ..TrackDescriptor::default()
        })
    };
    let events = vec![play("1", day_at(1)), play("2", day_at(2))];
    let history = normalize(&events_of(&events), NOW);
    let lib = library(&events, &tagged);
    let raw = insights_period(&history, &lib, None, NOW, &InsightsOptions::new(&utc));
    assert_eq!(Some(2), raw.top_genres.map(|it| it.len()));
    let mut options = InsightsOptions::new(&utc);
    // `substringBefore(';')`: the whole string when there is no ';'.
    options.genre_of = &|it| {
        it.genre
            .as_deref()
            .map(|g| g.split(';').next().unwrap_or(g).to_owned())
    };
    let split = insights_period(&history, &lib, None, NOW, &options);
    assert_eq!(
        Some(vec![("Rock".to_owned(), 2)]),
        split.top_genres.map(|it| it
            .into_iter()
            .map(|g| (g.name, g.plays))
            .collect::<Vec<_>>())
    );
}

#[test]
fn a_play_of_a_track_of_two_genres_counts_for_each_as_its_genre_pages_list_it() {
    let tagged = |id: &TrackId| {
        Some(TrackDescriptor {
            id: id.clone(),
            artist: Some("A".to_owned()),
            genre: Some(
                if id.as_str() == "1" {
                    "Electronic; Trip Hop; electronic"
                } else {
                    "Electronic"
                }
                .to_owned(),
            ),
            ..TrackDescriptor::default()
        })
    };
    let events = vec![play("1", day_at(1)), play("2", day_at(2))];
    let history = normalize(&events_of(&events), NOW);

    let genres_of = |it: &TrackDescriptor| {
        it.genre
            .clone()
            .unwrap_or_default()
            .split(';')
            .map(|g| g.trim().to_owned())
            .collect::<Vec<_>>()
    };
    let mut options = InsightsOptions::new(&utc);
    options.genres_of = Some(&genres_of);
    let insights = insights_period(&history, &library(&events, &tagged), None, NOW, &options);

    // Trip Hop's page lists track 1, and its plays are counted there; a genre named twice on one track is one.
    assert_eq!(
        Some(vec![
            ("Electronic".to_owned(), 2),
            ("Trip Hop".to_owned(), 1)
        ]),
        insights.top_genres.map(|it| it
            .into_iter()
            .map(|g| (g.name, g.plays))
            .collect::<Vec<_>>())
    );
}

#[test]
fn civil_months_match_the_calendar() {
    assert_eq!((1970, 1), civil_year_month(0));
    assert_eq!((2000, 2), civil_year_month(11_016)); // 2000-02-29
    assert_eq!((2026, 10), civil_year_month(20_745)); // 2026-10-19
    assert_eq!((1969, 12), civil_year_month(-1));
}

/// Issue #35: "Reyan, Melvin, New Thira Productions" is three artists, each credited with the play.
fn collaborations(id: &TrackId) -> Option<TrackDescriptor> {
    let artist = match id.as_str() {
        "trio" => "Reyan, Melvin, New Thira Productions",
        "duo" => "Reyan, Melvin",
        "tagged" => "Reyan feat. Melvin",
        _ => "Melvin",
    };
    Some(TrackDescriptor {
        id: id.clone(),
        title: Some(id.as_str().to_owned()),
        artist: Some(artist.to_owned()),
        album: Some(id.as_str().to_owned()),
        artists: if id.as_str() == "tagged" {
            vec!["Reyan".to_owned(), "Melvin".to_owned()]
        } else {
            Vec::new()
        },
        ..TrackDescriptor::default()
    })
}

fn split_at_commas(track: &TrackDescriptor) -> Vec<String> {
    if track.artists.is_empty() {
        track
            .artist
            .clone()
            .unwrap_or_default()
            .split(", ")
            .map(str::to_owned)
            .collect()
    } else {
        track.artists.clone()
    }
}

#[test]
fn a_collaboration_counts_for_every_credited_artist() {
    let events = vec![
        play("trio", day_at(1)),
        play("duo", day_at_m(1, 4)),
        play("tagged", day_at_m(1, 8)),
        play("solo", day_at_m(1, 12)),
    ];
    let mut options = InsightsOptions::new(&utc);
    options.artists_of = &split_at_commas;
    let result = insights_period(
        &normalize(&events_of(&events), NOW),
        &library(&events, &collaborations),
        None,
        NOW,
        &options,
    );
    assert_eq!(
        vec![
            ("Melvin".to_owned(), 4),
            ("Reyan".to_owned(), 3),
            ("New Thira Productions".to_owned(), 1)
        ],
        result
            .top_artists
            .iter()
            .map(|it| (it.name.clone(), it.plays))
            .collect::<Vec<_>>()
    );
    assert_eq!(3, result.played_artists);
    assert_eq!(3, result.new_artists);
}

#[test]
fn without_an_artist_list_only_the_tags_list_and_semicolons_split() {
    let events = vec![play("trio", day_at(1)), play("tagged", day_at_m(1, 4))];
    let result = insights_period(
        &normalize(&events_of(&events), NOW),
        &library(&events, &collaborations),
        None,
        NOW,
        &InsightsOptions::new(&utc),
    );
    // A comma may be part of a band's name: only the tags' ARTISTS list splits "tagged".
    assert_eq!(
        HashSet::from([
            "Reyan, Melvin, New Thira Productions".to_owned(),
            "Reyan".to_owned(),
            "Melvin".to_owned()
        ]),
        result
            .top_artists
            .iter()
            .map(|it| it.name.clone())
            .collect::<HashSet<_>>()
    );
}

#[test]
fn a_pick_sharing_a_credited_artist_is_a_same_artist_pick() {
    let events: Vec<Play> = (0..31)
        .flat_map(|n| {
            vec![
                play("solo", day_at(n)),
                play(if n % 2 == 0 { "trio" } else { "duo" }, day_at_m(n, 4))
                    .start(ListenStart::UserPick),
            ]
        })
        .collect();
    let mut options = InsightsOptions::new(&utc);
    options.artists_of = &split_at_commas;
    let result = insights_habits(
        &normalize(&events_of(&events), NOW),
        &library(&events, &collaborations),
        100,
        NOW,
        &options,
    );
    assert_eq!(31, result.pick_steps);
    assert_eq!(31, result.same_artist_picks);
}

// --- Replacements for the PersonalModel tests: habits' side of the PersonalLinks contract. ---

/// A fixed model: each track's song index (absent = -1) and the strong links, strongest first.
struct FakePersonal {
    songs: HashMap<TrackId, i32>,
    links: Vec<PersonalLink>,
    empty: bool,
}

impl FakePersonal {
    fn new(songs: &[(&str, i32)], links: Vec<PersonalLink>) -> Self {
        FakePersonal {
            songs: songs
                .iter()
                .map(|(id, song)| (TrackId::new(id), *song))
                .collect(),
            links,
            empty: false,
        }
    }
}

impl PersonalLinks for FakePersonal {
    fn is_empty(&self) -> bool {
        self.empty
    }
    fn song_of(&self, id: &TrackId) -> i32 {
        self.songs.get(id).copied().unwrap_or(-1)
    }
    fn strong_links(&self) -> Vec<PersonalLink> {
        self.links.clone()
    }
}

fn link(from: i32, to: i32, sessions: i32, smart_placed: bool) -> PersonalLink {
    PersonalLink {
        from,
        to,
        sessions,
        smart_placed,
    }
}

fn sequence_pairs(result: &HabitInsights) -> Vec<(String, String)> {
    result
        .sequences
        .iter()
        .map(|s| (s.from.as_str().to_owned(), s.to.as_str().to_owned()))
        .collect()
}

fn plays_of(track: &str, times: i64, first_days_ago: i64) -> Vec<Play> {
    (0..times)
        .map(|it| play(track, day_at_m(first_days_ago, it * 4)))
        .collect()
}

#[test]
fn personal_links_show_the_most_played_available_version_of_a_song() {
    // Song 0 has three versions: one played once, one played three times, and a gone one played
    // most of all; song 1 has one. The link shows the most played version still in the library.
    let events = cat(&[
        plays_of("a-one-1", 1, 5),
        plays_of("a-live-1", 3, 4),
        plays_of("gone-a", 5, 3),
        plays_of("b-two-1", 1, 2),
    ]);
    let personal = FakePersonal::new(
        &[
            ("a-one-1", 0),
            ("a-live-1", 0),
            ("gone-a", 0),
            ("b-two-1", 1),
        ],
        vec![link(0, 1, 4, false), link(1, 0, 3, false)],
    );
    let result = habits_full(&events, 100, &[], Some(&personal));
    assert_eq!(
        vec![
            ("a-live-1".to_owned(), "b-two-1".to_owned()),
            ("b-two-1".to_owned(), "a-live-1".to_owned())
        ],
        sequence_pairs(&result)
    );
}

#[test]
fn personal_links_keep_the_first_seen_version_on_equal_plays() {
    // "replace only when strictly more played": a later version with as many plays does not win.
    let events = cat(&[
        plays_of("a-one-1", 2, 5),
        plays_of("a-live-1", 2, 4),
        plays_of("b-two-1", 1, 2),
    ]);
    let personal = FakePersonal::new(
        &[("a-one-1", 0), ("a-live-1", 0), ("b-two-1", 1)],
        vec![link(0, 1, 3, false)],
    );
    let result = habits_full(&events, 100, &[], Some(&personal));
    assert_eq!(
        vec![("a-one-1".to_owned(), "b-two-1".to_owned())],
        sequence_pairs(&result)
    );
}

#[test]
fn personal_links_skip_tracks_the_model_does_not_know() {
    // song_of = -1 means unknown: such a track represents no song, not "song -1".
    let events = cat(&[
        plays_of("a-one-1", 1, 5),
        plays_of("b-two-1", 1, 4),
        plays_of("c-three-1", 1, 3),
    ]);
    let personal = FakePersonal::new(
        &[("a-one-1", 0), ("b-two-1", 1)],
        vec![
            link(-1, 1, 9, false),
            link(0, -1, 8, false),
            link(0, 1, 3, false),
        ],
    );
    let result = habits_full(&events, 100, &[], Some(&personal));
    assert_eq!(
        vec![("a-one-1".to_owned(), "b-two-1".to_owned())],
        sequence_pairs(&result)
    );
}

#[test]
fn personal_links_skip_songs_with_no_track_in_the_library() {
    // Song 2's only track left the library, and song 3 was never played here: both links go.
    let events = cat(&[
        plays_of("a-one-1", 1, 5),
        plays_of("b-two-1", 1, 4),
        plays_of("gone-c", 4, 3),
    ]);
    let personal = FakePersonal::new(
        &[
            ("a-one-1", 0),
            ("b-two-1", 1),
            ("gone-c", 2),
            ("d-four-1", 3),
        ],
        vec![
            link(0, 2, 9, false),
            link(3, 1, 8, false),
            link(1, 0, 3, true),
        ],
    );
    let result = habits_full(&events, 100, &[], Some(&personal));
    assert_eq!(
        vec![("b-two-1".to_owned(), "a-one-1".to_owned())],
        sequence_pairs(&result)
    );
}

#[test]
fn personal_links_show_at_most_three_rows_in_the_models_order() {
    let tracks = ["a-one-1", "b-two-1", "c-three-1", "d-four-1", "e-five-1"];
    let events: Vec<Play> = tracks
        .iter()
        .enumerate()
        .flat_map(|(i, id)| plays_of(id, 1, 10 - i as i64))
        .collect();
    let songs: Vec<(&str, i32)> = tracks
        .iter()
        .enumerate()
        .map(|(i, id)| (*id, i as i32))
        .collect();
    // Not sorted by sessions: habits keeps the model's order and takes the first three.
    let personal = FakePersonal::new(
        &songs,
        vec![
            link(3, 4, 3, false),
            link(0, 1, 9, false),
            link(2, 0, 5, false),
            link(1, 2, 12, false),
            link(4, 3, 7, false),
        ],
    );
    let result = habits_full(&events, 100, &[], Some(&personal));
    assert_eq!(
        vec![
            ("d-four-1".to_owned(), "e-five-1".to_owned()),
            ("a-one-1".to_owned(), "b-two-1".to_owned()),
            ("c-three-1".to_owned(), "a-one-1".to_owned()),
        ],
        sequence_pairs(&result)
    );
}

#[test]
fn personal_links_carry_sessions_and_smart_placed() {
    let events = cat(&[
        plays_of("a-one-1", 1, 5),
        plays_of("b-two-1", 1, 4),
        plays_of("c-three-1", 1, 3),
    ]);
    let personal = FakePersonal::new(
        &[("a-one-1", 0), ("b-two-1", 1), ("c-three-1", 2)],
        vec![link(0, 1, 4, true), link(1, 2, 3, false)],
    );
    let result = habits_full(&events, 100, &[], Some(&personal));
    assert_eq!(2, result.sequences.len());
    assert_eq!(4, result.sequences[0].sessions);
    assert!(result.sequences[0].smart_placed);
    assert_eq!(3, result.sequences[1].sessions);
    assert!(!result.sequences[1].smart_placed);
}

#[test]
fn personal_links_need_a_non_empty_model() {
    let events = cat(&[
        background(),
        (0..4)
            .flat_map(|it| step(it * 2 + 1, "a-one-1", "b-two-1", 9))
            .collect(),
    ]);
    let mut personal = FakePersonal::new(
        &[("a-one-1", 0), ("b-two-1", 1)],
        vec![link(0, 1, 4, false)],
    );
    assert_eq!(
        1,
        habits_full(&events, 100, &[], Some(&personal))
            .sequences
            .len()
    );
    // An empty model shows nothing, whatever it would answer.
    personal.empty = true;
    assert!(habits_full(&events, 100, &[], Some(&personal))
        .sequences
        .is_empty());
    // From strongLinksCountOwnPicksAcrossSessions: no personal evidence, no links.
    assert!(habits(&events).sequences.is_empty());
}

/// Other listening, so that no song is everybody's successor (the Kotlin `background`).
fn background() -> Vec<Play> {
    (0..12)
        .flat_map(|n| step(n * 3 + 2, &format!("q-bg-{n}"), &format!("r-bg-{n}"), 15))
        .collect()
}

// --- Tie order: the Java HashMap iteration the port emulates. ---

/// Two artists with exactly equal weight and plays: the stable sort keeps the order Java's
/// `HashMap` iterated their keys, not the order the log met them.
///
/// Keys are the engine keys (lower case). `String.hashCode`, h = 31*h + utf16 unit:
///   "ab": 97*31 + 98  = 3105 = 0xC21; spread h ^ (h >>> 16) = 0xC21 (h < 65536); bucket 0xC21 & 15 = 1
///   "zz": 122*31 + 122 = 3904 = 0xF40; spread = 0xF40; bucket 0xF40 & 15 = 0
/// Two entries stay in the initial 16-bucket table, so Java iterates "zz" (bucket 0) then "ab"
/// (bucket 1), although "ab" is put first and sorts first alphabetically.
#[test]
fn on_repeat_artists_with_equal_weight_and_plays_keep_java_hash_map_order() {
    // Each track once (no track repeats); both artists on the same three days, "ab" first each day.
    let events: Vec<Play> = (1..=3)
        .flat_map(|d| {
            vec![
                play(&format!("ab-x-{d}"), day_at_m(d, 0)),
                play(&format!("zz-x-{d}"), day_at_m(d, 4)),
            ]
        })
        .collect();
    let result = habits(&events);
    assert!(result.on_repeat.is_empty());
    assert_eq!(
        vec!["ZZ", "AB"],
        result
            .on_repeat_artists
            .iter()
            .map(|it| it.artist.as_str())
            .collect::<Vec<_>>()
    );
    assert_eq!(
        result.on_repeat_artists[0].plays,
        result.on_repeat_artists[1].plays
    );
    assert_eq!(
        result.on_repeat_artists[0].weight,
        result.on_repeat_artists[1].weight
    );
}

/// Two stuck artists with equal plays: the stable sort by plays keeps Java's `HashMap` order.
///
/// `String.hashCode`, h = 31*h + utf16 unit, spread h ^ (h >>> 16) (= h here, h < 65536),
/// bucket = spread & 15 in the 16-bucket table (three entries):
///   "z":  122                 = 0x07A; bucket 10 (the old artist, filtered out)
///   "ba": 98*31 + 97  = 3135  = 0xC3F; bucket 15
///   "yy": 121*31 + 121 = 3872 = 0xF20; bucket 0
/// Java iterates "yy", "z", "ba"; insertion order is "z", "ba", "yy".
#[test]
fn stuck_artists_with_equal_plays_keep_java_hash_map_order() {
    let old = play("z-old-1", day_at(200));
    // Five plays on five days each, "ba" first each day.
    let fresh: Vec<Play> = (0..5)
        .flat_map(|it| {
            vec![
                play(&format!("ba-new-{it}"), day_at_m(20 - it * 3, 0)),
                play(&format!("yy-new-{it}"), day_at_m(20 - it * 3, 4)),
            ]
        })
        .collect();
    let result = period(&cat(&[vec![old], fresh]), Some(30));
    assert_eq!(
        vec![("YY".to_owned(), 5), ("BA".to_owned(), 5)],
        result
            .stuck_artists
            .iter()
            .map(|it| (it.name.clone(), it.plays))
            .collect::<Vec<_>>()
    );
}

#[test]
fn a_name_in_either_unicode_form_counts_as_one_artist_genre_and_album() {
    let spellings = |id: &TrackId| {
        let (artist, album, genre) = match id.as_str() {
            "1" => ("Beyonc\u{e9}", "D\u{e9}j\u{e0} Vu", "\u{c9}lectro"),
            _ => ("Beyonce\u{301}", "De\u{301}ja\u{300} Vu", "E\u{301}lectro"),
        };
        Some(TrackDescriptor {
            id: id.clone(),
            artist: Some(artist.into()),
            album: Some(album.into()),
            genre: Some(genre.into()),
            ..TrackDescriptor::default()
        })
    };
    let plays = [play("1", day_at(1)), play("2", day_at(2))];
    let result = insights_period(
        &normalize(&events_of(&plays), NOW),
        &library(&plays, &spellings),
        None,
        NOW,
        &InsightsOptions::new(&utc),
    );
    let one = |names: &[_]| names.len() == 1;
    assert!(one(&result.top_artists));
    assert_eq!(result.top_artists[0].plays, 2);
    assert_eq!(result.top_albums.map(|a| a.len()), Some(1));
    assert_eq!(result.top_genres.map(|g| g.len()), Some(1));
}
