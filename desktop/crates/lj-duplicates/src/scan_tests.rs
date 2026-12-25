// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: composeApp/src/commonTest/.../app/TrackDuplicatesTest.kt (the scan's tests) and
// TrackDuplicateEvidenceTest.kt, one Rust test for each, with the same expectations.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use lj_backup::dismissals::{self, Exclusions};
use lj_playback::sound_edges::SoundSpan;
use lj_tags::TrackRecordingIds;

use super::*;

fn unit(x: f32, y: f32) -> Vec<f32> {
    let norm = (x * x + y * y).sqrt();
    vec![x / norm, y / norm]
}

fn vectors(rows: &[(&str, Vec<f32>)]) -> HashMap<String, Vec<f32>> {
    rows.iter()
        .map(|(id, v)| (id.to_string(), v.clone()))
        .collect()
}

fn group(ids: &[&str]) -> Vec<String> {
    ids.iter().map(|v| v.to_string()).collect()
}

fn durations(rows: &[(&str, i64)]) -> HashMap<String, i64> {
    rows.iter().map(|(id, d)| (id.to_string(), *d)).collect()
}

fn verdicts(groups: &[&[&str]]) -> Exclusions {
    let records: Vec<Vec<String>> = groups.iter().map(|g| group(g)).collect();
    Exclusions::new(&records)
}

// --- TrackDuplicatesTest ---

#[test]
fn near_identical_vectors_group_together() {
    let groups = audio_duplicate_groups(&vectors(&[
        ("a", unit(1.0, 0.0)),
        ("a-copy", unit(1.0, 0.01)),
        ("far", unit(0.0, 1.0)),
    ]));
    assert_eq!(groups, vec![group(&["a", "a-copy"])]);
}

#[test]
fn transitive_neighbors_form_one_group_not_two_pairs() {
    let groups = audio_duplicate_groups(&vectors(&[
        ("a", unit(1.0, 0.0)),
        ("b", unit(1.0, 0.008)),
        ("c", unit(1.0, 0.016)),
    ]));
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].len(), 3);
}

#[test]
fn bridge_chain_never_groups_endpoints_that_miss_the_threshold() {
    let groups = audio_duplicate_groups(&vectors(&[
        ("a", unit(1.0, 0.0)),
        ("b", unit(1.0, 0.12)),
        ("c", unit(1.0, 0.24)),
    ]));
    assert!(groups
        .iter()
        .all(|g| !(g.contains(&"a".into()) && g.contains(&"c".into()))));
    assert_eq!(groups, vec![group(&["a", "b"])]);
}

#[test]
fn distinct_tracks_produce_no_groups() {
    assert!(audio_duplicate_groups(&vectors(&[
        ("a", unit(1.0, 0.0)),
        ("b", unit(0.5, 1.0)),
        ("c", unit(0.0, 1.0)),
    ]))
    .is_empty());
}

#[test]
fn biggest_group_comes_first() {
    let groups = audio_duplicate_groups(&vectors(&[
        ("p1", unit(0.0, 1.0)),
        ("p2", unit(0.005, 1.0)),
        ("t1", unit(1.0, 0.0)),
        ("t2", unit(1.0, 0.005)),
        ("t3", unit(1.0, 0.01)),
    ]));
    assert_eq!(groups.iter().map(Vec::len).collect::<Vec<_>>(), vec![3, 2]);
}

#[test]
fn dismissed_pairs_never_regroup_and_progress_reaches_the_total() {
    let v = vectors(&[
        ("a", unit(1.0, 0.0)),
        ("b", unit(1.0, 0.005)),
        ("c", unit(1.0, 0.01)),
    ]);
    let dismissed = dismissals::decode(Some(&dismissals::remember(None, &group(&["c", "a"]))));
    let mut progress = Vec::new();
    let groups = Scan::new(&v)
        .dismissed(&dismissed)
        .run(&mut |done, total| progress.push((done, total)))
        .unwrap()
        .groups;
    assert!(groups
        .iter()
        .all(|g| !(g.contains(&"a".into()) && g.contains(&"c".into()))));
    assert_eq!(groups, vec![group(&["a", "b"])]);
    assert_eq!(progress.last(), Some(&(3, 3)));
    assert_eq!(audio_duplicate_groups(&v), vec![group(&["a", "b", "c"])]);
}

