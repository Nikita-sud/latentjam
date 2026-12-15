// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! What one SMART plan personalises with, and the personal addition of one hop: ports of
//! `PersonalInputs` and `RecencyMode` (end of `smart/personal/PersonalModel.kt`) and of
//! `smart/chain/PersonalTerm.kt`.
//!
//! `PersonalDiagnostics` (research hooks the chain calls) is not ported: it carries no result.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::Arc;

use lj_history::kotlin::java_float_compare;
use lj_history::types::TrackId;

use super::model::{PersonalModel, JAR_MAX};
use crate::kt;

/// `RecencyMode`: how recency meets a strong habit (the owner's D1 seam). [Novelty](RecencyMode::Novelty),
/// shipped: a D1-strong habit relieves its recency penalty in proportion to its strength.
/// [Credit](RecencyMode::Credit): recency stays in the core and a D1-strong habit earns a
/// tie-break credit of at most δ.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum RecencyMode {
    /// `NOVELTY`: a strong habit relieves its recency penalty (shipped).
    #[default]
    Novelty,
    /// `CREDIT`: recency stays; a strong habit earns a bounded tie-break credit.
    Credit,
}

impl RecencyMode {
    /// The Kotlin enum name.
    pub fn name(self) -> &'static str {
        match self {
            RecencyMode::Novelty => "NOVELTY",
            RecencyMode::Credit => "CREDIT",
        }
    }
}

/// Where the rows a plan's personal term changed are reported (`PersonalInputs.onPersonalChanged`).
pub type PersonalChangedSink = Arc<dyn Fn(&[TrackId]) + Send + Sync>;

/// `PersonalInputs`: what one SMART plan personalises with ("Learn from my habits" on): the
/// [model], the listener's hearts and own (unmarked) playlists, how recency meets a strong habit,
/// and where to report picks the personal term changed.
#[derive(Clone)]
pub struct PersonalInputs {
    /// `model`: the listener's personal evidence.
    pub model: Arc<PersonalModel>,
    /// The hearts, in the favourites' order (a Kotlin `Set`, iterated in insertion order).
    pub hearts: Vec<TrackId>,
    /// The listener's own playlists, each a set of ids (duplicates within one are harmless).
    pub playlists: Vec<Vec<TrackId>>,
    /// `recency`: how recency meets a strong habit.
    pub recency: RecencyMode,
    /// `onPersonalChanged`; none is Kotlin's no-op default.
    pub on_personal_changed: Option<PersonalChangedSink>,
    /// Research: the artist-level term (A3) on or off; the app always leaves it on.
    pub artist_term: bool,
}

impl PersonalInputs {
    /// `PersonalInputs(model)` with the Kotlin defaults.
    pub fn new(model: Arc<PersonalModel>) -> Self {
        PersonalInputs {
            model,
            hearts: Vec::new(),
            playlists: Vec::new(),
            recency: RecencyMode::Novelty,
            on_personal_changed: None,
            artist_term: true,
        }
    }
}

impl fmt::Debug for PersonalInputs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PersonalInputs")
            .field("model", &self.model.sizes())
            .field("hearts", &self.hearts)
            .field("playlists", &self.playlists)
            .field("recency", &self.recency)
            .field("artist_term", &self.artist_term)
            .finish_non_exhaustive()
    }
}

/// `PersonalTerm.ARTIST`.
pub const ARTIST: f32 = 0.3;
/// `PersonalTerm.PLAYLIST`.
pub const PLAYLIST: f32 = 0.15;
/// `PersonalTerm.HEART`.
pub const HEART: f32 = 0.15;
/// `PersonalTerm.AFFINITY`.
pub const AFFINITY: f32 = 0.15;
/// `PersonalTerm.MARGIN_K`.
pub const MARGIN_K: f32 = 0.5;
/// `PersonalTerm.MARGIN_TOP`.
pub const MARGIN_TOP: usize = 50;
/// `PersonalTerm.HABIT`: δ_habit = HABIT × δ_weak = 1.5 IQR (PLAN_PERSONAL v6).
pub const HABIT: f32 = 3.0;
/// `PersonalTerm.GUARD_JACCARD`.
pub const GUARD_JACCARD: f32 = 0.5;
/// `PersonalTerm.GUARD_Z`.
pub const GUARD_Z: f32 = 0.0;
/// `PersonalTerm.GUARD_Z_NO_FAMILIES`.
pub const GUARD_Z_NO_FAMILIES: f32 = 1.0;

