// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `SmartChain.kt` (core/smart, `smart.chain`): the SMART walk through the library from the
//! listener's pick — `ChainResult`, `PickTrace`, `ChainWalk`, `SmartChain.build` and its pool, plus
//! the file's `topRows` and `soundBackedZ`.
//!
//! Ported without the learned scorer (`PredictorRuntime`): the app binds no runtime since 0.8.1, so
//! `live` is always false there. Every scorer logit is then 0, the encoder state is empty, and the
//! pool's state ranking is the anchor ranking, exactly the branches this file takes. The
//! diagnostics-only `PersonalDiagnostics` hooks (null in the app) are left out too.
//!
//! Floats follow the Kotlin operation for operation: `Float` arithmetic stays `f32`, `ln` goes
//! through `Double` ([`ln_f32`]), sorts are stable with `Float.compareTo`, and a strict `>` keeps the
//! first of equal scores.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};

use lj_history::types::TrackId;

use super::chain_config as cfg;
use super::companion::CompanionMembership;
use super::rerank;
use super::snapshot_space::{ChainKeys, ChainSnapshot};
use super::space::ChainSpace;
use super::theme_pool;
use super::tuning::{duration_sanity_multiplier, ChainTuning, CompanionPoints};
use crate::kt::{
    coerce_at_least_f32, coerce_in_f32, ln_f32, max_f32, min_f32, sort_by_descending_f32,
};
use crate::personal::recency::RecencyRerank;
use crate::personal::term::{PersonalTerm, RecencyMode, HABIT};
use crate::snapshot::{reanchor, semantic_z, AUDIO_DIM};
use crate::text::metadata::{
    adjust_multiplier, seed_genre_support, seed_intent_multiplier, TrackMeta,
};
use crate::text::queue_classes::QueueClasses;
use crate::types::SmartHistoryEvent;

/// `PredictorRuntime.POOL_SIZE`: the candidate pool's size (the scorer graph's slots).
pub const POOL_SIZE: usize = 100;

/// `SmartChain.SESSION_GAP_MS`: a gap longer than this between plays ends a listening session.
pub const SESSION_GAP_MS: i64 = 30 * 60 * 1_000;

/// The tuning the engine plans with (`ChainTuning` with the app's queue classes and personal term).
pub type EngineTuning = ChainTuning<QueueClasses, PersonalTerm>;

/// `ChainResult` (SmartChain.kt): a built queue plus the candidate pool it was drawn from.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ChainResult {
    /// `rows`: snapshot rows to play, in order.
    pub rows: Vec<usize>,
    /// `pool`: the rows considered, in first-seen retrieval order across any refills.
    pub pool: Vec<usize>,
    /// `walk`: where the walk stands at the end (continuation mode only).
    pub walk: Option<ChainWalk>,
    /// `personalChanged`: rows whose pick the personal term changed, in the iteration order of the
    /// Kotlin `HashSet<Int>` that collected them.
    pub personal_changed: Vec<usize>,
}

/// `PickTrace.CANDIDATE_WIDTH`: values per traced candidate (row, score, correction, features).
pub const CANDIDATE_WIDTH: usize = 3 + rerank::FEATURES;

/// `PickTrace` (SmartChain.kt): why one track was picked, for offline diagnosis; never used to decide.
#[derive(Debug, Clone, PartialEq)]
pub struct PickTrace {
    /// `position`: the pick's index in the chain (before journey ordering).
    pub position: usize,
    /// `row`.
    pub row: usize,
    /// `channel`: the pool channel that brought the track in this hop.
    pub channel: &'static str,
    /// `intentRow`.
    pub intent_row: usize,
    /// `intentMoved`.
    pub intent_moved: bool,
    /// `ring`.
    pub ring: f32,
    /// `inNeighbourhood`.
    pub in_neighbourhood: bool,
    /// `neighbourhoodSize`.
    pub neighbourhood_size: usize,
    /// `poolSize`.
    pub pool_size: usize,
    /// `logit`.
    pub logit: f32,
    /// `terms`: the score's parts (empty when the quota or the personal stage chose another row).
    pub terms: Vec<f32>,
    /// `candidates`: [`CANDIDATE_WIDTH`] values per scored candidate.
    pub candidates: Vec<f32>,
}

/// `ChainWalk.WINDOW`: the longest queue the app plans in one chain.
pub const WALK_WINDOW: usize = 40;

/// `ChainWalk` (SmartChain.kt): where a continuation-mode walk stands when a plan ends.
#[derive(Debug, Clone, PartialEq)]
pub struct ChainWalk {
    /// `intent`: the track whose neighbourhood the walk is spending.
    pub intent: String,
    /// `picks`: the latest picks, at most [`WALK_WINDOW`].
    pub picks: Vec<String>,
    /// `picksUnderIntent`.
    pub picks_under_intent: usize,
    /// `ring`: the closeness threshold the walk had widened to around `intent`.
    pub ring: f32,
    /// `intentPicks`: the picks chosen with `intent` as the reference (a set; order never read).
    pub intent_picks: HashSet<String>,
}

impl ChainWalk {
    /// The constructor with its defaults: `ring` [`reanchor::NICHE_COS`] and `intentPicks` the last
    /// `picksUnderIntent` picks.
    pub fn new(intent: String, picks: Vec<String>, picks_under_intent: usize) -> ChainWalk {
        let take = picks_under_intent.min(picks.len());
        let intent_picks = picks[picks.len() - take..].iter().cloned().collect();
        ChainWalk {
            intent,
            picks,
            picks_under_intent,
            ring: reanchor::NICHE_COS,
            intent_picks,
        }
    }

    /// `followingOrder(orderedPicks)`: the walk with the order handed to playback.
    pub fn following_order(&self, ordered_picks: &[String]) -> ChainWalk {
        if ordered_picks.is_empty() {
            return self.clone();
        }
        let current_plan: HashSet<&String> = ordered_picks.iter().collect();
        let mut all: Vec<String> = self
            .picks
            .iter()
            .filter(|p| !current_plan.contains(p))
            .cloned()
            .collect();
        all.extend(ordered_picks.iter().cloned());
        let retained: Vec<String> = all[all.len().saturating_sub(WALK_WINDOW)..].to_vec();
        let retained_set: HashSet<&String> = retained.iter().collect();
        let retained_intent: HashSet<String> = self
            .intent_picks
            .iter()
            .filter(|p| retained_set.contains(p))
            .cloned()
            .collect();
        ChainWalk {
            intent: self.intent.clone(),
            picks_under_intent: retained_intent.len(),
            picks: retained,
            ring: self.ring,
            intent_picks: retained_intent,
        }
    }

    /// `resumedAt(seed, queuedBefore, offered)`: the walk as it stood when `seed` played.
    pub fn resumed_at(
        &self,
        seed: &str,
        queued_before: &[String],
        offered: &dyn Fn(&str) -> bool,
    ) -> ChainWalk {
        let Some(at) = self.picks.iter().rposition(|p| p == seed) else {
            return self.clone();
        };
        if at == self.picks.len() - 1 {
            return self.clone();
        }
        let mut queue_position: HashMap<&str, i32> = HashMap::new();
        for (position, id) in queued_before.iter().enumerate() {
            queue_position.insert(id.as_str(), position as i32);
        }
        let dropped = &self.picks[at + 1..];
        let released: HashSet<&String> = dropped.iter().filter(|id| offered(id)).collect();
        let (shown, unseen): (Vec<&String>, Vec<&String>) = dropped
            .iter()
            .filter(|id| !released.contains(id))
            .partition(|id| queue_position.contains_key(id.as_str()));
        let mut ordered: Vec<&String> = self.picks[..at].iter().chain(shown).collect();
        // `sortedBy { queuePosition[it] ?: -1 }`: stable.
        ordered.sort_by_key(|id| queue_position.get(id.as_str()).copied().unwrap_or(-1));
        let mut played: Vec<String> = unseen.into_iter().cloned().collect();
        played.extend(ordered.into_iter().cloned());
        played.push(seed.to_string());
        if released.contains(&self.intent) {
            let mut walk = self.clone();
            walk.picks = played;
            return walk.reanchored_at(seed);
        }
        let played_set: HashSet<&String> = played.iter().collect();
        let kept_intent: HashSet<String> = self
            .intent_picks
            .iter()
            .filter(|p| played_set.contains(p))
            .cloned()
            .collect();
        ChainWalk {
            intent: self.intent.clone(),
            picks: played,
            picks_under_intent: kept_intent.len(),
            ring: reanchor::NICHE_COS,
            intent_picks: kept_intent,
        }
    }

    /// `reanchoredAt(seed)`: the walk with `seed`, its last pick, as its reference.
    pub fn reanchored_at(&self, seed: &str) -> ChainWalk {
        ChainWalk {
            intent: seed.to_string(),
            picks: self.picks.clone(),
            picks_under_intent: 0,
            ring: reanchor::NICHE_COS,
            intent_picks: HashSet::new(),
        }
    }
}