#[test]
fn degenerate_or_non_finite_vectors_never_recommend_removing_tracks() {
    let invalid: [Vec<f32>; 4] = [
        vec![],
        vec![0.0, 0.0],
        vec![f32::NAN, 0.0],
        vec![f32::INFINITY, 0.0],
    ];
    for row in invalid {
        assert!(audio_duplicate_groups(&vectors(&[("a", row.clone()), ("b", row)])).is_empty());
    }
    assert!(audio_duplicate_groups(&vectors(&[
        ("zero", vec![0.0, 0.0]),
        ("valid", unit(1.0, 0.0)),
    ]))
    .is_empty());
    let empty = HashMap::new();
    assert_eq!(
        Scan::new(&empty).threshold(f32::NAN).groups(),
        Err(ScanError::InvalidThreshold)
    );
}

#[test]
fn vector_magnitude_cannot_create_or_hide_a_duplicate() {
    assert_eq!(
        audio_duplicate_groups(&vectors(&[
            ("a", vec![0.001, 0.0]),
            ("b", vec![0.0, 0.001]),
            ("c", vec![10.0, 0.0]),
        ])),
        vec![group(&["a", "c"])]
    );
    assert!(audio_duplicate_groups(&vectors(&[
        ("large", vec![f32::MAX, 0.0]),
        ("small", vec![0.0, f32::from_bits(1)]),
    ]))
    .is_empty());
}

#[test]
fn a_large_dismissal_survives_restart_as_one_whole_verdict() {
    // The payload half is in lj_backup::dismissals; this is the scan's.
    let ids: Vec<String> = (0..100).map(|i| format!("copy-{i}")).collect();
    let payload = dismissals::remember(None, &ids);
    assert_eq!(payload.lines().count(), 1);
    let dismissed = dismissals::decode(Some(&payload));
    let v: HashMap<String, Vec<f32>> = ids.iter().map(|id| (id.clone(), unit(1.0, 0.0))).collect();
    assert!(Scan::new(&v)
        .dismissed(&dismissed)
        .groups()
        .unwrap()
        .is_empty());
    assert!(!dismissed.excludes(&ids[0], "new-copy"));
}

#[test]
fn known_durations_exclude_recordings_that_cannot_be_the_same_copy() {
    let v = vectors(&[("a", unit(1.0, 0.0)), ("b", unit(1.0, 0.0))]);
    let d = durations(&[("a", 60_000), ("b", 90_000)]);
    assert!(Scan::new(&v).durations(&d).groups().unwrap().is_empty());
}

#[test]
fn a_raised_cancel_flag_stops_the_scan() {
    let v = vectors(&[("a", unit(1.0, 0.0)), ("b", unit(1.0, 0.0))]);
    let cancel = AtomicBool::new(true);
    assert_eq!(
        Scan::new(&v).cancel(&cancel).groups(),
        Err(ScanError::Cancelled)
    );
}

// --- TrackDuplicateEvidenceTest ---

/// A unit vector whose cosine with (1, 0) is `similarity`.
fn at(similarity: f64) -> Vec<f32> {
    let angle = similarity.acos();
    vec![angle.cos() as f32, angle.sin() as f32]
}

const RECORDING: &str = "f1de9675-0170-46e5-a05c-d4e27640aec7";
const OTHER_RECORDING: &str = "b1a9c0e9-d987-4042-ae91-78d6a3267d69";

