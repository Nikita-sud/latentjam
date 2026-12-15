// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! SmartSnapshotMatrixFreeTest.kt: every float the snapshot reads row by row is the float the dense
//! build held. The reference is the dense build as the Kotlin kept it; the library is synthetic, with
//! songs without text, songs sharing one descriptor and songs without one, and more rows than the
//! platform-kernel threshold so the blocked scans run.

#![allow(clippy::needless_range_loop, clippy::neg_cmp_op_on_partial_ord)]

use std::sync::atomic::{AtomicUsize, Ordering};

use lj_analysis::half;
use lj_playback::random::KotlinRandom;
use lj_smart::snapshot::hub::{HUB_ANCHOR_SAMPLE, HUB_ANCHOR_SEED, HUB_TOPK};
use lj_smart::snapshot::{
    batch_dots, AudioRow, BuildOptions, CentredRows, SmartSnapshot, SmartTrack, AUDIO_DIM, TEXT_DIM,
};

const N: usize = 2_100;

struct Fixture {
    random: KotlinRandom,
    audio: Vec<Vec<f32>>,
    text: Vec<Option<Vec<f32>>>,
    descriptor: Vec<Option<Vec<f32>>>,
}

fn vector(random: &mut KotlinRandom, dim: usize) -> Vec<f32> {
    (0..dim)
        .map(|_| {
            let a = random.next_float() - 0.5;
            let b = 1.0 + random.next_float();
            a * b
        })
        .collect()
}

fn fixture() -> Fixture {
    let mut random = KotlinRandom::new(20261020);
    let artist_descriptors: Vec<Vec<f32>> =
        (0..40).map(|_| vector(&mut random, TEXT_DIM)).collect();
    let mut audio = Vec::with_capacity(N);
    let mut text = Vec::with_capacity(N);
    let mut descriptor = Vec::with_capacity(N);
    for i in 0..N {
        audio.push(vector(&mut random, AUDIO_DIM));
        text.push(if i % 7 == 3 {
            None
        } else {
            Some(vector(&mut random, TEXT_DIM))
        });
        descriptor.push(if i % 11 == 5 {
            None
        } else if i % 3 == 0 {
            Some(artist_descriptors[i % artist_descriptors.len()].clone())
        } else {
            Some(vector(&mut random, TEXT_DIM))
        });
    }
    Fixture {
        random,
        audio,
        text,
        descriptor,
    }
}

fn ids() -> Vec<String> {
    (0..N).map(|i| format!("t{i}")).collect()
}

fn tracks<'a>(f: &'a Fixture, ids: &'a [String]) -> Vec<SmartTrack<'a>> {
    (0..N)
        .map(|i| SmartTrack {
            id: &ids[i],
            audio: AudioRow::Floats(&f.audio[i]),
            text: f.text[i].as_deref(),
            descriptor: f.descriptor[i].as_deref(),
            energy: f32::NAN,
            sem_text: None,
        })
        .collect()
}

fn norm(v: &[f32]) -> f32 {
    let mut sum_sq = 0f64;
    for &x in v {
        sum_sq += f64::from(x) * f64::from(x);
    }
    sum_sq.sqrt() as f32
}

fn at_least(v: f32, m: f32) -> f32 {
    if v < m {
        m
    } else {
        v
    }
}

/// SmartSnapshot.build's centred matrices and hub penalty as they were built before rows were read
/// through.
struct DenseReference {
    audio: Vec<f32>,
    hub_penalty: Vec<f32>,
    text: Option<Vec<f32>>,
    has_text: Option<Vec<bool>>,
    descriptor: Option<Vec<f32>>,
    has_descriptor: Option<Vec<bool>>,
}

