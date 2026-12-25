// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `LibraryLayoutRefreshTest.kt` (`core/smart/src/androidHostTest/.../cluster`), test for test.

use std::collections::HashMap;

use super::super::library_vector_fusion::LibraryVectorSource;
use super::super::map_refresh_state::map_refresh_state_codec as codec;
use super::super::test_support::{hierarchical_fixture, with_active, with_control, KotlinRandom};
use super::*;

type Previous = HashMap<String, [f32; 2]>;

fn rows_of<'a>(
    ids: &[String],
    matrix: &'a [f32],
    dim: usize,
    source: LibraryVectorSource,
) -> LibraryVectorRows<'a> {
    // The Kotlin uses `matrix.contentHashCode()`; any content identity serves.
    let fingerprint = map_refresh_rows::hash(matrix, matrix.len());
    LibraryVectorRows::new(
        ids.to_vec(),
        dim,
        source,
        fingerprint,
        move |start, count, out: &mut [f32]| {
            out[..count * dim].copy_from_slice(&matrix[start * dim..(start + count) * dim])
        },
        || true,
    )
}

fn audio_rows<'a>(ids: &[String], matrix: &'a [f32], dim: usize) -> LibraryVectorRows<'a> {
    rows_of(ids, matrix, dim, LibraryVectorSource::Audio)
}

fn state_of(snapshot: &MapRefreshSnapshot) -> MapRefreshState {
    codec::read(codec::encode(snapshot).unwrap()).expect("a stored state reads back")
}

fn positions(points: &[LayoutPoint]) -> Previous {
    points
        .iter()
        .map(|p| (p.track_id.clone(), [p.x, p.y]))
        .collect()
}

struct Fixture {
    ids: Vec<String>,
    rows: Vec<f32>,
    dim: usize,
}

fn fixture(n: usize, seed: i32) -> Fixture {
    let f = hierarchical_fixture(n, seed, 96);
    Fixture {
        ids: f.ids,
        rows: f.rows,
        dim: f.dim,
    }
}

fn subset(f: &Fixture, keep: impl Fn(usize) -> bool) -> (Vec<String>, Vec<f32>) {
    let rows: Vec<usize> = (0..f.ids.len()).filter(|&i| keep(i)).collect();
    let mut m = Vec::with_capacity(rows.len() * f.dim);
    for &r in &rows {
        m.extend_from_slice(&f.rows[r * f.dim..(r + 1) * f.dim]);
    }
    (rows.iter().map(|&r| f.ids[r].clone()).collect(), m)
}

fn build_plain(rows: &mut LibraryVectorRows, previous: &Previous) -> MapLayoutResult {
    with_control(|c| build(rows, previous, "v", c, i64::MAX))
        .unwrap()
        .unwrap()
}

fn refresh_plain(
    rows: &mut LibraryVectorRows,
    previous: &Previous,
    state: &MapRefreshState,
    version: &str,
) -> Option<MapLayoutResult> {
    with_control(|c| refresh(rows, previous, state, version, c, false, None)).unwrap()
}

#[test]
fn a_full_build_through_the_refresh_entry_point_draws_todays_map_and_stores_its_state() {
    let f = fixture(2_100, 3);
    let today = with_control(|c| {
        compute(
            &mut audio_rows(&f.ids, &f.rows, f.dim),
            &Previous::new(),
            c,
            i64::MAX,
        )
    })
    .unwrap()
    .unwrap();
    let built = build_plain(&mut audio_rows(&f.ids, &f.rows, f.dim), &Previous::new());
    assert_eq!(today, built.points);
    let snapshot = built.snapshot.unwrap();
    assert_eq!(f.ids, snapshot.ids);
    assert_eq!(library_layout::COMPONENTS, snapshot.components);
    assert_eq!(NEIGHBORS, snapshot.neighbours);
    let reduced = library_layout::reduce_for_embedding(&mut f.rows.clone(), f.ids.len(), f.dim);
    assert_eq!(reduced, snapshot.reduced);
    let exact = barnes_hut_tsne::nearest_neighbours(
        &reduced,
        f.ids.len(),
        snapshot.components,
        snapshot.neighbours,
        &mut || true,
    )
    .unwrap();
    assert_eq!(exact.index, snapshot.neighbour_ids);
}