fn rec(recording: Option<&str>, isrcs: &[&str]) -> TrackRecordingIds {
    TrackRecordingIds {
        recording: recording.map(str::to_owned),
        isrcs: isrcs.iter().map(|s| s.to_string()).collect(),
    }
}

fn same_ids() -> TrackRecordingIds {
    rec(Some(RECORDING), &["QMTH31100021"])
}

fn ev(sound_ms: Option<i64>, ids: Option<TrackRecordingIds>) -> DuplicateEvidence {
    DuplicateEvidence { sound_ms, ids }
}

fn evidence(rows: &[(&str, DuplicateEvidence)]) -> HashMap<String, DuplicateEvidence> {
    rows.iter()
        .map(|(id, e)| (id.to_string(), e.clone()))
        .collect()
}

fn groups_of(
    v: &HashMap<String, Vec<f32>>,
    d: &HashMap<String, i64>,
    e: &HashMap<String, DuplicateEvidence>,
    dismissed: &Exclusions,
) -> Vec<Vec<String>> {
    Scan::new(v)
        .durations(d)
        .evidence(e)
        .dismissed(dismissed)
        .groups()
        .unwrap()
}

fn plain(v: &HashMap<String, Vec<f32>>, d: &HashMap<String, i64>) -> Vec<Vec<String>> {
    groups_of(v, d, &HashMap::new(), &Exclusions::default())
}

fn with(
    v: &HashMap<String, Vec<f32>>,
    d: &HashMap<String, i64>,
    e: &HashMap<String, DuplicateEvidence>,
) -> Vec<Vec<String>> {
    groups_of(v, d, e, &Exclusions::default())
}

fn ab() -> Vec<Vec<String>> {
    vec![group(&["a", "b"])]
}

#[test]
fn a_copy_padded_with_silence_matches_once_its_sound_length_is_known() {
    let v = vectors(&[("a", at(1.0)), ("b", at(0.999))]);
    let d = durations(&[("a", 100_000), ("b", 104_000)]);
    assert!(plain(&v, &d).is_empty());
    let sound = evidence(&[("a", ev(Some(99_400), None)), ("b", ev(Some(99_450), None))]);
    assert_eq!(with(&v, &d, &sound), ab());
}

#[test]
fn a_different_song_of_the_same_length_never_matches() {
    let v = vectors(&[("a", at(1.0)), ("b", at(0.9))]);
    let d = durations(&[("a", 200_000), ("b", 200_000)]);
    let e = evidence(&[
        ("a", ev(Some(199_000), Some(same_ids()))),
        ("b", ev(Some(199_000), Some(same_ids()))),
    ]);
    assert!(with(&v, &d, &e).is_empty());
}

#[test]
fn silence_trimming_does_not_join_a_different_edit() {
    let v = vectors(&[("a", at(1.0)), ("b", at(0.999))]);
    let d = durations(&[("a", 200_000), ("b", 207_000)]);
    let e = evidence(&[
        ("a", ev(Some(199_000), None)),
        ("b", ev(Some(205_000), None)),
    ]);
    assert!(with(&v, &d, &e).is_empty());
}

#[test]
fn the_same_recording_id_allows_a_five_second_gap_and_a_slightly_lower_similarity() {
    let d = durations(&[("a", 200_000), ("b", 205_000)]);
    let ids = evidence(&[
        ("a", ev(None, Some(same_ids()))),
        ("b", ev(None, Some(same_ids()))),
    ]);
    let close = vectors(&[("a", at(1.0)), ("b", at(0.999))]);
    assert!(plain(&close, &d).is_empty());
    assert_eq!(with(&close, &d, &ids), ab());
    let lower = vectors(&[("a", at(1.0)), ("b", at(0.985))]);
    assert_eq!(with(&lower, &d, &ids), ab());
    assert_eq!(
        with(&lower, &durations(&[("a", 200_000), ("b", 200_500)]), &ids),
        ab()
    );
}