/// `PersonalTerm`: the personal addition of one hop for a candidate (PERSONALISATION_RULES
/// v5…v6, PLAN_PERSONAL v2 §4 and v6). Built over the snapshot's rows, given here as their ids in
/// row order (`snapshot.tracks.map { it.id }`).
pub struct PersonalTerm {
    inputs: PersonalInputs,
    ids: Vec<TrackId>,
    songs: Vec<i32>,
    artists: Vec<Vec<i32>>,
    hearted: Vec<bool>,
    playlists: Vec<Vec<i32>>,
    /// No history and no priors: no addition at all (C), so the chain stays the shipped one.
    pub active: bool,
}

impl PersonalTerm {
    /// `PersonalTerm(snapshot, inputs)` over the snapshot's row ids.
    pub fn new(row_ids: &[TrackId], inputs: PersonalInputs) -> Self {
        let model = Arc::clone(&inputs.model);
        let hearts: HashSet<&TrackId> = inputs.hearts.iter().collect();
        let mut of: HashMap<&TrackId, Vec<i32>> = HashMap::new();
        for (p, members) in inputs.playlists.iter().enumerate() {
            for id in members {
                of.entry(id).or_default().push(p as i32);
            }
        }
        let playlists = row_ids
            .iter()
            .map(|id| of.get(id).cloned().unwrap_or_default())
            .collect();
        let active = !model.is_empty || !inputs.hearts.is_empty() || !inputs.playlists.is_empty();
        PersonalTerm {
            songs: row_ids.iter().map(|id| model.song_of(id)).collect(),
            artists: row_ids.iter().map(|id| model.artists_of(id)).collect(),
            hearted: row_ids.iter().map(|id| hearts.contains(id)).collect(),
            playlists,
            ids: row_ids.to_vec(),
            inputs,
            active,
        }
    }

    /// `recencyMode`.
    pub fn recency_mode(&self) -> RecencyMode {
        self.inputs.recency
    }

    /// `addition`: the addition for [row] after [anchor] in a hop of [delta] (δ_weak): t plus, in
    /// [RecencyMode::Novelty], the relief s_own · R · ρ of a D1-strong habit. [in_mask] says
    /// whether the row is in M; outside it only a tier-2 habit that passes [guard] (asked only
    /// then) adds. [recency_loss] is R(B); [readmitted] marks a row the starvation guard let back
    /// in, which no habit relieves. A row outside the snapshot adds nothing.
    #[allow(clippy::too_many_arguments)]
    pub fn addition(
        &self,
        anchor: usize,
        row: usize,
        delta: f32,
        recency_loss: f32,
        readmitted: bool,
        in_mask: bool,
        guard: &mut dyn FnMut() -> bool,
    ) -> f32 {
        if delta <= 0.0 {
            return 0.0;
        }
        let (Some(&a), Some(&b)) = (self.songs.get(anchor), self.songs.get(row)) else {
            return 0.0;
        };
        let model = &self.inputs.model;
        let tier = model.tier(a, b);
        let jar = model.jar(a, b);
        let reach = tier == 2 && jar > 0.0 && guard();
        if !in_mask && !reach {
            return 0.0;
        }
        let s = model.strength(a, b);
        let rho = model.jar_weight(a, b);
        let strong = !readmitted && recency_loss > 0.0 && s > 0.0 && model.strong(a, b);
        // The recency brake is relieved by the listener's own evidence only.
        let relief = if strong && self.inputs.recency == RecencyMode::Novelty {
            model.own_strength(a, b) * recency_loss * rho
        } else {
            0.0
        };
        let cap = if reach { HABIT * delta } else { delta };
        let habit = if tier >= 1 && jar > 0.0 {
            cap * jar / JAR_MAX
        } else {
            0.0
        };
        if !in_mask {
            return habit + relief;
        }
        let mut positives = habit;
        if self.inputs.artist_term {
            positives +=
                ARTIST * delta * model.artist_strength(&self.artists[anchor], &self.artists[row]);
        }
        if self.share_playlist(anchor, row) {
            positives += PLAYLIST * delta;
        }
        if self.hearted[row] {
            positives += HEART * delta;
        }
        positives += AFFINITY * delta * model.affinity(b);
        if strong && self.inputs.recency == RecencyMode::Credit {
            positives += kt::min_f32(delta, s * recency_loss) * rho;
        }
        // A rejected pair's jar below zero is a δ_weak negative, whatever its tier.
        let negative = if jar < 0.0 {
            delta * jar / JAR_MAX
        } else {
            0.0
        };
        let t = kt::coerce_in_f32(
            kt::min_f32(cap, positives) + negative - delta * model.skip_penalty(b),
            -delta,
            cap,
        );
        t + relief
    }

