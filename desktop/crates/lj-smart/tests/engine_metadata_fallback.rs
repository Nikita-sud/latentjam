// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `MetadataFallbackQueueTest.kt`: the first-run queue from trusted metadata vectors.

use lj_analysis::index::VectorTable;
use lj_history::types::TrackId;
use lj_smart::chain::metadata_fallback::{build, TextRows};
use lj_smart::{SmartHistoryEvent, TrackDescriptor};

/// `InMemoryVectorIndex(dim = 3)`: rows normalised on the way in.
struct Index(VectorTable);

impl Index {
    fn new() -> Index {
        Index(VectorTable::new(3, false))
    }

    fn upsert(&mut self, id: &str, v: [f32; 3]) {
        self.0.upsert(id, &v).expect("row");
    }
}

impl TextRows for Index {
    fn text_row(&self, id: &str) -> Option<Vec<f32>> {
        self.0.vector(id)
    }
}

fn track(id: &str, artist: Option<&str>, genre: Option<&str>) -> TrackDescriptor {
    TrackDescriptor {
        id: id.into(),
        title: Some(format!("Title {id}")),
        artist: artist.map(str::to_string),
        genre: genre.map(str::to_string),
        year: Some(2020),
        ..TrackDescriptor::default()
    }
}

fn ids(tracks: &[TrackDescriptor]) -> Vec<String> {
    tracks.iter().map(|t| t.id.clone()).collect()
}

fn event(id: &str, at: i64) -> SmartHistoryEvent {
    SmartHistoryEvent {
        track_id: TrackId::new(id),
        started_at_ms: at,
        played_fraction: 1.0,
        completed: true,
        skipped: false,
    }
}

#[test]
fn untagged_artists_do_not_block_a_metadata_queue() {
    let tracks: Vec<TrackDescriptor> = (0..=12)
        .map(|row| track(&format!("unknown-{row}"), None, Some("Rock")))
        .collect();
    let mut index = Index::new();
    for t in &tracks {
        index.upsert(&t.id, [1.0, 0.0, 0.0]);
    }
    let queue = build(&tracks[0], &tracks[1..], 12, Some(&index), &[], &[]);
    assert_eq!(queue, ids(&tracks[1..]));
}

#[test]
fn a_shared_title_across_artists_is_allowed_but_a_same_artist_remaster_stays_out() {
    let mut seed = track("seed", Some("Seed Artist"), Some("Rock"));
    seed.title = Some("Intro".into());
    let mut copy = track("copy", Some("Seed Artist"), Some("Rock"));
    copy.title = Some("Intro (Remaster)".into());
    let mut other = track("other", Some("Other Artist"), Some("Rock"));
    other.title = Some("Intro (Version 2)".into());
    let mut index = Index::new();
    for t in [&seed, &copy, &other] {
        index.upsert(&t.id, [1.0, 0.0, 0.0]);
    }
    let queue = build(&seed, &[copy, other.clone()], 12, Some(&index), &[], &[]);
    assert_eq!(queue, vec![other.id]);
}

#[test]
fn a_cold_audio_index_orders_by_trusted_text_similarity() {
    let seed = track("seed", Some("Seed Artist"), Some("Rock"));
    let rock = track("rock", Some("Other Artist"), Some("Rock"));
    let dance = track("dance", Some("Dance Artist"), Some("Dance"));
    let mut index = Index::new();
    index.upsert(&seed.id, [1.0, 0.0, 0.0]);
    index.upsert(&rock.id, [0.98, 0.02, 0.0]);
    index.upsert(&dance.id, [0.0, 1.0, 0.0]);
    let queue = build(
        &seed,
        &[dance.clone(), rock.clone()],
        2,
        Some(&index),
        &[],
        &[],
    );
    assert_eq!(queue, vec![rock.id, dance.id]);
}

#[test]
fn a_seed_without_a_text_row_gets_no_queue() {
    let seed = track("seed", Some("Seed Artist"), None);
    let candidate = track("candidate", Some("Other Artist"), Some("Rock"));
    let mut index = Index::new();
    index.upsert(&candidate.id, [1.0, 0.0, 0.0]);
    assert!(build(&seed, &[candidate], 12, Some(&index), &[], &[]).is_empty());
}