#[test]
fn the_same_recording_id_with_a_low_similarity_never_matches() {
    let d = durations(&[("a", 200_000), ("b", 200_000)]);
    let ids = evidence(&[
        ("a", ev(None, Some(same_ids()))),
        ("b", ev(None, Some(same_ids()))),
    ]);
    assert!(with(&vectors(&[("a", at(1.0)), ("b", at(0.95))]), &d, &ids).is_empty());
    assert!(with(&vectors(&[("a", at(1.0)), ("b", at(0.975))]), &d, &ids).is_empty());
}

#[test]
fn the_same_recording_id_never_bridges_more_than_its_length_tolerance() {
    let close = vectors(&[("a", at(1.0)), ("b", at(0.999))]);
    let ids = evidence(&[
        ("a", ev(None, Some(same_ids()))),
        ("b", ev(None, Some(same_ids()))),
    ]);
    assert!(with(&close, &durations(&[("a", 200_000), ("b", 211_000)]), &ids).is_empty());
    let everything = evidence(&[
        ("a", ev(Some(190_000), Some(same_ids()))),
        ("b", ev(Some(190_000), Some(same_ids()))),
    ]);
    assert!(with(
        &close,
        &durations(&[("a", 200_000), ("b", 216_000)]),
        &everything
    )
    .is_empty());
    assert_eq!(
        with(
            &close,
            &durations(&[("a", 200_000), ("b", 214_000)]),
            &everything
        ),
        ab()
    );
    let lower = vectors(&[("a", at(1.0)), ("b", at(0.985))]);
    let near_sound = evidence(&[
        ("a", ev(Some(190_000), Some(same_ids()))),
        ("b", ev(Some(191_000), Some(same_ids()))),
    ]);
    assert!(with(
        &lower,
        &durations(&[("a", 200_000), ("b", 212_000)]),
        &near_sound
    )
    .is_empty());
    assert!(!is_duplicate_pair(
        0.985,
        DUPLICATE_SIMILARITY,
        Some(200_000),
        Some(212_000),
        near_sound.get("a"),
        near_sound.get("b"),
    ));
}

#[test]
fn conflicting_recording_ids_withhold_the_trust_but_never_veto_the_audio() {
    let conflicting = evidence(&[
        ("a", ev(None, Some(rec(Some(RECORDING), &["QMTH31100021"])))),
        (
            "b",
            ev(None, Some(rec(Some(OTHER_RECORDING), &["QMTH31100021"]))),
        ),
    ]);
    let close = vectors(&[("a", at(1.0)), ("b", at(0.999))]);
    assert_eq!(
        with(
            &close,
            &durations(&[("a", 200_000), ("b", 201_000)]),
            &conflicting
        ),
        ab()
    );
    assert!(with(
        &close,
        &durations(&[("a", 200_000), ("b", 205_000)]),
        &conflicting
    )
    .is_empty());
    let reissue = evidence(&[
        ("a", ev(None, Some(rec(Some(RECORDING), &["QMTH31100021"])))),
        ("b", ev(None, Some(rec(Some(RECORDING), &["USRC17607839"])))),
    ]);
    assert_eq!(
        with(
            &close,
            &durations(&[("a", 200_000), ("b", 205_000)]),
            &reissue
        ),
        ab()
    );
    let isrc_only = evidence(&[
        (
            "a",
            ev(None, Some(rec(None, &["QMTH31100021", "GBAYE0601498"]))),
        ),
        ("b", ev(None, Some(rec(Some(RECORDING), &["QMTH31100021"])))),
    ]);
    assert_eq!(
        with(
            &close,
            &durations(&[("a", 200_000), ("b", 205_000)]),
            &isrc_only
        ),
        ab()
    );
    let lower = vectors(&[("a", at(1.0)), ("b", at(0.985))]);
    let copied_isrc = evidence(&[
        ("a", ev(None, Some(rec(None, &["QMTH31100021"])))),
        ("b", ev(None, Some(rec(None, &["QMTH31100021"])))),
    ]);
    assert!(with(
        &lower,
        &durations(&[("a", 200_000), ("b", 201_000)]),
        &copied_isrc
    )
    .is_empty());
}