/// Kotlin's `List.shuffled(random)`: Fisher-Yates from the end with `nextInt(i + 1)`.
fn shuffled(mut list: Vec<i64>, random: &mut KotlinRandom) -> Vec<i64> {
    for i in (1..list.len()).rev() {
        let j = random.next_int_until(i as i32 + 1) as usize;
        list.swap(i, j);
    }
    list
}

#[test]
fn patched_neighbour_lists_equal_an_exact_search_over_random_mixes_of_additions_changes_and_removals(
) {
    let mut random = KotlinRandom::new(11);
    for trial in 0..6 {
        let n0 = (220 + random.next_int_until(60)) as usize;
        let k = 8;
        let kk = 20;
        let old: Vec<f32> = (0..n0 * k).map(|_| random.next_float()).collect();
        let old_nb = barnes_hut_tsne::nearest_neighbours(&old, n0, k, kk, &mut || true).unwrap();
        let old_ids: Vec<String> = (0..n0).map(|i| format!("t{i}")).collect();
        let state = state_of(
            &MapRefreshSnapshot::new(
                "v".into(),
                LibraryVectorSource::Audio,
                1,
                old_ids,
                k,
                k,
                kk,
                1.0,
                vec![0.0; k],
                vec![0.0; k * k],
                old.clone(),
                old_nb.index.clone(),
                vec![0; n0],
                0,
                false,
            )
            .unwrap(),
        );
        let removed: Vec<bool> = (0..n0)
            .map(|_| random.next_int_until(100) < 3 + trial)
            .collect();
        let mut changed = vec![false; n0];
        for (i, slot) in changed.iter_mut().enumerate() {
            *slot = !removed[i] && random.next_int_until(100) < 2 + trial;
        }
        let kept: Vec<i64> = (0..n0).filter(|&i| !removed[i]).map(|i| i as i64).collect();
        let added = 1 + random.next_int_until(6 + 3 * trial);
        let mut order = kept;
        order.extend((0..added as i64).map(|i| -1 - i));
        let order = shuffled(order, &mut random);
        let n = order.len();
        let mut reduced = vec![0.0f32; n * k];
        let mut flagged = vec![false; n];
        let mut state_of_row = vec![-1i32; n];
        for (i, &src) in order.iter().enumerate() {
            if src >= 0 && !changed[src as usize] {
                let s = src as usize;
                reduced[i * k..(i + 1) * k].copy_from_slice(&old[s * k..(s + 1) * k]);
                state_of_row[i] = src as i32;
            } else {
                for c in 0..k {
                    reduced[i * k + c] = random.next_float();
                }
                flagged[i] = true;
            }
        }
        let mut current_of = vec![-1i32; n0];
        for i in 0..n {
            if state_of_row[i] >= 0 {
                current_of[state_of_row[i] as usize] = i as i32;
            }
        }
        let patched = patch_neighbours::<()>(
            &reduced,
            n,
            k,
            kk,
            &flagged,
            &state_of_row,
            &current_of,
            &state,
            &mut |_| Ok(()),
        )
        .unwrap();
        let exact = barnes_hut_tsne::nearest_neighbours(&reduced, n, k, kk, &mut || true).unwrap();
        assert_eq!(exact.index, patched.index, "trial {trial}");
        assert_eq!(exact.distance, patched.distance, "trial {trial}");
    }
}