impl DenseReference {
    fn new(f: &Fixture) -> DenseReference {
        let n = N;
        let dim = AUDIO_DIM;
        let scales: Vec<f32> = f
            .audio
            .iter()
            .map(|v| 1.0 / at_least(norm(v), 1e-12))
            .collect();
        let raw = |i: usize, d: usize| f.audio[i][d] * scales[i];
        let mut mean = vec![0f32; dim];
        for i in 0..n {
            for d in 0..dim {
                mean[d] += raw(i, d);
            }
        }
        for m in mean.iter_mut() {
            *m /= n as f32;
        }
        let mut centered = vec![0f32; n * dim];
        for i in 0..n {
            let base = i * dim;
            let mut sum_sq = 0f64;
            for d in 0..dim {
                let v = raw(i, d) - mean[d];
                centered[base + d] = v;
                sum_sq += f64::from(v) * f64::from(v);
            }
            let scale = 1.0 / at_least(sum_sq.sqrt() as f32, 1e-12);
            for d in 0..dim {
                centered[base + d] *= scale;
            }
        }
        let hub_penalty = hub(&centered, n);
        let (text, has_text) = centered_masked(&f.text, TEXT_DIM);
        let (descriptor, has_descriptor) = centered_masked(&f.descriptor, TEXT_DIM);
        DenseReference {
            audio: centered,
            hub_penalty,
            text,
            has_text,
            descriptor,
            has_descriptor,
        }
    }
}

fn hub(centered: &[f32], n: usize) -> Vec<f32> {
    let dim = AUDIO_DIM;
    let mut penalty = vec![0f32; n];
    let limit = HUB_ANCHOR_SAMPLE;
    let anchors: Option<Vec<usize>> = (n > limit).then(|| {
        let mut perm: Vec<usize> = (0..n).collect();
        let mut rng = KotlinRandom::from_long(HUB_ANCHOR_SEED);
        for i in (1..n).rev() {
            let j = rng.next_int_until(i as i32 + 1) as usize;
            perm.swap(i, j);
        }
        perm.truncate(limit);
        perm
    });
    let candidates = anchors.as_ref().map_or(n, Vec::len);
    let k = HUB_TOPK.min(candidates - 1);
    let mut top = vec![0f32; k];
    for i in 0..n {
        top.fill(f32::NEG_INFINITY);
        for c in 0..candidates {
            let j = anchors.as_ref().map_or(c, |a| a[c]);
            if j == i {
                continue;
            }
            let mut dot = 0f32;
            for d in 0..dim {
                dot += centered[i * dim + d] * centered[j * dim + d];
            }
            let mut min_idx = 0;
            for t in 1..k {
                if top[t] < top[min_idx] {
                    min_idx = t;
                }
            }
            if dot > top[min_idx] {
                top[min_idx] = dot;
            }
        }
        let mut sum = 0f32;
        for t in &top {
            sum += t;
        }
        penalty[i] = sum / k as f32;
    }
    let mut mean = 0f32;
    for v in &penalty {
        mean += v;
    }
    mean /= n as f32;
    for v in penalty.iter_mut() {
        *v -= mean;
    }
    penalty
}

fn centered_masked(
    select: &[Option<Vec<f32>>],
    dim: usize,
) -> (Option<Vec<f32>>, Option<Vec<bool>>) {
    let n = select.len();
    let mut has = vec![false; n];
    let mut present = 0i32;
    let mut allocated: Option<Vec<f32>> = None;
    for i in 0..n {
        let Some(v) = select[i].as_ref().filter(|v| v.len() == dim) else {
            continue;
        };
        let length = norm(v);
        if !(length > 1e-9) {
            continue;
        }
        let rows = allocated.get_or_insert_with(|| vec![0f32; n * dim]);
        has[i] = true;
        present += 1;
        let scale = 1.0 / at_least(length, 1e-12);
        for d in 0..dim {
            rows[i * dim + d] = v[d] * scale;
        }
    }
    let Some(mut matrix) = allocated else {
        return (None, None);
    };
    let mut mean = vec![0f32; dim];
    for i in 0..n {
        if has[i] {
            for d in 0..dim {
                mean[d] += matrix[i * dim + d];
            }
        }
    }
    for m in mean.iter_mut() {
        *m /= present as f32;
    }
    for i in 0..n {
        if !has[i] {
            continue;
        }
        let mut sum_sq = 0f64;
        for d in 0..dim {
            let v = matrix[i * dim + d] - mean[d];
            matrix[i * dim + d] = v;
            sum_sq += f64::from(v) * f64::from(v);
        }
        let scale = 1.0 / at_least(sum_sq.sqrt() as f32, 1e-12);
        for d in 0..dim {
            matrix[i * dim + d] *= scale;
        }
    }
    (Some(matrix), Some(has))
}