#[test]
fn unknown_durations_keep_the_plain_rule() {
    let unknown = HashMap::new();
    assert_eq!(
        plain(&vectors(&[("a", at(1.0)), ("b", at(0.995))]), &unknown),
        ab()
    );
    let slightly_lower = vectors(&[("a", at(1.0)), ("b", at(0.985))]);
    assert!(plain(&slightly_lower, &unknown).is_empty());
    let ids = evidence(&[
        ("a", ev(None, Some(same_ids()))),
        ("b", ev(None, Some(same_ids()))),
    ]);
    assert!(with(&slightly_lower, &unknown, &ids).is_empty());
    assert_eq!(
        plain(
            &vectors(&[("a", at(1.0)), ("b", at(0.995))]),
            &durations(&[("a", 1_000)])
        ),
        ab()
    );
}

#[test]
fn a_dismissed_pair_stays_apart_whatever_the_evidence() {
    let v = vectors(&[("a", at(1.0)), ("b", at(1.0))]);
    let e = evidence(&[
        ("a", ev(Some(100_000), Some(same_ids()))),
        ("b", ev(Some(100_000), Some(same_ids()))),
    ]);
    let dismissed = verdicts(&[&["a", "b"]]);
    assert!(groups_of(
        &v,
        &durations(&[("a", 100_000), ("b", 104_000)]),
        &e,
        &dismissed
    )
    .is_empty());
}

#[test]
fn groups_stay_complete_link_when_silence_joins_neighbours() {
    let v = vectors(&[("a", at(1.0)), ("b", at(1.0)), ("c", at(1.0))]);
    let d = durations(&[("a", 100_000), ("b", 105_000), ("c", 110_000)]);
    let e = evidence(&[
        ("a", ev(Some(100_000), None)),
        ("b", ev(Some(101_500), None)),
        ("c", ev(Some(103_000), None)),
    ]);
    assert_eq!(with(&v, &d, &e), ab());
}

#[test]
fn sound_lengths_come_only_from_spans_that_fit_the_file() {
    assert_eq!(
        sound_length_ms(Some(SoundSpan::new(50, 234_950)), Some(235_636)),
        Some(234_900)
    );
    assert_eq!(
        sound_length_ms(Some(SoundSpan::new(50, 234_950)), None),
        Some(234_900)
    );
    assert_eq!(sound_length_ms(None, Some(235_636)), None);
    assert_eq!(
        sound_length_ms(Some(SoundSpan::new(5_000, 5_000)), Some(235_636)),
        None
    );
    assert_eq!(
        sound_length_ms(Some(SoundSpan::new(0, 240_000)), Some(235_636)),
        None
    );
}

// --- The Dragonborn report, with synthetic numbers taken from the two files. ---

const CD: &str = "/sdcard/Music/Skyrim/1-01 - Dragonborn.flac";
const DIGITAL: &str = "/sdcard/Music/01 - Dragonborn.flac";
const OTHER: &str = "/sdcard/Music/Other.flac";

fn dragon_vectors() -> HashMap<String, Vec<f32>> {
    vectors(&[(CD, at(1.0)), (DIGITAL, at(0.9995)), (OTHER, at(0.5))])
}

fn dragon_durations() -> HashMap<String, i64> {
    durations(&[(CD, 235_636), (DIGITAL, 237_640), (OTHER, 237_000)])
}

fn dragon_sound(id: &str) -> Option<i64> {
    let span = match id {
        CD => Some(SoundSpan::new(0, 234_950)),
        DIGITAL => Some(SoundSpan::new(0, 235_000)),
        _ => None,
    };
    sound_length_ms(span, dragon_durations().get(id).copied())
}

