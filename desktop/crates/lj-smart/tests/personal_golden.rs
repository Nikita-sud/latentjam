// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `PersonalGoldenTest.kt`: the store and its terms on a fixed history, pinned to values
//! the JVM computed. The Kotlin test allows 1e-5 relative; here every value must equal the JVM's
//! bit for bit.

mod personal_support;

use lj_history::types::TrackId;
use lj_playback::random::KotlinRandom;
use lj_smart::personal::model::utc_day;
use lj_smart::personal::{PersonalListen, PersonalModel, PersonalStart, PersonalTrack};
use personal_support::{sorted, KotlinRandomExt, STARTS, SURFACES};

const T0: i64 = 1_700_000_000_000;

fn fixture() -> PersonalModel {
    let library: Vec<PersonalTrack> = (0..40)
        .map(|i| PersonalTrack {
            album: Some(format!("album{}", i / 8)),
            track_number: Some(i % 8 + 1),
            duration_ms: Some(150_000 + 5_000 * i64::from(i)),
            ..PersonalTrack::new(
                format!("g{i}").as_str(),
                format!("artist{}|song{i}", i % 9),
                vec![format!("artist{}", i % 9), format!("guest{}", i % 4)],
            )
        })
        .collect();
    let mut random = KotlinRandom::new(20261028);
    let mut listens: Vec<PersonalListen> = Vec::new();
    let mut at = T0;
    for i in 0..1500 {
        let start = STARTS[random.next_int_below(STARTS.len() as i32) as usize];
        let skipped = start != PersonalStart::Imported && random.next_int_below(6) == 0;
        let heard = if skipped {
            1_000 + random.next_long_until(25_000)
        } else {
            150_000
        };
        let id = format!("g{}", random.next_int_below(12));
        let surface = SURFACES
            .get(random.next_int_below(SURFACES.len() as i32 + 1) as usize)
            .copied();
        let smart_sourced = random.next_boolean();
        let for_you = random.next_int_below(10) == 0;
        let album_parent = random.next_boolean();
        let shuffle_off = random.next_boolean();
        let mut l = personal_support::listen(
            &id,
            at,
            if start == PersonalStart::Imported {
                None
            } else {
                Some(heard)
            },
            !skipped,
            skipped,
            start,
        );
        l.surface = surface;
        l.smart_sourced = smart_sourced;
        l.for_you = for_you;
        l.album_parent = album_parent;
        l.shuffle_off = shuffle_off;
        listens.push(l);
        at += heard
            + if i % 7 == 6 {
                3 * 3_600_000
            } else {
                random.next_long_until(60_000)
            };
    }
    PersonalModel::build(&sorted(listens), &library, &utc_day, None)
}

fn id(s: String) -> TrackId {
    TrackId::new(s)
}

fn assert_bits(got: &[f32], golden: &[f32]) {
    assert_eq!(got.len(), golden.len(), "size");
    let mut wrong = Vec::new();
    for (i, (g, e)) in got.iter().zip(golden).enumerate() {
        if g.to_bits() != e.to_bits() {
            wrong.push(format!("value {i}: {g} vs {e}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn the_store_and_its_terms_match_the_pinned_values() {
    let m = fixture();
    let mut got: Vec<f32> = Vec::new();
    for k in 0..30 {
        let from = id(format!("g{}", (k * 7) % 40));
        let to = id(format!("g{}", (k * 11 + 3) % 40));
        let a = m.song_of(&from);
        let b = m.song_of(&to);
        got.push(m.strength(a, b));
        got.push(m.artist_strength_of(&from, &to));
        got.push(m.rejection(a, b));
        got.push(m.lift(a, b));
        got.push(m.skip_penalty(b));
        got.push(m.sessions(a, b) as f32);
        got.push(m.own_strength(a, b));
        got.push(m.affinity(b));
    }
    let mut positives = 0.0f32;
    let mut negatives = 0.0f32;
    for a in 0..40 {
        for b in 0..40 {
            positives += m.positive(a, b);
            negatives += m.negative(a, b);
        }
    }
    got.push(positives);
    got.push(negatives);
    got.push(m.habit_pairs() as f32);
    assert_bits(&got, &GOLDEN);
}

#[test]
fn the_v6_jar_days_and_tiers_match_the_pinned_values() {
    let m = fixture();
    let mut got: Vec<f32> = Vec::new();
    for k in 0..30 {
        let a = m.song_of(&id(format!("g{}", (k * 7) % 40)));
        let b = m.song_of(&id(format!("g{}", (k * 11 + 3) % 40)));
        got.push(m.jar(a, b));
        got.push(m.days(a, b) as f32);
        got.push(m.tier(a, b) as f32);
        got.push(m.rejection_sessions(a, b) as f32);
        got.push(m.jar_weight(a, b));
    }
    let mut jars = 0.0f32;
    for a in 0..40 {
        for b in 0..40 {
            jars += m.jar(a, b);
        }
    }
    got.push(jars);
    assert_bits(&got, &GOLDEN_V6);
}

#[rustfmt::skip]
const GOLDEN_V6: [f32; 151] = [
    0.99121094, 2.0, 1.0, 0.0, 1.0, 0.0, 0.0, 0.0,
    0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0,
    0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0,
    1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0,
    0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
    0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0,
    0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0,
    0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0,
    1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0,
    0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
    0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0,
    0.0, 1.0, 1.0097656, 2.0, 2.0, 2.0, 0.16829427, 0.0,
    0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0,
    1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0,
    0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
    0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0,
    0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0,
    0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0,
    1.0, 2.3144531, 5.0, 2.0, 0.0, 1.0, 92.48865,
];

#[rustfmt::skip]
const GOLDEN: [f32; 243] = [
    0.16520183, 1.0, 0.0, 0.3387979, 0.5, 2.0, 0.13216145, 1.0,
    0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
    0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
    0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
    0.0, 1.0, 0.0, 0.0, 0.5, 0.0, 0.0, 1.0,
    0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
    0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
    0.0, 1.0, 0.0, 0.0, 0.5, 0.0, 0.0, 1.0,
    0.0, 1.0, 0.0, 0.0, 0.5, 0.0, 0.0, 1.0,
    0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
    0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
    0.0, 1.0, 0.0, 0.0, 0.5, 0.0, 0.0, 1.0,
    0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
    0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
    0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
    0.0, 1.0, 0.0, 0.0, 0.5, 0.0, 0.0, 1.0,
    0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
    0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
    0.31429037, 1.0, 0.43798828, 0.66492146, 0.5, 3.0, 0.27604166, 1.0,
    0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
    0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
    0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
    0.0, 1.0, 0.0, 0.0, 0.5, 0.0, 0.0, 1.0,
    0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
    0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
    0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
    0.0, 1.0, 0.0, 0.0, 0.5, 0.0, 0.0, 1.0,
    0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
    0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
    0.43554688, 1.0, 0.0, 0.51509595, 0.5, 5.0, 0.34830728, 1.0,
    141.85059, 56.208984, 93.0,
];