/// The iteration order of a `java.util.HashSet<Integer>` filled with `inserted` (distinct, in
/// insertion order): buckets ascending by `hash & (capacity - 1)`, insertion order within a bucket,
/// the table doubling from 16 past a 0.75 load or when a bucket would hold nine entries below 64
/// buckets (`treeifyBin`). A tree bin at 64 buckets or more (over 48 entries in one set) is kept as
/// a list here.
pub fn jvm_int_hash_set_order(inserted: &[usize]) -> Vec<usize> {
    fn bucket(value: usize, capacity: usize) -> usize {
        let h = value as i32;
        let spread = h ^ ((h as u32) >> 16) as i32;
        (spread as u32 as usize) & (capacity - 1)
    }
    fn rehash(bins: &[Vec<usize>], capacity: usize) -> Vec<Vec<usize>> {
        let mut out = vec![Vec::new(); capacity];
        for bin in bins {
            for &v in bin {
                out[bucket(v, capacity)].push(v);
            }
        }
        out
    }
    let mut capacity = 16usize;
    let mut bins: Vec<Vec<usize>> = vec![Vec::new(); capacity];
    let mut size = 0usize;
    for &v in inserted {
        let b = bucket(v, capacity);
        if bins[b].contains(&v) {
            continue;
        }
        let existing = bins[b].len();
        bins[b].push(v);
        if existing >= 8 && capacity < 64 {
            capacity *= 2;
            bins = rehash(&bins, capacity);
        }
        size += 1;
        if size > capacity * 3 / 4 {
            capacity *= 2;
            bins = rehash(&bins, capacity);
        }
    }
    bins.into_iter().flatten().collect()
}

/// `topRows(scores, rows, count, keep)`: the first `keep` of `rows[..count]` sorted by descending
/// score (`Float.compareTo`, equal scores in row order), for `rows` ascending.
pub fn top_rows(scores: &[f32], rows: &[usize], count: usize, keep: usize) -> Vec<usize> {
    let count = count.min(rows.len());
    let mut taken: Vec<usize> = rows[..count].to_vec();
    sort_by_descending_f32(&mut taken, |&r| scores.get(r).copied().unwrap_or(f32::NAN));
    taken.truncate(keep);
    taken
}

/// `soundBackedZ(z, audioCosine)`: a positive semantic z keeps only the share its audio cosine
/// earns between the sound gate's bounds; a negative z stays whole.
pub fn sound_backed_z(z: f32, audio_cosine: f32) -> f32 {
    if z <= 0.0 {
        return z;
    }
    let support = (audio_cosine - cfg::SEM_SOUND_GATE_LOW)
        / (cfg::SEM_SOUND_GATE_HIGH - cfg::SEM_SOUND_GATE_LOW);
    z * coerce_in_f32(support, 0.0, 1.0)
}

/// `SessionPlay`: a track's most recent play within the current session.
#[derive(Debug, Clone, Copy)]
struct SessionPlay {
    skipped: bool,
    timestamp: i64,
}

/// A set of snapshot rows as one flag per row: the chain's `HashSet<Int>`s of rows, which it only
/// asks for membership and size (and the subset pool sorts before reading), without hashing.
#[derive(Debug, Clone, Default)]
struct RowSet {
    has: Vec<bool>,
    len: usize,
}

impl RowSet {
    fn new(rows: usize) -> RowSet {
        RowSet {
            has: vec![false; rows],
            len: 0,
        }
    }

    fn contains(&self, row: &usize) -> bool {
        self.has.get(*row).copied().unwrap_or(false)
    }

    /// `add`: true when the row was not in the set.
    fn insert(&mut self, row: usize) -> bool {
        if row >= self.has.len() {
            self.has.resize(row + 1, false);
        }
        if self.has[row] {
            return false;
        }
        self.has[row] = true;
        self.len += 1;
        true
    }

    fn remove(&mut self, row: &usize) -> bool {
        match self.has.get_mut(*row) {
            Some(h) if *h => {
                *h = false;
                self.len -= 1;
                true
            }
            _ => false,
        }
    }

    fn len(&self) -> usize {
        self.len
    }

    fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The rows in ascending order.
    fn rows(&self) -> impl Iterator<Item = usize> + '_ {
        self.has
            .iter()
            .enumerate()
            .filter(|(_, h)| **h)
            .map(|(r, _)| r)
    }
}

/// `ReferenceCosines`: the reference's cosines to every row.
struct ReferenceCosines {
    reference: usize,
    audio: Vec<f32>,
    descriptor: Option<Vec<f32>>,
}

impl ReferenceCosines {
    fn descriptor(&self, row: usize, has: Option<&[bool]>) -> Option<f32> {
        match (&self.descriptor, has) {
            (Some(d), Some(h)) if h.get(row).copied().unwrap_or(false) => d.get(row).copied(),
            _ => None,
        }
    }
}

/// `ReferenceRanking`: the reference-only rankings, sorted once per reference.
struct ReferenceRanking {
    reference: usize,
    anchor_scores: Vec<f32>,
    anchor: Vec<usize>,
    text: Vec<usize>,
    descriptor: Vec<usize>,
}

/// `PoolChannels`: a pool's rankings and the anchor scores of its companion tail.
struct PoolChannels {
    anchor_scores: Vec<f32>,
    anchor: Vec<usize>,
    state: Vec<usize>,
    text: Vec<usize>,
    descriptor: Vec<usize>,
}

/// The theme ranking kept per reference (`themeReference`, `themeOrder`, `themeZ`).
#[derive(Default)]
struct ThemeCache {
    reference: Option<usize>,
    order: Vec<usize>,
    z: Option<Vec<f32>>,
}

/// The cluster guard's theme z-scores kept per anchor (`guardAnchor`, `guardZ`).
#[derive(Default)]
struct GuardCache {
    anchor: Option<usize>,
    z: Option<Vec<f32>>,
}

/// `SmartChain` (SmartChain.kt): builds a SMART queue over one snapshot.
pub struct SmartChain<'s> {
    snapshot: &'s ChainSnapshot,
    eligible_rows: Vec<bool>,
    typicality_weight: f32,
    companions: CompanionMembership,
    tuning: EngineTuning,
    row_ids: &'s [TrackId],
    theme: RefCell<ThemeCache>,
    guard: RefCell<GuardCache>,
}