fn found_with(gather: Gatherers) -> Vec<Vec<String>> {
    find_audio_duplicates(
        &dragon_vectors(),
        &dragon_durations(),
        &Exclusions::default(),
        &ReleaseParts::new(&[]),
        &gather,
        &AtomicBool::new(false),
        &mut |_| {},
    )
    .unwrap()
}

fn dragon() -> Vec<Vec<String>> {
    vec![group(&[DIGITAL, CD])]
}

#[test]
fn dragonborn_is_missed_by_the_plain_rule_because_of_four_milliseconds() {
    assert!(plain(&dragon_vectors(), &dragon_durations()).is_empty());
}

#[test]
fn dragonborn_is_found_from_its_sound_edges_alone() {
    let measured = Arc::new(Mutex::new(Vec::<String>::new()));
    let log = Arc::clone(&measured);
    let found = found_with(Gatherers::new(
        Arc::new(|_| Some(TrackRecordingIds::default())),
        Arc::new(move |id| {
            log.lock().unwrap().push(id.to_owned());
            dragon_sound(id)
        }),
    ));
    assert_eq!(found, dragon());
    let mut measured = measured.lock().unwrap().clone();
    measured.sort();
    assert_eq!(measured, group(&[DIGITAL, CD]));
}

#[test]
fn dragonborn_is_found_from_its_tags_without_decoding_anything() {
    let decodes = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&decodes);
    let found = found_with(Gatherers::new(
        Arc::new(|id| {
            Some(if id == OTHER {
                TrackRecordingIds::default()
            } else {
                same_ids()
            })
        }),
        Arc::new(move |_| {
            counter.fetch_add(1, Ordering::SeqCst);
            None
        }),
    ));
    assert_eq!(found, dragon());
    assert_eq!(decodes.load(Ordering::SeqCst), 0);
}

#[test]
fn dragonborn_uses_sound_edges_playback_already_measured() {
    let mut gather = Gatherers::new(Arc::new(|_| None), Arc::new(|_| panic!("no decode needed")));
    gather.known_sound_ms = Arc::new(dragon_sound);
    assert_eq!(found_with(gather), dragon());
}

#[test]
fn failed_reads_and_decodes_leave_the_plain_rule() {
    let found = found_with(Gatherers::new(
        Arc::new(|_| panic!("unreadable")),
        Arc::new(|_| panic!("decoder")),
    ));
    assert!(found.is_empty());
}

#[test]
fn a_slow_decode_times_out_and_stays_unknown() {
    let mut gather = Gatherers::new(
        Arc::new(|_| None),
        Arc::new(|id| {
            if id == CD {
                std::thread::sleep(std::time::Duration::from_millis(400));
            }
            dragon_sound(id)
        }),
    );
    // The phone's 30 s, scaled down so the suite does not wait for it.
    gather.limits.sound_measurement_timeout_ms = 100;
    assert!(found_with(gather).is_empty());
}

#[test]
fn a_scan_without_undecided_pairs_gathers_nothing() {
    let found = find_audio_duplicates(
        &vectors(&[("a", at(1.0)), ("b", at(0.999)), ("c", at(0.5))]),
        &durations(&[("a", 100_000), ("b", 101_000), ("c", 100_000)]),
        &Exclusions::default(),
        &ReleaseParts::new(&[]),
        &Gatherers::new(
            Arc::new(|_| panic!("not needed")),
            Arc::new(|_| panic!("not needed")),
        ),
        &AtomicBool::new(false),
        &mut |_| {},
    )
    .unwrap();
    assert_eq!(found, ab());
}