/// The refresh, computed independently with an exact neighbour search (what the patch must equal).
fn reference(
    ids: &[String],
    matrix: &[f32],
    dim: usize,
    state: &MapRefreshState,
    previous: &Previous,
) -> Vec<LayoutPoint> {
    let n = ids.len();
    let k = state.components;
    let kk = NEIGHBORS.min(n - 1);
    let stored: HashMap<&str, usize> = state
        .ids
        .iter()
        .enumerate()
        .map(|(i, id)| (id.as_str(), i))
        .collect();
    let mut reduced = vec![0.0f32; n * k];
    let mut flagged = vec![false; n];
    for i in 0..n {
        let mut row = matrix[i * dim..(i + 1) * dim].to_vec();
        match stored.get(ids[i].as_str()) {
            Some(&s) if state.hash(s) == map_refresh_rows::hash(&row, dim) => {
                state.reduced_row(s, &mut reduced, i * k)
            }
            _ => {
                flagged[i] = true;
                sampled_tsne::center_and_unitize(&mut row, &state.mean, dim);
                pca::project(&row, dim, &state.basis, k, &mut reduced, i * k);
                sampled_tsne::unitize(&mut reduced, i * k, k);
            }
        }
    }
    let nb = barnes_hut_tsne::nearest_neighbours(&reduced, n, k, kk, &mut || true).unwrap();
    let mut y = vec![0.0f32; n * 2];
    let (mut cx, mut cy, mut c) = (0.0f32, 0.0f32, 0);
    for id in ids {
        if let Some(p) = previous.get(id) {
            cx += p[0];
            cy += p[1];
            c += 1;
        }
    }
    cx /= c as f32;
    cy /= c as f32;
    for i in 0..n {
        match previous.get(&ids[i]) {
            Some(p) if !flagged[i] => {
                y[i * 2] = p[0];
                y[i * 2 + 1] = p[1];
            }
            _ => {
                y[i * 2] = cx;
                y[i * 2 + 1] = cy;
            }
        }
    }
    let factor = state.raw_spread / map_refresh_rows::spread(&y);
    for v in y.iter_mut() {
        *v *= factor;
    }
    let start = y.clone();
    for i in 0..n {
        if !flagged[i] {
            continue;
        }
        let (mut x, mut z, mut t) = (0.0f32, 0.0f32, 0);
        for s in 0..kk {
            let j = nb.index[i * kk + s] as usize;
            if flagged[j] {
                continue;
            }
            x += start[j * 2];
            z += start[j * 2 + 1];
            t += 1;
            if t == 5 {
                break;
            }
        }
        if t > 0 {
            y[i * 2] = x / t as f32;
            y[i * 2 + 1] = z / t as f32;
        }
    }
    let p = barnes_hut_tsne::joint_probabilities(&nb, n, kk, &mut || true).unwrap();
    let mut e = tsne::initial_positions(n, 0x1A_7E27, Some(&y));
    with_control(|control| {
        barnes_hut_tsne::optimize(
            &p,
            n,
            &mut e,
            control,
            150,
            0,
            tsne::EXAGGERATION_ITERATIONS,
        )
    });
    library_layout::normalize(
        ids,
        &library_layout::align_to_previous(ids, &e, previous, n),
        n,
    )
}

#[test]
fn a_refresh_equals_the_reference_refresh_bit_for_bit_and_marks_small_changes_clean() {
    let f = fixture(2_200, 5);
    let (old_ids, old_rows) = subset(&f, |i| i % 100 != 7);
    let built = build_plain(
        &mut audio_rows(&old_ids, &old_rows, f.dim),
        &Previous::new(),
    );
    let state = state_of(built.snapshot.as_ref().unwrap());
    let previous = positions(&built.points);
    let refreshed = refresh_plain(
        &mut audio_rows(&f.ids, &f.rows, f.dim),
        &previous,
        &state,
        "v",
    )
    .unwrap();
    assert!(refreshed.refreshed);
    assert_eq!(22, refreshed.changed_since_full);
    assert!(!refreshed.stale, "a 1 % change is not stale");
    assert_eq!(
        reference(&f.ids, &f.rows, f.dim, &state, &previous),
        refreshed.points
    );
    let snap = refreshed.snapshot.unwrap();
    let exact = barnes_hut_tsne::nearest_neighbours(
        &snap.reduced,
        f.ids.len(),
        snap.components,
        snap.neighbours,
        &mut || true,
    )
    .unwrap();
    assert_eq!(exact.index, snap.neighbour_ids);
}

