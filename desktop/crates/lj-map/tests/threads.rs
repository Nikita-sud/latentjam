// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The number of threads never changes the map: every stage on one thread and on several, bit for
//! bit; also while the number allowed changes from round to round, as it does when music starts
//! and stops. (`examples/map_digest.rs` compares whole libraries of every size, the refresh of a
//! large one included.)

use std::cell::Cell;
use std::collections::HashMap;
use std::sync::Arc;

use lj_map::kt::layout_progress::{no_progress, Control};
use lj_map::kt::library_layout::LayoutPoint;
use lj_map::kt::library_layout_refresh::ReductionCapture;
use lj_map::kt::library_vector_fusion::VectorIndex;
use lj_map::kt::library_vector_rows::{rows_from_indexes, LibraryVectorRows, SharedIndex};
use lj_map::kt::sampled_tsne::{reduce_rows, RowReader};
use lj_map::kt::workers::Workers;
use lj_map::kt::{barnes_hut_tsne as bh, library_layout_refresh, tsne};

const AUDIO: usize = 24;
const TEXT: usize = 12;

struct Table(HashMap<String, Vec<f32>>);

impl VectorIndex for Table {
    fn vector(&self, id: &str) -> Option<Vec<f32>> {
        self.0.get(id).cloned()
    }
}

/// Floats in `[-1, 1)`, from the same generator each time.
struct Random(u64);

impl Random {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 40) as f32 / (1u64 << 23) as f32 - 1.0
    }
}

/// `n` tracks in five groups.
fn rows(n: usize) -> LibraryVectorRows<'static> {
    let mut ids = Vec::new();
    let (mut audio, mut text) = (HashMap::new(), HashMap::new());
    for i in 0..n {
        let id = format!("track-{i:04}");
        let mut own = Random((i as u64 + 1) * 0x9e37_79b9);
        let mut group = Random((i % 5) as u64 + 77);
        let mut vector = |dim: usize| -> Vec<f32> {
            (0..dim).map(|_| group.next() + 0.4 * own.next()).collect()
        };
        audio.insert(id.clone(), vector(AUDIO));
        if i % 7 != 3 {
            text.insert(id.clone(), vector(TEXT));
        }
        ids.push(id);
    }
    rows_from_indexes(
        &ids,
        Arc::new(Table(audio)) as SharedIndex<'static>,
        Some(Arc::new(Table(text)) as SharedIndex<'static>),
        AUDIO,
        TEXT,
    )
    .expect("the library has rows")
}

/// Runs `stage` on one thread, on several, and on a number that changes at every question.
fn on_any_threads<R: PartialEq>(what: &str, stage: impl Fn(&mut Control) -> R) -> R {
    let run = |most: usize, now: Option<&dyn Fn() -> usize>| {
        let mut active = || true;
        let mut progress = no_progress;
        let mut control = Control::new(&mut active, &mut progress).with_workers(Workers {
            most,
            now,
            on_start: None,
        });
        stage(&mut control)
    };
    let alone = run(1, None);
    for most in [2, 3, 8] {
        assert!(run(most, None) == alone, "{what} on {most} threads");
    }
    let asked = Cell::new(0usize);
    let now = || {
        asked.set(asked.get() + 1);
        asked.get() % 5
    };
    assert!(run(4, Some(&now)) == alone, "{what} on changing threads");
    assert!(asked.get() > 0);
    alone
}

fn bits(values: &[f32]) -> Vec<u32> {
    values.iter().map(|v| v.to_bits()).collect()
}

fn drawn(points: &[LayoutPoint]) -> Vec<(String, u32, u32)> {
    points
        .iter()
        .map(|p| (p.track_id.clone(), p.x.to_bits(), p.y.to_bits()))
        .collect()
}

#[test]
fn a_whole_layout_does_not_depend_on_the_threads() {
    // More than one block of rows; neither library fills its last group of sixteen.
    const N: usize = 277;
    on_any_threads("the reduction", |c| {
        let source = rows(N);
        let shared = RowReader::Shared(source.shared().expect("rows several threads can read"));
        let mut captured = ReductionCapture::default();
        let reduced = reduce_rows(shared, N, source.dim(), 50, 9, Some(&mut captured), c)
            .expect("not cancelled");
        (
            bits(&reduced),
            bits(&captured.mean.unwrap()),
            bits(&captured.basis.unwrap()),
            captured.hashes.unwrap(),
        )
    });
    on_any_threads("a build", |c| {
        let built =
            library_layout_refresh::build(&mut rows(101), &HashMap::new(), "t", c, i64::MAX)
                .expect("not cancelled")
                .expect("a layout");
        drawn(&built.points)
    });
}

#[test]
fn the_large_librarys_optimizer_does_not_depend_on_the_threads() {
    const N: usize = 333;
    const DIM: usize = 6;
    let mut random = Random(5);
    let rows: Vec<f32> = (0..N * DIM).map(|_| random.next()).collect();
    on_any_threads("Barnes-Hut", |c| {
        let e = bh::embed_with_neighbours(&rows, N, DIM, 3, None, c, 60, 20, 0);
        let lists = e.neighbours.expect("not cancelled");
        (
            bits(&e.coordinates),
            lists.index.clone(),
            bits(&lists.distance),
        )
    });
    on_any_threads("the exact affinities", |c| {
        bits(&tsne::affinities_with(&rows, N, DIM, c))
    });
}