fn dense(matrix: &[f32], dim: usize, a: usize, b: usize) -> f32 {
    let mut dot = 0f32;
    for d in 0..dim {
        dot += matrix[a * dim + d] * matrix[b * dim + d];
    }
    dot
}

fn bits(v: &[f32]) -> Vec<u32> {
    v.iter().map(|x| x.to_bits()).collect()
}

fn same_rows(label: &str, rows: Option<&CentredRows>, matrix: Option<&Vec<f32>>, dim: usize) {
    let Some(matrix) = matrix else {
        assert!(rows.is_none(), "{label}");
        return;
    };
    let actual = rows.unwrap_or_else(|| panic!("{label}: missing"));
    let mut row = vec![0f32; dim];
    let mut mismatches = 0;
    for r in 0..N {
        actual.copy_row(r, &mut row, 0);
        for d in 0..dim {
            if row[d].to_bits() != matrix[r * dim + d].to_bits() {
                mismatches += 1;
            }
        }
    }
    assert_eq!(
        0, mismatches,
        "{label}: centred floats differ from the dense build"
    );
}

fn matches_the_dense_build(snapshot: &SmartSnapshot, f: &mut Fixture) {
    let reference = DenseReference::new(f);
    assert_eq!(N, snapshot.size());
    same_rows(
        "audio",
        Some(snapshot.centered_audio()),
        Some(&reference.audio),
        AUDIO_DIM,
    );
    same_rows(
        "text",
        snapshot.centered_text(),
        reference.text.as_ref(),
        TEXT_DIM,
    );
    same_rows(
        "descriptor",
        snapshot.centered_descriptor(),
        reference.descriptor.as_ref(),
        snapshot.descriptor_dim(),
    );
    assert_eq!(reference.has_text.as_deref(), snapshot.has_text());
    assert_eq!(
        reference.has_descriptor.as_deref(),
        snapshot.has_descriptor()
    );
    assert_eq!(
        bits(&reference.hub_penalty),
        bits(snapshot.hub_penalty()),
        "hub penalty"
    );

    let all: Vec<usize> = (0..N).collect();
    for r in [0, 3, 5, 1_000, N - 1] {
        let mut expected_audio = vec![0f32; N];
        batch_dots(
            &reference.audio,
            AUDIO_DIM,
            &reference.audio,
            r * AUDIO_DIM,
            &all,
            N,
            &mut expected_audio,
        );
        assert_eq!(
            bits(&expected_audio),
            bits(&snapshot.centered_cosines(Some(r))),
            "audio scan from {r}"
        );
        let actual_descriptor = snapshot.descriptor_cosines(Some(r));
        let has = reference.has_descriptor.as_ref().unwrap();
        if !has[r] {
            assert!(actual_descriptor.is_none());
        } else {
            let rows: Vec<usize> = (0..N).filter(|&i| has[i]).collect();
            let mut expected = vec![0f32; N];
            let dd = snapshot.descriptor_dim();
            let m = reference.descriptor.as_ref().unwrap();
            batch_dots(m, dd, m, r * dd, &rows, rows.len(), &mut expected);
            assert_eq!(
                bits(&expected),
                bits(&actual_descriptor.unwrap()),
                "descriptor scan from {r}"
            );
        }
        for other in [1, 2, 7, 10, 999, N - 2] {
            assert_eq!(
                dense(&reference.audio, AUDIO_DIM, r, other).to_bits(),
                snapshot.centered_cosine(Some(r), Some(other)).to_bits()
            );
            let has_text = reference.has_text.as_ref().unwrap();
            let text_expected = (has_text[r] && has_text[other])
                .then(|| dense(reference.text.as_ref().unwrap(), TEXT_DIM, r, other));
            assert_eq!(
                text_expected.map(f32::to_bits),
                snapshot.text_cosine(Some(r), Some(other)).map(f32::to_bits)
            );
            let query: Vec<f32> = (0..AUDIO_DIM).map(|_| f.random.next_float()).collect();
            let mut expected_with = 0f32;
            for d in 0..AUDIO_DIM {
                expected_with += query[d] * reference.audio[other * AUDIO_DIM + d];
            }
            assert_eq!(
                expected_with.to_bits(),
                snapshot.centered_audio().dot_with(&query, other).to_bits()
            );
        }
    }
}