#[test]
fn refresh_declines_what_it_cannot_do_and_marks_larger_changes_stale() {
    let f = fixture(2_300, 9);
    let built = build_plain(&mut audio_rows(&f.ids, &f.rows, f.dim), &Previous::new());
    let state = state_of(built.snapshot.as_ref().unwrap());
    let previous = positions(&built.points);
    let rows = || audio_rows(&f.ids, &f.rows, f.dim);
    assert!(refresh_plain(&mut rows(), &previous, &state, "other-version").is_none());
    assert!(refresh_plain(
        &mut rows_of(
            &f.ids,
            &f.rows,
            f.dim,
            LibraryVectorSource::AudioAndMetadata
        ),
        &previous,
        &state,
        "v"
    )
    .is_none());
    let same = refresh_plain(&mut rows(), &previous, &state, "v").unwrap();
    assert_eq!(0, same.changed_since_full);
    assert!(!same.stale);
    let changed = |share: f64| -> Vec<f32> {
        let mut m = f.rows.clone();
        let mut random = KotlinRandom::new(1);
        for i in 0..f.ids.len() {
            if random.next_double() < share {
                for d in 0..f.dim {
                    m[i * f.dim + d] = random.next_float();
                }
            }
        }
        m
    };
    let three_rows = changed(0.03);
    let three = refresh_plain(
        &mut audio_rows(&f.ids, &three_rows, f.dim),
        &previous,
        &state,
        "v",
    )
    .unwrap();
    assert!(three.stale);
    let thirty_rows = changed(0.30);
    assert!(refresh_plain(
        &mut audio_rows(&f.ids, &thirty_rows, f.dim),
        &previous,
        &state,
        "v"
    )
    .is_none());
    let (fewer_ids, fewer_rows) = subset(&f, |i| i % 200 != 0);
    let fewer = refresh_plain(
        &mut audio_rows(&fewer_ids, &fewer_rows, f.dim),
        &previous,
        &state,
        "v",
    )
    .unwrap();
    assert_eq!(12, fewer.changed_since_full);
    let again = refresh_plain(
        &mut rows(),
        &positions(&fewer.points),
        &state_of(fewer.snapshot.as_ref().unwrap()),
        "v",
    )
    .unwrap();
    assert_eq!(24, again.changed_since_full);
    let small = fixture(1_500, 2);
    assert!(build_plain(
        &mut audio_rows(&small.ids, &small.rows, small.dim),
        &Previous::new()
    )
    .snapshot
    .is_none());
    assert!(refresh_plain(
        &mut audio_rows(&small.ids, &small.rows, small.dim),
        &previous,
        &state,
        "v"
    )
    .is_none());
}

#[test]
fn a_cancelled_refresh_throws_instead_of_returning_a_partial_map() {
    let f = fixture(2_100, 4);
    let built = build_plain(&mut audio_rows(&f.ids, &f.rows, f.dim), &Previous::new());
    let state = state_of(built.snapshot.as_ref().unwrap());
    let mut polls = 0;
    let result = with_active(
        &mut || {
            polls += 1;
            polls < 200
        },
        |c| {
            refresh(
                &mut audio_rows(&f.ids, &f.rows, f.dim),
                &positions(&built.points),
                &state,
                "v",
                c,
                false,
                None,
            )
        },
    );
    assert_eq!(
        Err(LayoutError::Cancelled("Map refresh cancelled")),
        result.map(|r| r.is_some())
    );
}

#[test]
fn map_refresh_rows_hash_and_spread() {
    // Not in the Kotlin test: the FNV-1a of `MapRefreshRows.hash` reads the raw bits zero-extended.
    assert_eq!(-0x340d_631b_7bdd_dcdb, map_refresh_rows::hash(&[], 0));
    assert_ne!(
        map_refresh_rows::hash(&[0.0], 1),
        map_refresh_rows::hash(&[-0.0], 1)
    );
    assert_eq!(1.0, map_refresh_rows::spread(&[-1.0, 0.0, 1.0, 0.0]));
}