#[test]
fn no_text_index_or_no_length_gives_no_queue() {
    let seed = track("seed", Some("Seed Artist"), Some("Rock"));
    let other = track("other", Some("Other Artist"), Some("Rock"));
    let mut index = Index::new();
    index.upsert(&seed.id, [1.0, 0.0, 0.0]);
    index.upsert(&other.id, [1.0, 0.0, 0.0]);
    assert!(build(&seed, std::slice::from_ref(&other), 12, None, &[], &[]).is_empty());
    assert!(build(&seed, &[other], 0, Some(&index), &[], &[]).is_empty());
}

#[test]
fn artist_spacing_holds_in_metadata_queues() {
    let seed = track("seed", Some("Seed Artist"), Some("Pop"));
    let same = track("same", Some("Seed Artist"), Some("Pop"));
    let other = track("other", Some("Other Artist"), Some("Pop"));
    let mut index = Index::new();
    index.upsert(&seed.id, [1.0, 0.0, 0.0]);
    index.upsert(&same.id, [1.0, 0.0, 0.0]);
    index.upsert(&other.id, [0.9, 0.1, 0.0]);
    let queue = build(&seed, &[same, other.clone()], 2, Some(&index), &[], &[]);
    assert_eq!(queue[0], other.id);
}

#[test]
fn a_fresh_equally_close_track_leads_one_heard_today() {
    let seed = track("seed", Some("Seed Artist"), Some("Rock"));
    let recent = track("recent", Some("Recent Artist"), Some("Rock"));
    let fresh = track("fresh", Some("Fresh Artist"), Some("Rock"));
    let mut index = Index::new();
    for t in [&seed, &recent, &fresh] {
        index.upsert(&t.id, [1.0, 0.0, 0.0]);
    }
    let now = 1_000_000_000i64;
    let history = [event("recent", now - 60_000), event("seed", now)];
    let queue = build(
        &seed,
        &[recent, fresh.clone()],
        2,
        Some(&index),
        &history,
        &[],
    );
    assert_eq!(queue[0], fresh.id);
}

#[test]
fn a_marked_companion_wins_a_metadata_tie() {
    let seed = track("seed", Some("Seed Artist"), Some("Rock"));
    let plain = track("plain", Some("Plain Artist"), Some("Rock"));
    let companion = track("companion", Some("Companion Artist"), Some("Rock"));
    let mut index = Index::new();
    for t in [&seed, &plain, &companion] {
        index.upsert(&t.id, [1.0, 0.0, 0.0]);
    }
    let groups = vec![vec![seed.id.clone(), companion.id.clone()]];
    let queue = build(
        &seed,
        &[plain, companion.clone()],
        1,
        Some(&index),
        &[],
        &groups,
    );
    assert_eq!(queue, vec![companion.id]);
}

#[test]
fn metadata_quotas_rotate_distinct_groups_and_collapse_duplicate_membership() {
    let seed = track("seed", Some("Seed Artist"), Some("Rock"));
    let ordinary: Vec<TrackDescriptor> = (0..6)
        .map(|row| {
            track(
                &format!("ordinary-{row}"),
                Some(&format!("Ordinary Artist {row}")),
                Some("Rock"),
            )
        })
        .collect();
    let first = track("group-a", Some("Group A Artist"), Some("Dance"));
    let second = track("group-b", Some("Group B Artist"), Some("Jazz"));
    let mut index = Index::new();
    index.upsert(&seed.id, [1.0, 0.0, 0.0]);
    for t in &ordinary {
        index.upsert(&t.id, [1.0, 0.0, 0.0]);
    }
    index.upsert(&first.id, [0.0, 1.0, 0.0]);
    index.upsert(&second.id, [0.0, 0.0, 1.0]);
    let group_a = vec![seed.id.clone(), first.id.clone()];
    let group_b = vec![seed.id.clone(), second.id.clone()];
    let mut library = ordinary;
    library.push(first.clone());
    library.push(second.clone());
    let groups = vec![group_a.clone(), group_a, group_b];
    let queue = build(&seed, &library, 6, Some(&index), &[], &groups);
    assert_eq!(queue[2], first.id);
    assert_eq!(queue[5], second.id);
}