#[test]
fn decodes_are_capped_per_scan() {
    let mut v = HashMap::new();
    let mut d = HashMap::new();
    for index in 0..40 {
        let angle = index as f64 * 0.5;
        let row = vec![angle.cos() as f32, angle.sin() as f32, index as f32];
        v.insert(format!("p{index}-x"), row.clone());
        v.insert(format!("p{index}-y"), row);
        d.insert(format!("p{index}-x"), 100_000 + index * 60_000);
        d.insert(format!("p{index}-y"), 104_000 + index * 60_000);
    }
    let decodes = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&decodes);
    let found = find_audio_duplicates(
        &v,
        &d,
        &Exclusions::default(),
        &ReleaseParts::new(&[]),
        &Gatherers::new(
            Arc::new(|_| None),
            Arc::new(move |_| {
                counter.fetch_add(1, Ordering::SeqCst);
                Some(99_000)
            }),
        ),
        &AtomicBool::new(false),
        &mut |_| {},
    )
    .unwrap();
    assert_eq!(
        decodes.load(Ordering::SeqCst),
        EvidenceLimits::PHONE.max_sound_measurements
    );
    assert_eq!(
        found.len(),
        EvidenceLimits::PHONE.max_sound_measurements / 2
    );
}

#[test]
fn a_reader_cancelling_itself_is_an_unread_file_not_a_cancelled_scan() {
    // The phone's reader throws its own CancellationException; here a reader that panics.
    let found = found_with(Gatherers::new(
        Arc::new(|_| panic!("provider gave up")),
        Arc::new(dragon_sound),
    ));
    assert_eq!(found, dragon());
}

#[test]
fn an_exhausted_decode_budget_still_uses_stored_sound_lengths() {
    let clock = Arc::new(AtomicI64::new(0));
    let decoded = Arc::new(Mutex::new(Vec::<String>::new()));
    let v = vectors(&[
        ("p", vec![1.0, 0.0, 0.0]),
        ("q", vec![1.0, 0.0, 0.0]),
        ("r", vec![0.0, 1.0, 0.0]),
        ("s", vec![0.0, 1.0, 0.0]),
        ("t", vec![0.0, 0.0, 1.0]),
        ("u", vec![0.0, 0.0, 1.0]),
    ]);
    let d = durations(&[
        ("p", 100_000),
        ("q", 104_000),
        ("r", 200_000),
        ("s", 204_000),
        ("t", 300_000),
        ("u", 304_000),
    ]);
    let (log, ticks) = (Arc::clone(&decoded), Arc::clone(&clock));
    let mut gather = Gatherers::new(
        Arc::new(|_| None),
        Arc::new(move |id| {
            log.lock().unwrap().push(id.to_owned());
            ticks.fetch_add(60_000, Ordering::SeqCst); // two decodes spend the whole budget
            Some(99_000)
        }),
    );
    // Playback measured r and s already; t and u would need decodes.
    gather.known_sound_ms = Arc::new(|id| (id == "r" || id == "s").then_some(150_000));
    let now = Arc::clone(&clock);
    gather.now_ms = Arc::new(move || now.load(Ordering::SeqCst));
    let found = find_audio_duplicates(
        &v,
        &d,
        &Exclusions::default(),
        &ReleaseParts::new(&[]),
        &gather,
        &AtomicBool::new(false),
        &mut |_| {},
    )
    .unwrap();
    assert_eq!(*decoded.lock().unwrap(), group(&["p", "q"]));
    let mut sets: Vec<Vec<String>> = found
        .into_iter()
        .map(|mut g| {
            g.sort();
            g
        })
        .collect();
    sets.sort();
    assert_eq!(sets, vec![group(&["p", "q"]), group(&["r", "s"])]);
}

/// A small deterministic generator (the Kotlin test seeds kotlin.random.Random(42)).
struct Lcg(u64);

impl Lcg {
    fn next_u32(&mut self) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) as u32
    }

    fn next_f32(&mut self) -> f32 {
        (self.next_u32() >> 8) as f32 / (1u32 << 24) as f32
    }
}