impl<'s> SmartChain<'s> {
    /// `SmartChain(snapshot, runtime = null, eligibleRows, typicalityWeight, companionGroups,
    /// tuning)`. `eligible_rows` defaults to every row; a mask of the wrong size (a Kotlin
    /// `require` failure) is read as every row.
    pub fn new(
        snapshot: &'s ChainSnapshot,
        eligible_rows: Option<Vec<bool>>,
        typicality_weight: f32,
        companion_groups: &[Vec<String>],
        tuning: EngineTuning,
    ) -> SmartChain<'s> {
        let n = snapshot.size();
        let eligible_rows = eligible_rows
            .filter(|m| m.len() == n)
            .unwrap_or_else(|| vec![true; n]);
        let ids: Vec<&str> = snapshot
            .snapshot()
            .tracks()
            .iter()
            .map(|t| t.id.as_str())
            .collect();
        let companions = CompanionMembership::build(&ids, companion_groups);
        SmartChain {
            snapshot,
            eligible_rows,
            typicality_weight,
            companions,
            row_ids: snapshot.row_ids(),
            tuning,
            theme: RefCell::new(ThemeCache::default()),
            guard: RefCell::new(GuardCache::default()),
        }
    }

    /// The tuning this chain plans with.
    pub fn tuning(&self) -> &EngineTuning {
        &self.tuning
    }

    fn meta(&self, row: usize) -> &TrackMeta {
        &self.snapshot.metas()[row]
    }

    fn id(&self, row: usize) -> &str {
        &self.snapshot.snapshot().tracks()[row].id
    }

    /// `isCapped`: one of the row's artists has had its share of the queue (`artist_plays` by
    /// [`ChainKeys`] artist number).
    fn is_capped(&self, keys: &ChainKeys, row: usize, artist_plays: &[i32]) -> bool {
        self.tuning.artist_queue_cap
            && keys
                .artists(row)
                .iter()
                .any(|&a| artist_plays[a as usize] >= cfg::CHAIN_ARTIST_QUEUE_CAP)
    }

    /// `titleArtistKey in seenTitles`, by [`ChainKeys`] title number.
    fn title_seen(keys: &ChainKeys, row: usize, seen_titles: &[bool]) -> bool {
        let t = keys.title(row);
        t != ChainKeys::NONE && seen_titles[t as usize]
    }

    /// `seenTitles += titleArtistKey`.
    fn see_title(keys: &ChainKeys, row: usize, seen_titles: &mut [bool]) {
        let t = keys.title(row);
        if t != ChainKeys::NONE {
            seen_titles[t as usize] = true;
        }
    }

    /// `build(seedId, length, timeFeatures, sessionFeatures, historyEvents, resume, trace)`.
    pub fn build(
        &self,
        seed_id: &str,
        length: i32,
        history_events: &[SmartHistoryEvent],
        resume: Option<&ChainWalk>,
        mut trace: Option<&mut dyn FnMut(PickTrace)>,
    ) -> ChainResult {
        let snap = self.snapshot.snapshot();
        let n = snap.size();
        let Some(seed_row) = self.snapshot.row_of(seed_id) else {
            return ChainResult::default();
        };
        if length <= 0 {
            return ChainResult::default();
        }
        let length = length as usize;
        let tracing = trace.is_some();
        let keys = self.snapshot.keys();

        let session_rows = self.session_rows(seed_row, history_events);
        let excluded_rows = self.session_exclusions(seed_row, &session_rows, length);
        let class_rows: Option<Vec<bool>> = self
            .tuning
            .queue_classes
            .as_ref()
            .map(|q| q.penalised_by_masks(self.snapshot.kind_masks(), seed_row));
        let seed_length_ordinary = match self.meta(seed_row).fields().duration_ms {
            None => true,
            Some(d) => d <= 0 || (cfg::HYGIENE_SHORT_MS..=cfg::HYGIENE_LONG_MS).contains(&d),
        };
        let mut provenance: Option<HashMap<usize, &'static str>> =
            if tracing { Some(HashMap::new()) } else { None };
        let mut cosines: Option<ReferenceCosines> = None;
        let mut ranking: Option<ReferenceRanking> = None;
        self.ranking_for(seed_row, &mut cosines, &mut ranking);
        let initial_pool = self.build_pool(
            seed_row,
            &excluded_rows,
            None,
            provenance.as_mut(),
            ranking.as_ref(),
        );
        let seed_title = self.meta(seed_row).title_artist_key().cloned();
        let mut pool = match &seed_title {
            Some(title)
                if !initial_pool.is_empty()
                    && initial_pool
                        .iter()
                        .all(|&r| self.meta(r).title_artist_key() == Some(title)) =>
            {
                let mut excluded = excluded_rows.clone();
                for r in (0..n).filter(|&r| self.meta(r).title_artist_key() == Some(title)) {
                    excluded.insert(r);
                }
                self.ranking_for(seed_row, &mut cosines, &mut ranking);
                self.build_pool(
                    seed_row,
                    &excluded,
                    None,
                    provenance.as_mut(),
                    ranking.as_ref(),
                )
            }
            _ => initial_pool,
        };
        if pool.is_empty() {
            return ChainResult::default();
        }
        let mut pool_rows: Vec<usize> = pool.clone();

        let mut chain: Vec<usize> = Vec::with_capacity(length);
        let mut used = RowSet::new(n);
        let mut anchor_row = seed_row;
        let points: Option<CompanionPoints> = self
            .tuning
            .companion_points
            .filter(|_| self.companions.group_count() > 0);
        let continue_after_exhaustion = self.tuning.continue_after_exhaustion
            && (self.companions.group_count() == 0 || points.is_some());
        let soft_neighbourhood =
            continue_after_exhaustion && self.tuning.neighbourhood_bonus.is_finite();
        let mut hop_nearby = RowSet::default();
        let mut close_to: Option<usize> = None;
        let mut close_to_ring = f32::NAN;
        let mut close_to_rows: Vec<usize> = Vec::new();
        let mut ring = reanchor::NICHE_COS;
        let mut intent_row = seed_row;
        let mut considered: Vec<usize> = Vec::new();
        let mut considered_seen = RowSet::new(n);
        if !continue_after_exhaustion {
            for &r in &pool {
                if considered_seen.insert(r) {
                    considered.push(r);
                }
            }
        }
        let mut seed_genres: Vec<String> = self.meta(seed_row).genre_families().to_vec();
        let mut seed_genre_support_now =
            seed_genre_support(&seed_genres, pool.iter().map(|&r| self.meta(r)));
        let recency = RecencyRerank::new(history_events);
        let personal: Option<&PersonalTerm> = self.tuning.personal.as_ref().filter(|p| p.active);
        let affinity = self
            .tuning
            .personal_affinity
            .clone()
            .filter(|_| self.tuning.personal_weight != 0.0);
        let mut personal_changed: Vec<usize> = Vec::new();
        let mut readmitted = RowSet::default();
        if personal.is_some() {
            for r in session_rows
                .iter()
                .map(|(r, _)| *r)
                .filter(|r| *r != seed_row && !excluded_rows.contains(r))
            {
                readmitted.insert(r);
            }
        }
        let mut seed_family_picks: i32 = 0;
        let seed_companion_groups = self.companions.quota_groups_of(seed_row);
        let mut quota_position_by_group: Vec<i32> = vec![-1; self.companions.group_count()];
        for (position, &group) in seed_companion_groups.iter().enumerate() {
            quota_position_by_group[group] = position as i32;
        }
        let mut next_quota_group_position: usize = 0;
        let mut comeback_groups: Vec<usize> = Vec::new();
        let mut comeback_misses: Vec<i32> = Vec::new();
        // Artists and title identities by their [`ChainKeys`] numbers.
        let mut recent_artists: VecDeque<&[u32]> = VecDeque::new();
        let mut seen_titles: Vec<bool> = vec![false; keys.title_count()];
        Self::see_title(keys, seed_row, &mut seen_titles);
        let mut artist_plays: Vec<i32> = vec![0; keys.artist_count()];
        let mut run_artist: String = self.meta(seed_row).artist_key().to_string();
        let mut run_length: i32 = if run_artist.is_empty() { 0 } else { 1 };
        let resumed: Option<ChainWalk> = if continue_after_exhaustion {
            resume.map(|walk| {
                walk.resumed_at(seed_id, &[], &|id: &str| {
                    self.snapshot
                        .row_of(id)
                        .is_some_and(|row| self.eligible_rows[row])
                })
            })
        } else {
            None
        };
        let mut intent_picks: HashSet<String> = HashSet::new();
        let played: Vec<usize> = resumed
            .as_ref()
            .map(|w| {
                w.picks
                    .iter()
                    .filter_map(|id| self.snapshot.row_of(id))
                    .collect()
            })
            .unwrap_or_default();
        if let Some(resumed) = &resumed {
            if let Some(resumed_intent) = self.snapshot.row_of(&resumed.intent) {
                intent_row = resumed_intent;
                ring = resumed.ring;
                Self::see_title(keys, intent_row, &mut seen_titles);
                seed_genres = self.meta(intent_row).genre_families().to_vec();
                let under_intent: Vec<usize> = played
                    .iter()
                    .copied()
                    .filter(|&r| resumed.intent_picks.contains(self.id(r)))
                    .collect();
                for &r in &under_intent {
                    intent_picks.insert(self.id(r).to_string());
                }
                seed_family_picks = under_intent
                    .iter()
                    .filter(|&&r| {
                        self.meta(r)
                            .genre_families()
                            .iter()
                            .any(|g| seed_genres.contains(g))
                    })
                    .count() as i32;
            }
            for &row in &played {
                used.insert(row);
            }
            for &row in &played {
                Self::see_title(keys, row, &mut seen_titles);
                for &a in keys.artists(row) {
                    artist_plays[a as usize] += 1;
                }
                recent_artists.push_back(keys.artists(row));
                while recent_artists.len() > cfg::CHAIN_ARTIST_SPACING as usize {
                    recent_artists.pop_front();
                }
            }
            if let Some(&last) = played.last() {
                run_artist = self.meta(last).artist_key().to_string();
                run_length = if run_artist.is_empty() {
                    0
                } else {
                    played
                        .iter()
                        .rev()
                        .take_while(|&&r| self.meta(r).has_artist(&run_artist))
                        .count() as i32
                };
            }
        }

        if points.is_some() {
            let walked: Vec<usize> = played
                .iter()
                .copied()
                .filter(|&r| intent_picks.contains(self.id(r)))
                .collect();
            self.comeback_from(
                intent_row,
                &walked,
                &mut comeback_groups,
                &mut comeback_misses,
            );
        }

        let mut z_seed = self.chain_semantic_z(seed_row, &pool_rows);

        let has_descriptor = snap.has_descriptor();
        while chain.len() < length {
            let mut intent_moved_this_hop = false;
            if continue_after_exhaustion {
                let mut unavailable = excluded_rows.clone();
                unavailable.insert(seed_row);
                for row in 0..n {
                    if !self.eligible_rows[row]
                        || used.contains(&row)
                        || Self::title_seen(keys, row, &seen_titles)
                        || self.is_capped(keys, row, &artist_plays)
                    {
                        unavailable.insert(row);
                    }
                }
                let mut close_rows = |reference: usize,
                                      ring: f32,
                                      cosines: &mut Option<ReferenceCosines>|
                 -> RowSet {
                    if Some(reference) != close_to || ring != close_to_ring {
                        close_to = Some(reference);
                        close_to_ring = ring;
                        let c = self.cosines_for(reference, cosines);
                        close_to_rows = (0..n)
                            .filter(|&row| {
                                reanchor::is_close_continuation(
                                    c.audio[row],
                                    c.descriptor(row, has_descriptor),
                                    self.tuning.neighbourhood_descriptor_weight,
                                    ring,
                                )
                            })
                            .collect();
                    }
                    let mut nearby = RowSet::new(n);
                    for &r in close_to_rows.iter().filter(|r| !unavailable.contains(r)) {
                        nearby.insert(r);
                    }
                    nearby
                };
                let mut nearby = close_rows(intent_row, ring, &mut cosines);
                while nearby.is_empty()
                    && self.tuning.ring_step > 0.0
                    && ring - self.tuning.ring_step >= self.tuning.ring_floor - 1e-6
                {
                    ring -= self.tuning.ring_step;
                    nearby = close_rows(intent_row, ring, &mut cosines);
                }
                if nearby.is_empty() && intent_row != anchor_row {
                    intent_moved_this_hop = true;
                    intent_row = anchor_row;
                    ring = reanchor::NICHE_COS;
                    seed_genres = self.meta(intent_row).genre_families().to_vec();
                    seed_family_picks = 0;
                    intent_picks.clear();
                    if points.is_some() {
                        self.comeback_from(
                            intent_row,
                            &[],
                            &mut comeback_groups,
                            &mut comeback_misses,
                        );
                    }
                    nearby = close_rows(intent_row, ring, &mut cosines);
                }
                hop_nearby = nearby;
                if tracing {
                    provenance = Some(HashMap::new());
                }
                pool = if hop_nearby.is_empty() || soft_neighbourhood {
                    self.ranking_for(intent_row, &mut cosines, &mut ranking);
                    self.build_pool(
                        intent_row,
                        &unavailable,
                        None,
                        provenance.as_mut(),
                        ranking.as_ref(),
                    )
                } else {
                    self.build_pool(
                        intent_row,
                        &unavailable,
                        Some(&hop_nearby),
                        provenance.as_mut(),
                        None,
                    )
                };
                if pool.is_empty() {
                    break;
                }
                for &r in &pool {
                    if considered_seen.insert(r) {
                        considered.push(r);
                    }
                }
                pool_rows = pool.clone();
                seed_genre_support_now =
                    seed_genre_support(&seed_genres, pool.iter().map(|&r| self.meta(r)));
                z_seed = self.chain_semantic_z(intent_row, &pool_rows);
            }
            let z_prev = self.chain_semantic_z(anchor_row, &pool_rows);
            let seed_pull = if continue_after_exhaustion && ring < reanchor::NICHE_COS {
                self.tuning.ring_seed_pull
            } else {
                1.0
            };

            let is_eligible = |i: usize| -> bool {
                let row = pool[i];
                if used.contains(&row) {
                    return false;
                }
                if Self::title_seen(keys, row, &seen_titles) {
                    return false;
                }
                !self.is_capped(keys, row, &artist_plays)
            };

            let mut eff_seed: Option<Vec<f32>> = if continue_after_exhaustion {
                Some(snap.centered_audio().row(intent_row))
            } else {
                None
            };
            let mut z_seed_active: Option<Vec<f32>> = None;
            if !continue_after_exhaustion && reanchor::ENABLED && chain.len() >= reanchor::MIN_IDX {
                let mut on_niche = 0usize;
                for i in 0..pool.len() {
                    if !is_eligible(i) {
                        continue;
                    }
                    let row = pool[i];
                    let fused = reanchor::fused_cos(
                        snap.centered_cosine(Some(seed_row), Some(row)),
                        snap.descriptor_cosine(Some(seed_row), Some(row)),
                    );
                    if fused >= reanchor::NICHE_COS {
                        on_niche += 1;
                    }
                }
                if reanchor::reanchor_exhausted(on_niche) {
                    let centred = snap.centered_audio();
                    let mut centroid = vec![0f32; AUDIO_DIM];
                    let mut picked = vec![0f32; AUDIO_DIM];
                    for &picked_row in &chain {
                        centred.copy_row(picked_row, &mut picked, 0);
                        for d in 0..AUDIO_DIM {
                            centroid[d] += picked[d];
                        }
                    }
                    let mut sum_sq = 0.0f64;
                    for &x in &centroid {
                        sum_sq += f64::from(x) * f64::from(x);
                    }
                    let cnorm = sum_sq.sqrt() as f32;
                    if cnorm > 1e-9 {
                        let inv = 1.0 / cnorm;
                        for d in 0..AUDIO_DIM {
                            centroid[d] *= inv;
                        }
                        let seed_vec = centred.row(seed_row);
                        eff_seed = Some(reanchor::reanchor_blend(
                            &seed_vec,
                            &centroid,
                            reanchor::SEED_KEEP,
                        ));
                        let mut medoid_row: Option<usize> = None;
                        let mut best_dot = f32::NEG_INFINITY;
                        for &picked_row in &chain {
                            let dot = centred.dot_with(&centroid, picked_row);
                            if dot > best_dot {
                                best_dot = dot;
                                medoid_row = Some(picked_row);
                            }
                        }
                        if let Some(m) = medoid_row {
                            z_seed_active = Some(self.chain_semantic_z(m, &pool_rows));
                        }
                    }
                }
            }
            let z_seed_active: &[f32] = z_seed_active.as_deref().unwrap_or(&z_seed);
            let anchor_meta = self.meta(anchor_row);

            let in_style = |i: usize| -> bool {
                match snap.descriptor_cosine(Some(anchor_row), Some(pool[i])) {
                    None => true,
                    Some(style) => style >= self.tuning.style_gate,
                }
            };
            let style_gated = self.tuning.style_gate.is_finite()
                && (0..pool.len()).any(|i| is_eligible(i) && in_style(i));
            // `anchorCosine`: one dot product per pool position, kept for the gate and the score.
            let anchor_cosines: Vec<f32> = pool
                .iter()
                .map(|&row| snap.centered_cosine(Some(anchor_row), Some(row)))
                .collect();
            let in_sound = |i: usize| anchor_cosines[i] >= self.tuning.sound_floor;
            let sound_gated = self.tuning.sound_floor.is_finite()
                && (0..pool.len()).any(|i| is_eligible(i) && in_sound(i));

            let mut best_index: Option<usize> = None;
            let mut best_score = f32::NEG_INFINITY;
            let mut best_terms: Option<Vec<f32>> = None;
            let rerank_weights = self.tuning.rerank_weights.as_deref();
            let mut features: Option<Vec<f32>> = if rerank_weights.is_some() || tracing {
                Some(vec![0f32; rerank::FEATURES])
            } else {
                None
            };
            let reference_row = if continue_after_exhaustion {
                intent_row
            } else {
                seed_row
            };
            let mut scored: Option<Vec<f32>> = if tracing {
                Some(Vec::with_capacity(pool.len() * CANDIDATE_WIDTH))
            } else {
                None
            };
            let mut best_companion_indexes: Vec<Option<usize>> =
                vec![None; seed_companion_groups.len()];
            let mut best_companion_scores: Vec<f32> =
                vec![f32::NEG_INFINITY; seed_companion_groups.len()];
            let mut hop_scores: Vec<f32> = vec![0f32; pool.len()];
            let mut hop_scored: Vec<bool> = vec![false; pool.len()];
            let mut hop_terms: Option<Vec<Option<Vec<f32>>>> = if tracing {
                Some(vec![None; pool.len()])
            } else {
                None
            };
            let staged = personal.is_some() || affinity.is_some();
            let mut keep: Option<Vec<f32>> = if staged {
                Some(vec![0f32; pool.len()])
            } else {
                None
            };
            let mut recency_loss: Option<Vec<f32>> = if personal.is_some() {
                Some(vec![0f32; pool.len()])
            } else {
                None
            };
            for i in 0..pool.len() {
                if !is_eligible(i) {
                    continue;
                }
                if style_gated && !in_style(i) {
                    continue;
                }
                if sound_gated && !in_sound(i) {
                    continue;
                }
                let row = pool[i];
                let meta = self.meta(row);

                // `SCORER_SQUASH * tanh(logits[i] / SCORER_TEMP)` with no runtime: every logit is 0.
                let logit = 0f32;
                let scorer_term = cfg::SCORER_SQUASH
                    * crate::kt::fdlibm::tanh(f64::from(logit / cfg::SCORER_TEMP)) as f32;
                let mut score = scorer_term;
                let anchor_cos = anchor_cosines[i];
                score += cfg::COSINE_BLEND_WEIGHT * anchor_cos;
                let seed_cos = match &eff_seed {
                    None => snap.centered_cosine(Some(seed_row), Some(row)),
                    Some(e) => snap.centered_audio().dot_with(e, row),
                };
                score += seed_pull * cfg::CHAIN_SEED_GRAVITY * seed_cos;
                let semantic = seed_pull
                    * cfg::SEM_CHAIN_SEED_GRAVITY
                    * sound_backed_z(z_seed_active[i], seed_cos)
                    + cfg::SEM_CHAIN_PREV_BLEND * sound_backed_z(z_prev[i], anchor_cos);
                score += if self.tuning.semantic_weight == 1.0 {
                    semantic
                } else {
                    self.tuning.semantic_weight * semantic
                };
                if self.typicality_weight != 0.0 {
                    score += self.typicality_weight * snap.typicality()[row];
                }
                if points.is_none() && self.companions.shares_group(anchor_row, row) {
                    let bonus =
                        self.tuning.companion_bonus * self.companions.weight(anchor_row, row);
                    score += bonus;
                    if let Some(k) = keep.as_mut() {
                        k[i] += bonus;
                    }
                }
                if soft_neighbourhood && hop_nearby.contains(&row) {
                    score += self.tuning.neighbourhood_bonus;
                }
                if let Some(core) = &self.tuning.core_bonus {
                    score += core(row);
                }
                let mut multiplier = coerce_in_f32(
                    adjust_multiplier(anchor_meta, meta),
                    cfg::MULTIPLIER_MIN,
                    cfg::MULTIPLIER_MAX,
                );
                if self.tuning.duration_sanity {
                    multiplier *= duration_sanity_multiplier(meta.fields().duration_ms);
                }
                multiplier *= seed_intent_multiplier(
                    &seed_genres,
                    seed_genre_support_now,
                    seed_family_picks,
                    meta,
                );
                let mut without_recency = multiplier;
                multiplier *= recency.multiplier(&self.row_ids[row]);
                if meta.is_hub() && !anchor_meta.is_hub() {
                    multiplier =
                        coerce_at_least_f32(multiplier * cfg::HUB_CHAIN_DAMP, cfg::MULTIPLIER_MIN);
                    without_recency = coerce_at_least_f32(
                        without_recency * cfg::HUB_CHAIN_DAMP,
                        cfg::MULTIPLIER_MIN,
                    );
                }
                multiplier = coerce_at_least_f32(
                    multiplier * self.energy_smoothness(anchor_row, row),
                    cfg::MULTIPLIER_MIN,
                );
                if let Some(loss) = recency_loss.as_mut() {
                    without_recency = coerce_at_least_f32(
                        without_recency * self.energy_smoothness(anchor_row, row),
                        cfg::MULTIPLIER_MIN,
                    );
                    loss[i] = ln_f32(without_recency) - ln_f32(multiplier);
                }
                let before_multiplier = score;
                score += ln_f32(multiplier);
                let before_penalty = score;
                if !meta.artists().is_empty() {
                    let artists = keys.artists(row);
                    let count = recent_artists
                        .iter()
                        .filter(|recent| recent.iter().any(|a| artists.contains(a)))
                        .count();
                    score -= cfg::CHAIN_ARTIST_REPEAT_PENALTY * count as i32 as f32;
                }
                let artist_penalty = score - before_penalty;
                let mut correction = 0f32;
                if let Some(f) = features.as_mut() {
                    rerank::features(
                        self.snapshot,
                        f,
                        row,
                        anchor_row,
                        reference_row,
                        seed_row,
                        anchor_cos,
                        seed_cos,
                        scorer_term,
                        meta.shares_artist_with(anchor_meta),
                        hop_nearby.contains(&row),
                    );
                    if let Some(w) = rerank_weights {
                        correction = rerank::term(w, f);
                    }
                    if let Some(s) = scored.as_mut() {
                        s.push(row as f32);
                        s.push(score);
                        s.push(correction);
                        s.extend_from_slice(f);
                    }
                    score += correction;
                }
                hop_scores[i] = score;
                hop_scored[i] = true;
                if let Some(terms) = hop_terms.as_mut() {
                    let previous_term = cfg::COSINE_BLEND_WEIGHT * anchor_cos;
                    let seed_term = seed_pull * cfg::CHAIN_SEED_GRAVITY * seed_cos;
                    let semantic_term = if self.tuning.semantic_weight == 1.0 {
                        semantic
                    } else {
                        self.tuning.semantic_weight * semantic
                    };
                    terms[i] = Some(vec![
                        scorer_term,
                        previous_term,
                        seed_term,
                        semantic_term,
                        ln_f32(multiplier),
                        artist_penalty,
                        before_multiplier - scorer_term - previous_term - seed_term - semantic_term,
                        correction,
                    ]);
                }
            }
            let run_penalised = self.tuning.artist_run_penalty > 0.0 && run_length > 0;
            let theme_bonus: Option<Vec<f32>> = match &self.tuning.theme {
                Some(theme) if theme.bonus > 0.0 => {
                    self.theme_ranking(intent_row);
                    self.theme.borrow().z.clone()
                }
                _ => None,
            };
            let hygiene = self.tuning.hygiene;
            let spread = if run_penalised
                || points.is_some()
                || class_rows.is_some()
                || (theme_bonus.is_some() && !self.tuning.engine_b)
                || hygiene > 0.0
            {
                score_spread(&hop_scores, &hop_scored)
            } else {
                0.0
            };
            let theme_unit = if self.tuning.engine_b {
                cfg::ENGINE_B_THEME_UNIT
            } else {
                spread
            };
            if let (Some(theme_z), Some(theme)) = (&theme_bonus, &self.tuning.theme) {
                if theme_unit > 0.0 {
                    let bonus = theme.bonus * theme_unit;
                    for i in 0..pool.len() {
                        if !hop_scored[i] {
                            continue;
                        }
                        let paid = bonus * theme_z[pool[i]];
                        hop_scores[i] += paid;
                        if let Some(Some(t)) = hop_terms.as_mut().map(|v| &mut v[i]) {
                            t[6] += paid;
                        }
                    }
                }
            }
            if hygiene > 0.0 && spread > 0.0 {
                let unit = hygiene * spread;
                for i in 0..pool.len() {
                    if !hop_scored[i] {
                        continue;
                    }
                    let mut paid = if class_rows.as_ref().is_some_and(|c| c[pool[i]]) {
                        unit
                    } else {
                        0.0
                    };
                    if let Some(ms) = self.meta(pool[i]).fields().duration_ms {
                        if seed_length_ordinary
                            && ms > 0
                            && !(cfg::HYGIENE_SHORT_MS..=cfg::HYGIENE_LONG_MS).contains(&ms)
                        {
                            paid += unit;
                        }
                    }
                    if paid > 0.0 {
                        hop_scores[i] -= paid;
                        if let Some(Some(t)) = hop_terms.as_mut().map(|v| &mut v[i]) {
                            t[6] -= paid;
                        }
                    }
                }
            }
            if let (Some(classes), Some(q)) = (&class_rows, &self.tuning.queue_classes) {
                if spread > 0.0 {
                    let paid = q.lambda * spread;
                    for i in 0..pool.len() {
                        if hop_scored[i] && classes[pool[i]] {
                            hop_scores[i] -= paid;
                            if let Some(Some(t)) = hop_terms.as_mut().map(|v| &mut v[i]) {
                                t[6] -= paid;
                            }
                        }
                    }
                }
            }
            if run_penalised {
                let penalty = self.tuning.artist_run_penalty * run_length as f32 * spread;
                if penalty > 0.0 {
                    for i in 0..pool.len() {
                        if hop_scored[i] && self.meta(pool[i]).has_artist(&run_artist) {
                            let paid = if points.is_some()
                                && self.companions.shares_group(anchor_row, pool[i])
                            {
                                penalty * (1.0 - self.companions.weight(anchor_row, pool[i]))
                            } else {
                                penalty
                            };
                            if let Some(k) = keep.as_mut() {
                                k[i] += penalty - paid;
                            }
                            hop_scores[i] -= paid;
                            if let Some(Some(t)) = hop_terms.as_mut().map(|v| &mut v[i]) {
                                t[5] -= paid;
                            }
                        }
                    }
                }
            }
            if let Some(points) = points {
                if spread > 0.0 {
                    for i in 0..pool.len() {
                        if !hop_scored[i] {
                            continue;
                        }
                        let row = pool[i];
                        let mut comeback = 0f32;
                        for g in 0..comeback_groups.len() {
                            if comeback_misses[g] > 0
                                && self.companions.contains(comeback_groups[g], row)
                            {
                                comeback = max_f32(
                                    comeback,
                                    comeback_misses[g] as f32
                                        * self.companions.specificity(comeback_groups[g]),
                                );
                            }
                        }
                        let together = if self.companions.shares_group(anchor_row, row) {
                            self.companions.weight(anchor_row, row)
                        } else {
                            0.0
                        };
                        let bonus = (points.together * together
                            + min_f32(points.comeback * comeback, CompanionPoints::COMEBACK_CAP))
                            * spread;
                        if bonus != 0.0 {
                            if let Some(k) = keep.as_mut() {
                                k[i] += bonus;
                            }
                            hop_scores[i] += bonus;
                            if let Some(Some(t)) = hop_terms.as_mut().map(|v| &mut v[i]) {
                                t[6] += bonus;
                            }
                        }
                    }
                }
            }
            for i in 0..pool.len() {
                if !hop_scored[i] {
                    continue;
                }
                let score = hop_scores[i];
                if score > best_score {
                    best_score = score;
                    best_index = Some(i);
                    if let Some(terms) = &hop_terms {
                        best_terms = terms[i].clone();
                    }
                }
                for &group in self.companions.groups_of(pool[i]) {
                    let position = quota_position_by_group[group];
                    if position >= 0 && score > best_companion_scores[position as usize] {
                        best_companion_scores[position as usize] = score;
                        best_companion_indexes[position as usize] = Some(i);
                    }
                }
            }
            let Some(best_index) = best_index else {
                break;
            };

            let quota_hop = points.is_none()
                && !seed_companion_groups.is_empty()
                && (chain.len() as i32 + 1) % cfg::COMPANION_QUOTA_STRIDE == 0;
            let mut chosen_index = best_index;
            if quota_hop {
                for offset in 0..seed_companion_groups.len() {
                    let position =
                        (next_quota_group_position + offset) % seed_companion_groups.len();
                    if let Some(companion_index) = best_companion_indexes[position] {
                        if best_companion_scores[position] >= best_score - self.tuning.quota_margin
                        {
                            chosen_index = companion_index;
                            next_quota_group_position =
                                (position + 1) % seed_companion_groups.len();
                            break;
                        }
                    }
                }
            }

            if staged && chosen_index == best_index {
                let keep_v = keep.as_ref().map_or(&[][..], |k| &k[..]);
                let kept = keep_v.get(best_index).copied().unwrap_or(0.0) > 0.0;
                let novelty = personal.is_none_or(|p| p.recency_mode() != RecencyMode::Credit);
                let mask: Vec<f32> = (0..pool.len())
                    .map(|i| {
                        if !hop_scored[i] {
                            0.0
                        } else {
                            let loss = match (&recency_loss, novelty) {
                                (Some(l), true) => l[i],
                                _ => 0.0,
                            };
                            hop_scores[i] - keep_v[i] + loss
                        }
                    })
                    .collect();
                let delta = PersonalTerm::delta(&mask, &hop_scored);
                if delta > 0.0 {
                    let mut best_mask = f32::NEG_INFINITY;
                    for i in 0..pool.len() {
                        if hop_scored[i] && mask[i] > best_mask {
                            best_mask = mask[i];
                        }
                    }
                    let mut additions = vec![0f32; pool.len()];
                    let reach = HABIT * delta;
                    for i in 0..pool.len() {
                        if !hop_scored[i] {
                            continue;
                        }
                        let in_mask = mask[i] >= best_mask - delta;
                        if !in_mask && (personal.is_none() || mask[i] < best_mask - reach) {
                            continue;
                        }
                        let row = pool[i];
                        let mut t = match personal {
                            Some(p) => p.addition(
                                anchor_row,
                                row,
                                delta,
                                recency_loss.as_ref().map_or(0.0, |l| l[i]),
                                readmitted.contains(&row),
                                in_mask,
                                &mut || self.cluster_guard(anchor_row, row),
                            ),
                            None => 0.0,
                        };
                        if in_mask {
                            if let Some(a) = &affinity {
                                t += coerce_in_f32(
                                    self.tuning.personal_weight * a(row),
                                    -delta,
                                    delta,
                                );
                            }
                        }
                        additions[i] = t;
                    }
                    let mut pick = best_index;
                    let mut pick_score = hop_scores[best_index] + additions[best_index];
                    for i in 0..pool.len() {
                        if kept {
                            break;
                        }
                        if !hop_scored[i] || i == best_index {
                            continue;
                        }
                        let value = hop_scores[i] + additions[i];
                        if value > pick_score {
                            pick = i;
                            pick_score = value;
                        }
                    }
                    chosen_index = pick;
                    if pick != best_index && !personal_changed.contains(&pool[pick]) {
                        personal_changed.push(pool[pick]);
                    }
                }
            }

            let picked_row = pool[chosen_index];
            if let Some(sink) = trace.as_mut() {
                sink(PickTrace {
                    position: chain.len(),
                    row: picked_row,
                    channel: provenance
                        .as_ref()
                        .and_then(|p| p.get(&picked_row).copied())
                        .unwrap_or("unknown"),
                    intent_row,
                    intent_moved: intent_moved_this_hop,
                    ring,
                    in_neighbourhood: hop_nearby.contains(&picked_row),
                    neighbourhood_size: hop_nearby.len(),
                    pool_size: pool.len(),
                    logit: 0.0,
                    terms: if chosen_index == best_index {
                        best_terms.clone().unwrap_or_default()
                    } else {
                        Vec::new()
                    },
                    candidates: scored.clone().unwrap_or_default(),
                });
            }
            chain.push(picked_row);
            used.insert(picked_row);
            let picked_meta = self.meta(picked_row);
            if picked_meta
                .genre_families()
                .iter()
                .any(|g| seed_genres.contains(g))
            {
                seed_family_picks += 1;
            }
            Self::see_title(keys, picked_row, &mut seen_titles);
            for &a in keys.artists(picked_row) {
                artist_plays[a as usize] += 1;
            }
            recent_artists.push_back(keys.artists(picked_row));
            while recent_artists.len() > cfg::CHAIN_ARTIST_SPACING as usize {
                recent_artists.pop_front();
            }
            if picked_meta.has_artist(&run_artist) {
                run_length += 1;
            } else {
                run_artist = picked_meta.artist_key().to_string();
                run_length = if run_artist.is_empty() { 0 } else { 1 };
            }
            anchor_row = picked_row;
            intent_picks.insert(self.id(picked_row).to_string());
            for g in 0..comeback_groups.len() {
                comeback_misses[g] = if self.companions.contains(comeback_groups[g], picked_row) {
                    0
                } else {
                    comeback_misses[g] + 1
                };
            }
            // With no runtime there is no encoder state to advance.
        }
        let walk = if continue_after_exhaustion {
            let all: Vec<usize> = played.iter().chain(chain.iter()).copied().collect();
            let picks: Vec<String> = all[all.len().saturating_sub(WALK_WINDOW)..]
                .iter()
                .map(|&r| self.id(r).to_string())
                .collect();
            let picks_under_intent = picks.iter().filter(|p| intent_picks.contains(*p)).count();
            Some(ChainWalk {
                intent: self.id(intent_row).to_string(),
                picks,
                picks_under_intent,
                ring,
                intent_picks,
            })
        } else {
            None
        };
        let personal_changed = jvm_int_hash_set_order(&personal_changed);
        if let Some(p) = personal {
            p.changed(&personal_changed);
        }
        ChainResult {
            rows: chain,
            pool: considered,
            walk,
            personal_changed,
        }
    }

    /// `prepareContext(...).sessionRows`: the rows played this sitting with their latest play, in
    /// session play order. (The rest of the context feeds only the scorer.)
    fn session_rows(
        &self,
        seed_row: usize,
        events: &[SmartHistoryEvent],
    ) -> Vec<(usize, SessionPlay)> {
        struct ContextEvent {
            row: usize,
            timestamp: i64,
            skipped: bool,
        }
        let mut known: Vec<ContextEvent> = events
            .iter()
            .filter_map(|e| {
                self.snapshot
                    .row_of(e.track_id.0.as_ref())
                    .map(|row| ContextEvent {
                        row,
                        timestamp: e.started_at_ms,
                        skipped: e.skipped,
                    })
            })
            .collect();
        known.sort_by_key(|e| e.timestamp);
        let Some(last) = known.last() else {
            return Vec::new();
        };
        if last.row != seed_row {
            let timestamp = last.timestamp.wrapping_add(1);
            known.push(ContextEvent {
                row: seed_row,
                timestamp,
                skipped: false,
            });
        }
        let aligned = known;
        let mut session_start = aligned.len() - 1;
        while session_start > 0 {
            let gap = aligned[session_start]
                .timestamp
                .wrapping_sub(aligned[session_start - 1].timestamp);
            if !(0..=SESSION_GAP_MS).contains(&gap) {
                break;
            }
            session_start -= 1;
        }
        let mut rows: Vec<(usize, SessionPlay)> = Vec::new();
        let mut at: HashMap<usize, usize> = HashMap::new();
        for event in &aligned[session_start..] {
            match at.get(&event.row) {
                None => {
                    at.insert(event.row, rows.len());
                    rows.push((
                        event.row,
                        SessionPlay {
                            skipped: event.skipped,
                            timestamp: event.timestamp,
                        },
                    ));
                }
                Some(&index) => {
                    if event.timestamp > rows[index].1.timestamp {
                        rows[index].1 = SessionPlay {
                            skipped: event.skipped,
                            timestamp: event.timestamp,
                        };
                    }
                }
            }
        }
        rows
    }

    /// `sessionExclusions(seedRow, sessionRows, length)`.
    fn session_exclusions(
        &self,
        seed_row: usize,
        session_rows: &[(usize, SessionPlay)],
        length: usize,
    ) -> RowSet {
        if session_rows.is_empty() {
            return RowSet::new(self.snapshot.size());
        }
        let mut excluded = RowSet::new(self.snapshot.size());
        for (r, _) in session_rows {
            excluded.insert(*r);
        }
        excluded.remove(&seed_row);
        if excluded.is_empty() {
            return excluded;
        }
        let mut available = 0usize;
        for row in 0..self.snapshot.size() {
            if row == seed_row || !self.eligible_rows[row] || excluded.contains(&row) {
                continue;
            }
            available += 1;
        }
        if available >= length {
            return excluded;
        }
        let mut needed = length - available;
        let mut entries: Vec<&(usize, SessionPlay)> = session_rows.iter().collect();
        entries.sort_by_key(|(_, play)| (play.skipped, play.timestamp));
        for (row, _) in entries {
            if needed == 0 {
                break;
            }
            if *row == seed_row || !self.eligible_rows[*row] {
                continue;
            }
            if excluded.remove(row) {
                needed -= 1;
            }
        }
        excluded
    }

    /// `comebackFrom(reference, walked)`.
    fn comeback_from(
        &self,
        reference: usize,
        walked: &[usize],
        groups: &mut Vec<usize>,
        misses: &mut Vec<i32>,
    ) {
        *groups = self.companions.quota_groups_of(reference);
        *misses = groups
            .iter()
            .map(|&g| {
                walked
                    .iter()
                    .rev()
                    .take_while(|&&r| !self.companions.contains(g, r))
                    .count() as i32
            })
            .collect();
    }

    /// `cosinesFor(reference)`: the kept cosines when they are for `reference`.
    fn cosines_for<'c>(
        &self,
        reference: usize,
        cosines: &'c mut Option<ReferenceCosines>,
    ) -> &'c ReferenceCosines {
        if cosines.as_ref().is_none_or(|c| c.reference != reference) {
            let snap = self.snapshot.snapshot();
            *cosines = Some(ReferenceCosines {
                reference,
                audio: snap.centered_cosines(Some(reference)),
                descriptor: snap.descriptor_cosines(Some(reference)),
            });
        }
        cosines.as_ref().expect("set above")
    }

    /// `rankingFor(reference)`: makes `ranking` the reference's rankings.
    fn ranking_for(
        &self,
        reference: usize,
        cosines: &mut Option<ReferenceCosines>,
        ranking: &mut Option<ReferenceRanking>,
    ) {
        if ranking.as_ref().is_some_and(|r| r.reference == reference) {
            return;
        }
        let c = self.cosines_for(reference, cosines);
        *ranking = Some(self.reference_ranking(c));
    }

    /// `referenceRanking(cosines)`.
    fn reference_ranking(&self, cosines: &ReferenceCosines) -> ReferenceRanking {
        let snap = self.snapshot.snapshot();
        let reference = cosines.reference;
        let n = snap.size();
        let hub = snap.hub_penalty();
        let mut anchor_scores = vec![0f32; n];
        for row in 0..n {
            anchor_scores[row] = cosines.audio[row] - cfg::HUB_PENALTY_BETA * hub[row];
        }
        let mut text_scores = vec![f32::NEG_INFINITY; n];
        if let (Some(raw), Some(has)) = (snap.raw_text(), snap.has_text()) {
            if has.get(reference).copied().unwrap_or(false) {
                let with_text: Vec<usize> = (0..n).filter(|&r| has[r]).collect();
                let query = raw.row(reference);
                raw.dots(&query, 0, &with_text, with_text.len(), &mut text_scores);
            }
        }
        let has_descriptor = snap.has_descriptor();
        let descriptor_scores: Vec<f32> = (0..n)
            .map(|r| {
                cosines
                    .descriptor(r, has_descriptor)
                    .unwrap_or(f32::NEG_INFINITY)
            })
            .collect();
        let all: Vec<usize> = (0..n).collect();
        let mut text: Vec<usize> = (0..n)
            .filter(|&r| r != reference && self.eligible_rows[r] && text_scores[r].is_finite())
            .collect();
        sort_by_descending_f32(&mut text, |&r| text_scores[r]);
        let mut descriptor: Vec<usize> = (0..n)
            .filter(|&r| {
                r != reference && self.eligible_rows[r] && descriptor_scores[r].is_finite()
            })
            .collect();
        sort_by_descending_f32(&mut descriptor, |&r| descriptor_scores[r]);
        let anchor = self.order(&anchor_scores, reference, &RowSet::default(), &all);
        ReferenceRanking {
            reference,
            anchor_scores,
            anchor,
            text,
            descriptor,
        }
    }

    /// `libraryChannels(ranking, state, excluded)` with no encoder state: the state ranking is
    /// the anchor one, and the text channel takes its turn only without a descriptor ranking.
    fn library_channels(&self, ranking: &ReferenceRanking, excluded: &RowSet) -> PoolChannels {
        let anchor = first_available(&ranking.anchor, POOL_SIZE, excluded);
        let descriptor = first_available(&ranking.descriptor, POOL_SIZE, excluded);
        let text = if descriptor.is_empty() {
            first_available(&ranking.text, POOL_SIZE, excluded)
        } else {
            Vec::new()
        };
        PoolChannels {
            anchor_scores: ranking.anchor_scores.clone(),
            state: anchor.clone(),
            anchor,
            text,
            descriptor,
        }
    }

    /// `subsetChannels(seedRow, state, excluded, among)` with no encoder state.
    fn subset_channels(&self, seed_row: usize, excluded: &RowSet, among: &RowSet) -> PoolChannels {
        let snap = self.snapshot.snapshot();
        let n = snap.size();
        let mut rows: Vec<usize> = among.rows().collect();
        rows.sort_unstable();
        let hub = snap.hub_penalty();
        let mut anchor_scores = vec![0f32; n];
        for &row in &rows {
            anchor_scores[row] =
                snap.centered_cosine(Some(seed_row), Some(row)) - cfg::HUB_PENALTY_BETA * hub[row];
        }
        let mut text_scores = vec![f32::NEG_INFINITY; n];
        let seed_has_descriptor = snap
            .has_descriptor()
            .and_then(|h| h.get(seed_row).copied())
            .unwrap_or(false);
        if !seed_has_descriptor {
            if let (Some(raw), Some(has)) = (snap.raw_text(), snap.has_text()) {
                if has.get(seed_row).copied().unwrap_or(false) {
                    let seed_text = raw.row(seed_row);
                    for &row in &rows {
                        if has[row] {
                            text_scores[row] = raw.dot(row, &seed_text, 0);
                        }
                    }
                }
            }
        }
        let state_scores = anchor_scores.clone();
        let mut text: Vec<usize> = rows
            .iter()
            .copied()
            .filter(|&r| {
                r != seed_row
                    && self.eligible_rows[r]
                    && !excluded.contains(&r)
                    && text_scores[r].is_finite()
            })
            .collect();
        sort_by_descending_f32(&mut text, |&r| text_scores[r]);
        PoolChannels {
            anchor: self.order(&anchor_scores, seed_row, excluded, &rows),
            state: self.order(&state_scores, seed_row, excluded, &rows),
            text,
            descriptor: self.descriptor_order(seed_row, excluded, &rows),
            anchor_scores,
        }
    }

    /// `buildPool(seedRow, state, excluded, among, provenance, ranking)` with no encoder state.
    fn build_pool(
        &self,
        seed_row: usize,
        excluded: &RowSet,
        among: Option<&RowSet>,
        mut provenance: Option<&mut HashMap<usize, &'static str>>,
        ranking: Option<&ReferenceRanking>,
    ) -> Vec<usize> {
        let channels = match among {
            None => {
                let kept = ranking.filter(|r| r.reference == seed_row);
                match kept {
                    Some(r) => self.library_channels(r, excluded),
                    None => {
                        let mut cosines = None;
                        let c = self.cosines_for(seed_row, &mut cosines);
                        let r = self.reference_ranking(c);
                        self.library_channels(&r, excluded)
                    }
                }
            }
            Some(among) => self.subset_channels(seed_row, excluded, among),
        };
        let mut note = |row: usize, channel: &'static str| {
            if let Some(p) = provenance.as_mut() {
                p.insert(row, channel);
            }
        };
        let anchor_order = &channels.anchor;
        let state_order = &channels.state;
        let descriptor_order = &channels.descriptor;
        let empty: Vec<usize> = Vec::new();
        let text_turn = if descriptor_order.is_empty() {
            &channels.text
        } else {
            &empty
        };
        let mut pool: Vec<usize> = Vec::with_capacity(POOL_SIZE);
        let mut seen = RowSet::new(self.snapshot.size());
        self.theme_ranking(seed_row);
        let theme_cache = self.theme.borrow();
        let theme_rows: &[usize] =
            if self.tuning.theme.is_some() || self.tuning.theme_dump.is_some() {
                &theme_cache.order
            } else {
                &[]
            };
        let theme_slots = self.tuning.theme.as_ref().map_or(0, |t| t.slots);
        let mut theme_at = 0usize;
        let mut theme_taken = 0i32;
        let mut i = 0usize;
        while pool.len() < POOL_SIZE
            && (i < anchor_order.len()
                || (theme_taken < theme_slots && theme_at < theme_rows.len()))
        {
            if i < anchor_order.len() && seen.insert(anchor_order[i]) {
                pool.push(anchor_order[i]);
                note(anchor_order[i], "audio");
            }
            if pool.len() < POOL_SIZE && i < state_order.len() && seen.insert(state_order[i]) {
                pool.push(state_order[i]);
                note(state_order[i], "state");
            }
            if pool.len() < POOL_SIZE && i < text_turn.len() && seen.insert(text_turn[i]) {
                pool.push(text_turn[i]);
                note(text_turn[i], "text");
            }
            if pool.len() < POOL_SIZE
                && i < descriptor_order.len()
                && seen.insert(descriptor_order[i])
            {
                pool.push(descriptor_order[i]);
                note(descriptor_order[i], "descriptor");
            }
            while pool.len() < POOL_SIZE && theme_taken < theme_slots && theme_at < theme_rows.len()
            {
                let row = theme_rows[theme_at];
                theme_at += 1;
                if excluded.contains(&row) || !seen.insert(row) {
                    continue;
                }
                pool.push(row);
                note(row, "theme");
                theme_taken += 1;
                break;
            }
            i += 1;
        }
        drop(theme_cache);

        let seed_groups = self.companions.quota_groups_of(seed_row);
        if !seed_groups.is_empty() {
            let anchor_scores = &channels.anchor_scores;
            let ranked_by_group: Vec<Vec<usize>> = seed_groups
                .iter()
                .map(|&group| {
                    let mut ranked: Vec<usize> = self
                        .companions
                        .rows_of(group)
                        .iter()
                        .copied()
                        .filter(|&row| {
                            row != seed_row
                                && self.eligible_rows[row]
                                && !excluded.contains(&row)
                                && !seen.contains(&row)
                                && among.is_none_or(|a| a.contains(&row))
                        })
                        .collect();
                    sort_by_descending_f32(&mut ranked, |&r| anchor_scores[r]);
                    ranked
                })
                .collect();
            let slots = cfg::COMPANION_POOL_SLOTS as usize;
            let mut cursors = vec![0usize; ranked_by_group.len()];
            let mut missing: Vec<usize> = Vec::with_capacity(slots);
            while missing.len() < slots {
                let mut added_this_round = false;
                for (group_position, ranked) in ranked_by_group.iter().enumerate() {
                    while cursors[group_position] < ranked.len()
                        && seen.contains(&ranked[cursors[group_position]])
                    {
                        cursors[group_position] += 1;
                    }
                    if cursors[group_position] < ranked.len() {
                        let row = ranked[cursors[group_position]];
                        cursors[group_position] += 1;
                        if seen.insert(row) {
                            missing.push(row);
                            added_this_round = true;
                            if missing.len() >= slots {
                                break;
                            }
                        }
                    }
                }
                if !added_this_round {
                    break;
                }
            }
            if !missing.is_empty() {
                let keep = pool.len().saturating_sub(missing.len());
                pool.truncate(keep);
                for &row in &missing {
                    note(row, "companion");
                }
                pool.extend(missing);
            }
        }
        pool
    }

    /// `themeRanking(reference)`: computes the theme's ranking (and z-scores when it has a bonus)
    /// for `reference` once.
    fn theme_ranking(&self, reference: usize) {
        let theme = self.tuning.theme.as_ref();
        if theme.is_none() && self.tuning.theme_dump.is_none() {
            return;
        }
        if self.theme.borrow().reference == Some(reference) {
            return;
        }
        let features = theme_pool::features(self.snapshot, reference);
        if let Some(dump) = &self.tuning.theme_dump {
            dump(reference, &features);
        }
        let order = theme
            .map(|t| {
                t.ranking(
                    self.snapshot,
                    reference,
                    &self.eligible_rows,
                    Some(&features),
                )
            })
            .unwrap_or_default();
        let z = theme
            .filter(|t| t.bonus > 0.0)
            .map(|t| t.z_scores_of(self.snapshot.size(), &features));
        let mut cache = self.theme.borrow_mut();
        cache.reference = Some(reference);
        cache.order = order;
        cache.z = z;
    }

    /// `clusterGuard(anchor, row)`: the personal cluster guard of `row` after `anchor`.
    fn cluster_guard(&self, anchor: usize, row: usize) -> bool {
        let z = match &self.tuning.theme {
            None => None,
            Some(theme) => {
                let mut cache = self.guard.borrow_mut();
                if cache.anchor != Some(anchor) {
                    let features = theme_pool::features(self.snapshot, anchor);
                    cache.z = Some(theme.z_scores_of(self.snapshot.size(), &features));
                    cache.anchor = Some(anchor);
                }
                cache.z.as_ref().and_then(|z| z.get(row).copied())
            }
        };
        PersonalTerm::cluster_guard(
            self.meta(anchor).guard_families(),
            self.meta(row).guard_families(),
            z,
        )
    }

    /// `clusterGuardPasses(anchor, rows)`: the share of `rows` that pass the cluster guard.
    pub fn cluster_guard_passes(&self, anchor: usize, rows: &[usize]) -> usize {
        rows.iter()
            .filter(|&&r| r != anchor && self.cluster_guard(anchor, r))
            .count()
    }

    /// `chainSemanticZ(refRow, poolRows)`.
    fn chain_semantic_z(&self, ref_row: usize, pool_rows: &[usize]) -> Vec<f32> {
        let snap = self.snapshot.snapshot();
        let z_desc = semantic_z::pool_z(snap.centered_descriptor(), ref_row, pool_rows);
        let text_rows = if self.tuning.engine_b && snap.semantic_text().is_some() {
            snap.semantic_text()
        } else {
            snap.centered_text()
        };
        let z_text = semantic_z::pool_z(text_rows, ref_row, pool_rows);
        semantic_z::combine(z_desc.as_deref(), z_text.as_deref(), pool_rows.len())
    }

    /// `energySmoothness(anchorRow, candidateRow)`.
    fn energy_smoothness(&self, anchor_row: usize, candidate_row: usize) -> f32 {
        let previous = self.snapshot.energy(anchor_row);
        let candidate = self.snapshot.energy(candidate_row);
        if previous.is_nan() || candidate.is_nan() {
            return 1.0;
        }
        let over = (previous - candidate).abs() - cfg::ENERGY_DEADBAND;
        if over <= 0.0 {
            1.0
        } else {
            coerce_at_least_f32(1.0 - over, cfg::ENERGY_FLOOR)
        }
    }

    /// `descriptorOrder(seedRow, excluded, rows)`.
    fn descriptor_order(&self, seed_row: usize, excluded: &RowSet, rows: &[usize]) -> Vec<usize> {
        let snap = self.snapshot.snapshot();
        let has = snap
            .has_descriptor()
            .and_then(|h| h.get(seed_row).copied())
            .unwrap_or(false);
        if !has {
            return Vec::new();
        }
        let mut scores = vec![f32::NEG_INFINITY; snap.size()];
        for &row in rows {
            scores[row] = snap
                .descriptor_cosine(Some(seed_row), Some(row))
                .unwrap_or(f32::NEG_INFINITY);
        }
        let mut out: Vec<usize> = rows
            .iter()
            .copied()
            .filter(|&r| {
                r != seed_row
                    && self.eligible_rows[r]
                    && !excluded.contains(&r)
                    && scores[r].is_finite()
            })
            .collect();
        sort_by_descending_f32(&mut out, |&r| scores[r]);
        out
    }

    /// `order(scores, exclude, excluded, rows)`: stable, equal scores in row order.
    fn order(
        &self,
        scores: &[f32],
        exclude: usize,
        excluded: &RowSet,
        rows: &[usize],
    ) -> Vec<usize> {
        let mut out: Vec<usize> = rows
            .iter()
            .copied()
            .filter(|&r| r != exclude && self.eligible_rows[r] && !excluded.contains(&r))
            .collect();
        sort_by_descending_f32(&mut out, |&r| scores[r]);
        out
    }
}

/// `IntArray.firstAvailable(count, excluded)`.
fn first_available(ranking: &[usize], count: usize, excluded: &RowSet) -> Vec<usize> {
    let cap = count.min(ranking.len());
    let mut out = Vec::with_capacity(cap);
    for &row in ranking {
        if out.len() == cap {
            break;
        }
        if !excluded.contains(&row) {
            out.push(row);
        }
    }
    out
}

/// `scoreSpread(scores, scored)`: the population standard deviation of the scored scores; 0 with
/// fewer than two.
fn score_spread(scores: &[f32], scored: &[bool]) -> f32 {
    let mut count = 0usize;
    let mut sum = 0.0f64;
    for i in 0..scores.len() {
        if scored[i] {
            count += 1;
            sum += f64::from(scores[i]);
        }
    }
    if count < 2 {
        return 0.0;
    }
    let mean = sum / count as f64;
    let mut squares = 0.0f64;
    for i in 0..scores.len() {
        if scored[i] {
            let d = f64::from(scores[i]) - mean;
            squares += d * d;
        }
    }
    (squares / count as f64).sqrt() as f32
}