    /// `reaches`: whether [row]'s habit after [anchor] could reach beyond M (tier 2 with a
    /// positive jar): the guard is asked only then.
    pub fn reaches(&self, anchor: usize, row: usize) -> bool {
        let (Some(&a), Some(&b)) = (self.songs.get(anchor), self.songs.get(row)) else {
            return false;
        };
        let model = &self.inputs.model;
        model.tier(a, b) == 2 && model.jar(a, b) > 0.0
    }

    /// `changed`: reports the rows whose pick the personal term changed (logged as
    /// personalChanged), in the order given, each once; returns the ids it reported.
    pub fn changed(&self, rows: &[usize]) -> Vec<TrackId> {
        let mut seen = HashSet::new();
        let ids: Vec<TrackId> = rows
            .iter()
            .filter_map(|&r| self.ids.get(r))
            .filter(|id| seen.insert(*id))
            .cloned()
            .collect();
        if !ids.is_empty() {
            if let Some(sink) = &self.inputs.on_personal_changed {
                sink(&ids);
            }
        }
        ids
    }

    fn share_playlist(&self, a: usize, b: usize) -> bool {
        let pa = &self.playlists[a];
        if pa.is_empty() {
            return false;
        }
        let pb = &self.playlists[b];
        pa.iter().any(|x| pb.contains(x))
    }

    /// `PersonalTerm.delta`: δ = [MARGIN_K] × the IQR of the best [MARGIN_TOP] scores (all of
    /// them when fewer); 0 when degenerate.
    pub fn delta(scores: &[f32], scored: &[bool]) -> f32 {
        let mut values: Vec<f32> = scores
            .iter()
            .zip(scored)
            .filter(|(_, &s)| s)
            .map(|(&v, _)| v)
            .collect();
        if values.len() < 2 {
            return 0.0;
        }
        // `sortDescending` (stable, Float.compareTo), then `take(MARGIN_TOP).sorted()`.
        values.sort_by(|x, y| java_float_compare(*y, *x));
        let mut top: Vec<f32> = values.into_iter().take(MARGIN_TOP).collect();
        top.sort_by(|x, y| java_float_compare(*x, *y));
        let iqr = quantile(&top, 0.75) - quantile(&top, 0.25);
        if iqr > 0.0 {
            MARGIN_K * iqr
        } else {
            0.0
        }
    }

    /// `PersonalTerm.clusterGuard`: (A's primary family is one of B's, or the family Jaccard is ≥
    /// [GUARD_JACCARD]) and B's theme z ≥ [GUARD_Z]; with no families on either side, theme z ≥
    /// [GUARD_Z_NO_FAMILIES]. Families are ordered sets: the first is the primary.
    pub fn cluster_guard(
        anchor_families: &[String],
        row_families: &[String],
        theme_z: Option<f32>,
    ) -> bool {
        if anchor_families.is_empty() || row_families.is_empty() {
            return theme_z.is_some_and(|z| z >= GUARD_Z_NO_FAMILIES);
        }
        let shared = anchor_families
            .iter()
            .filter(|f| row_families.contains(f))
            .count();
        let jaccard =
            shared as f32 / (anchor_families.len() + row_families.len() - shared) as i32 as f32;
        let families = row_families.contains(&anchor_families[0]) || jaccard >= GUARD_JACCARD;
        families && theme_z.is_none_or(|z| z >= GUARD_Z)
    }
}

/// Linear-interpolation quantile of an ascending list.
fn quantile(sorted: &[f32], q: f32) -> f32 {
    let position = q * (sorted.len() - 1) as f32;
    let low = position as i32 as usize;
    let high = (low + 1).min(sorted.len() - 1);
    sorted[low] + (sorted[high] - sorted[low]) * (position - low as f32)
}