#[test]
fn every_centred_float_hub_penalty_and_scan_matches_the_dense_build() {
    let mut f = fixture();
    let ids = ids();
    let snapshot = SmartSnapshot::build(&tracks(&f, &ids)).unwrap();
    matches_the_dense_build(&snapshot, &mut f);
}

/// The Kotlin runs this with every row in a store that hands out no arrays (Android's mapped rows).
/// Here the counterpart is the other storage: audio and text rows that are exact halves (the phone's
/// half stores) are kept as halves, and every float read back must still be the dense build's.
#[test]
fn half_rows_match_the_dense_build() {
    let mut f = fixture();
    for v in f.audio.iter_mut() {
        for x in v.iter_mut() {
            *x = half::round(*x);
        }
    }
    for v in f.text.iter_mut().flatten() {
        for x in v.iter_mut() {
            *x = half::round(*x);
        }
    }
    let ids = ids();
    let snapshot = SmartSnapshot::build(&tracks(&f, &ids)).unwrap();
    assert_eq!(
        snapshot.raw_audio().value_bytes(),
        N * AUDIO_DIM * 2,
        "kept as halves"
    );
    matches_the_dense_build(&snapshot, &mut f);
}

/// Rows with equal keys take the first one's descriptor without asking for it again: the same snapshot.
#[test]
fn descriptor_keys_skip_repeats_and_change_nothing() {
    let mut f = fixture();
    let ids = ids();
    let calls = AtomicUsize::new(0);
    let key_of = |t: &SmartTrack<'_>| t.descriptor.map(bits);
    let descriptor_of = |t: &SmartTrack<'_>| {
        calls.fetch_add(1, Ordering::Relaxed);
        t.descriptor.map(<[f32]>::to_vec)
    };
    let keyed = SmartSnapshot::build_with(
        &tracks(&f, &ids),
        BuildOptions {
            descriptor_key_of: Some(&key_of),
            descriptor_of: Some(&descriptor_of),
            ..BuildOptions::default()
        },
    )
    .unwrap();
    let distinct: std::collections::HashSet<Vec<u32>> =
        f.descriptor.iter().flatten().map(|d| bits(d)).collect();
    let nulls = f.descriptor.iter().filter(|d| d.is_none()).count();
    // One call per distinct key, plus the width probe's first call and the null-descriptor rows.
    assert!(
        calls.load(Ordering::Relaxed) <= distinct.len() + 1 + nulls,
        "calls {}",
        calls.load(Ordering::Relaxed)
    );
    matches_the_dense_build(&keyed, &mut f);
}

#[test]
fn a_snapshot_holds_one_descriptor_row_per_distinct_descriptor() {
    let f = fixture();
    let ids = ids();
    let snapshot = SmartSnapshot::build(&tracks(&f, &ids)).unwrap();
    let rows = snapshot.centered_descriptor().unwrap();
    let distinct: std::collections::HashSet<Vec<u32>> =
        f.descriptor.iter().flatten().map(|d| bits(d)).collect();
    assert!(distinct.len() < N, "the fixture shares descriptors");
    assert_eq!(Some(distinct.len()), rows.stored_rows());
}