/// The finder as it was before evidence: cosine via squared distance, 2 s duration buckets.
fn plain_rule_groups(
    v: &HashMap<String, Vec<f32>>,
    d: &HashMap<String, i64>,
    dismissed: &Exclusions,
) -> Vec<Vec<String>> {
    let mut ids: Vec<&String> = v.keys().collect();
    ids.sort_by(|a, b| lj_library::kt::compare_utf16(a, b));
    let rows: Vec<Vec<f32>> = ids
        .iter()
        .map(|id| {
            let row = &v[*id];
            let norm: f64 = row.iter().map(|x| f64::from(*x) * f64::from(*x)).sum();
            let scale = 1.0 / norm.sqrt();
            if (scale - 1.0).abs() < 1e-4 {
                row.clone()
            } else {
                row.iter().map(|x| (f64::from(*x) * scale) as f32).collect()
            }
        })
        .collect();
    let maximum = 2.0f32 * (1.0f32 - DUPLICATE_SIMILARITY);
    let durs: Vec<Option<i64>> = ids
        .iter()
        .map(|id| d.get(*id).copied().filter(|x| *x > 0))
        .collect();
    let are = |x: usize, y: usize| {
        if dismissed.excludes(ids[x], ids[y]) {
            return false;
        }
        let mut squared = 0.0f32;
        for (left, right) in rows[x].iter().zip(&rows[y]) {
            let difference = left - right;
            squared += difference * difference;
            if squared > maximum {
                return false;
            }
        }
        true
    };
    let mut groups: Vec<Vec<usize>> = Vec::new();
    let mut group_of: Vec<Option<usize>> = vec![None; ids.len()];
    for candidate in 0..ids.len() {
        let duration = durs[candidate];
        let prior: std::collections::HashSet<usize> = (0..candidate)
            .filter(|p| match (duration, durs[*p]) {
                (Some(a), Some(b)) => a.abs_diff(b) <= 2_000,
                _ => true,
            })
            .filter(|p| are(candidate, *p))
            .collect();
        let mut compatible: Vec<usize> = prior.iter().filter_map(|p| group_of[*p]).collect();
        compatible.sort_unstable();
        compatible.dedup();
        let chosen = compatible
            .into_iter()
            .find(|g| groups[*g].iter().all(|m| prior.contains(m)));
        let index = match chosen {
            Some(g) => {
                groups[g].push(candidate);
                g
            }
            None => {
                groups.push(vec![candidate]);
                groups.len() - 1
            }
        };
        group_of[candidate] = Some(index);
    }
    let mut out: Vec<Vec<String>> = groups
        .into_iter()
        .filter(|g| g.len() > 1)
        .map(|g| g.into_iter().map(|i| ids[i].clone()).collect())
        .collect();
    out.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a[0].cmp(&b[0])));
    out
}

#[test]
fn without_evidence_the_scan_equals_the_plain_rule_on_high_dimensional_vectors() {
    let mut random = Lcg(42);
    for dimensions in [512usize, 513, 7] {
        let centres: Vec<Vec<f32>> = (0..6)
            .map(|_| (0..dimensions).map(|_| random.next_f32() - 0.5).collect())
            .collect();
        let mut v = HashMap::new();
        let mut d = HashMap::new();
        for index in 0..300usize {
            let centre = &centres[index % centres.len()];
            let spread = 0.02 + random.next_f32() * 0.13;
            let row: Vec<f32> = (0..dimensions)
                .map(|i| centre[i] + spread * (random.next_f32() - 0.5))
                .collect();
            let id = format!("t{index:04}");
            v.insert(id.clone(), row);
            if index % 7 != 0 {
                d.insert(id, 180_000 + i64::from(random.next_u32() % 8_000));
            }
        }
        let dismissed = verdicts(&[&["t0000", "t0006"]]);
        let expected = plain_rule_groups(&v, &d, &dismissed);
        assert!(expected.len() > 3, "the fixture must hold several groups");
        assert_eq!(
            expected,
            Scan::new(&v)
                .durations(&d)
                .dismissed(&dismissed)
                .groups()
                .unwrap(),
            "dimensions {dimensions}"
        );
    }
}
