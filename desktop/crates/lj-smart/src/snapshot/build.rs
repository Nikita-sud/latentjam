// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `SmartSnapshot` (SmartSnapshot.kt:14-579): the library prepared for chain building — centred
//! spaces, the hub penalty, typicality and availability masks — computed once per press.

#![allow(clippy::needless_range_loop)]

use std::collections::HashMap;
use std::hash::Hash;
use std::sync::Arc;

use super::centred::CentredRows;
use super::hub::{compute_hub_penalty, HUB_ANCHOR_SAMPLE};
use super::kernel::{batch_dots, BatchDotProducts, Portable};
use super::rows::ScaledRows;
use crate::kt::{coerce_at_least_f32 as coerce_at_least, norm};

/// `SmartSnapshot.AUDIO_DIM`.
pub const AUDIO_DIM: usize = 960;
/// `SmartSnapshot.TEXT_DIM`.
pub const TEXT_DIM: usize = 384;
/// `SmartSnapshot.DESCRIPTOR_DIM`: descriptor width when no track carries one.
pub const DESCRIPTOR_DIM: usize = 768;
/// `SmartSnapshot.DEGENERATE_NORM_EPS`: audio rows shorter than this are dropped.
pub const DEGENERATE_NORM_EPS: f32 = 1e-3;

/// Whether `SmartSnapshot.build` keeps a row with this audio vector: 960 wide and a norm of at
/// least [`DEGENERATE_NORM_EPS`] (`usable` in `SmartSnapshot.build`).
pub fn usable_audio(audio: &[f32]) -> bool {
    audio.len() == AUDIO_DIM && norm(audio) >= DEGENERATE_NORM_EPS
}

/// `SmartTrack` (SmartSnapshot.kt:18): one track's inputs. Only the audio row is required. The
/// Kotlin's `meta` (`TrackMeta`) is not carried: the snapshot's rows are in input order, so a caller
/// pairs its metadata by row.
#[derive(Debug, Clone, Copy)]
pub struct SmartTrack<'a> {
    /// `id`.
    pub id: &'a str,
    /// `audioRow`: the stored audio vector, as the index reads it back.
    pub audio: &'a [f32],
    /// `textRow`: the trusted-text vector.
    pub text: Option<&'a [f32]>,
    /// `descriptor`: the artist descriptor (read through [`BuildOptions::descriptor_of`] when given).
    pub descriptor: Option<&'a [f32]>,
    /// `energy`: NaN when unknown.
    pub energy: f32,
    /// `semTextRow`: Engine B's artist-free text vector.
    pub sem_text: Option<&'a [f32]>,
}

impl<'a> SmartTrack<'a> {
    /// A track with only its audio row (energy unknown).
    pub fn new(id: &'a str, audio: &'a [f32]) -> SmartTrack<'a> {
        SmartTrack {
            id,
            audio,
            text: None,
            descriptor: None,
            energy: f32::NAN,
            sem_text: None,
        }
    }
}

/// `SnapshotTrack` (SmartSnapshot.kt:62): a snapshot row without its vectors (and without `meta`).
#[derive(Debug, Clone, PartialEq)]
pub struct SnapshotTrack {
    /// `id`.
    pub id: String,
    /// `energy`: NaN when unknown.
    pub energy: f32,
}

/// `descriptorKeyOf`: a row's descriptor key (`None`: always read its descriptor).
pub type DescriptorKeyOf<'f, K> = &'f dyn Fn(&SmartTrack<'_>) -> Option<K>;
/// `descriptorOf`: a row's descriptor.
pub type DescriptorOf<'f> = &'f dyn Fn(&SmartTrack<'_>) -> Option<Vec<f32>>;
/// `hubPenaltyOf`: the hub penalty for the usable rows' ids.
pub type HubPenaltyOf<'f> = &'f mut dyn FnMut(&[String]) -> Option<Vec<f32>>;

/// The optional hooks of `SmartSnapshot.build`.
pub struct BuildOptions<'f, K = ()> {
    /// `batchDotProducts`: the kernel the snapshot's scans and the hub pass use.
    pub kernel: Arc<dyn BatchDotProducts>,
    /// `descriptorKeyOf`: equal keys must give equal descriptors; a row whose key was seen takes that
    /// row's result without reading its descriptor. `None` keys are always read.
    pub descriptor_key_of: Option<DescriptorKeyOf<'f, K>>,
    /// `descriptorOf`: a row's descriptor (default: [`SmartTrack::descriptor`]). Called at most twice
    /// per row; it must give the same values each time.
    pub descriptor_of: Option<DescriptorOf<'f>>,
    /// `hubPenaltyOf`: the hub penalty for the usable rows' ids (row order) instead of computing it;
    /// `None` or a wrongly sized answer is computed as usual.
    pub hub_penalty_of: Option<HubPenaltyOf<'f>>,
}

impl<K> Default for BuildOptions<'_, K> {
    fn default() -> Self {
        BuildOptions {
            kernel: Arc::new(Portable),
            descriptor_key_of: None,
            descriptor_of: None,
            hub_penalty_of: None,
        }
    }
}

/// The parts of a snapshot [`SmartSnapshot::with_hub_penalty`] shares.
struct Shared {
    tracks: Vec<SnapshotTrack>,
    raw_audio: Arc<ScaledRows>,
    centered_audio: Arc<CentredRows>,
    typicality: Vec<f32>,
    centered_text: Option<Arc<CentredRows>>,
    has_text: Option<Vec<bool>>,
    centered_descriptor: Option<Arc<CentredRows>>,
    descriptor_dim: usize,
    raw_text: Option<Arc<ScaledRows>>,
    kernel: Arc<dyn BatchDotProducts>,
    semantic_text: Option<Arc<CentredRows>>,
    row_by_id: HashMap<String, usize>,
}

/// `SmartSnapshot`: the library prepared for chain building. Rows are the usable input tracks in
/// input order. Row numbers out of range read as absent (the Kotlin's `-1`).
#[derive(Clone)]
pub struct SmartSnapshot {
    shared: Arc<Shared>,
    hub_penalty: Arc<Vec<f32>>,
}

impl std::fmt::Debug for SmartSnapshot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SmartSnapshot")
            .field("size", &self.size())
            .field("descriptor_dim", &self.shared.descriptor_dim)
            .finish_non_exhaustive()
    }
}

impl SmartSnapshot {
    /// `size`: rows.
    pub fn size(&self) -> usize {
        self.shared.tracks.len()
    }

    /// `tracks`: the rows.
    pub fn tracks(&self) -> &[SnapshotTrack] {
        &self.shared.tracks
    }

    /// `rawAudio`: unit audio rows, as the scorer consumes them.
    pub fn raw_audio(&self) -> &ScaledRows {
        &self.shared.raw_audio
    }

    /// `centeredAudio`: centred, renormalised audio rows, the space every chain cosine is measured in.
    pub fn centered_audio(&self) -> &Arc<CentredRows> {
        &self.shared.centered_audio
    }

    /// `hubPenalty`: per-row CSLS hub penalty, zero-meaned.
    pub fn hub_penalty(&self) -> &[f32] {
        &self.hub_penalty
    }

    /// `typicality`: per-row projection onto the library's mean direction, z-scored.
    pub fn typicality(&self) -> &[f32] {
        &self.shared.typicality
    }

    /// `centeredText`.
    pub fn centered_text(&self) -> Option<&CentredRows> {
        self.shared.centered_text.as_deref()
    }

    /// `hasText`.
    pub fn has_text(&self) -> Option<&[bool]> {
        self.shared.has_text.as_deref()
    }

    /// `centeredDescriptor`.
    pub fn centered_descriptor(&self) -> Option<&CentredRows> {
        self.shared.centered_descriptor.as_deref()
    }

    /// `hasDescriptor`.
    pub fn has_descriptor(&self) -> Option<&[bool]> {
        self.shared
            .centered_descriptor
            .as_ref()
            .and_then(|d| d.has())
    }

    /// `descriptorDim`: the descriptor width, taken from the data.
    pub fn descriptor_dim(&self) -> usize {
        self.shared.descriptor_dim
    }

    /// `rawText`: unit, uncentred text rows (zeros without text).
    pub fn raw_text(&self) -> Option<&ScaledRows> {
        self.shared.raw_text.as_deref()
    }

    /// `semanticText`: Engine B's centred artist-free text rows; `None` when no row carries one.
    pub fn semantic_text(&self) -> Option<&CentredRows> {
        self.shared.semantic_text.as_deref()
    }

    /// The kernel the snapshot was built with.
    pub fn kernel(&self) -> &dyn BatchDotProducts {
        &*self.shared.kernel
    }

    /// `withHubPenalty(penalty)`: this snapshot with another hub penalty, everything else shared.
    /// `None` when `penalty` is not one per row (the Kotlin `require`).
    pub fn with_hub_penalty(&self, penalty: Vec<f32>) -> Option<SmartSnapshot> {
        (penalty.len() == self.size()).then(|| SmartSnapshot {
            shared: Arc::clone(&self.shared),
            hub_penalty: Arc::new(penalty),
        })
    }

    /// `batchDots(matrix, dim, query, offset, rows, count, out)`: the kernel from 2,048 rows and 16
    /// wide, else (or when it declines) [`batch_dots`].
    #[allow(clippy::too_many_arguments)]
    pub fn batch_dots(
        &self,
        matrix: &[f32],
        dim: usize,
        query: &[f32],
        offset: usize,
        rows: &[usize],
        count: usize,
        out: &mut [f32],
    ) {
        if count >= 2_048
            && dim >= 16
            && self
                .shared
                .kernel
                .compute(matrix, dim, query, offset, rows, count, out)
        {
            return;
        }
        batch_dots(matrix, dim, query, offset, rows, count, out);
    }

    /// `rowOf(id)`: the row of `id` (the last row with that id), `None` when absent.
    pub fn row_of(&self, id: &str) -> Option<usize> {
        self.shared.row_by_id.get(id).copied()
    }

    /// `centeredCosine(rowA, rowB)`: 0 when either row is absent.
    pub fn centered_cosine(&self, row_a: Option<usize>, row_b: Option<usize>) -> f32 {
        match (row_a, row_b) {
            (Some(a), Some(b)) => self.shared.centered_audio.dot(a, b),
            _ => 0.0,
        }
    }

    /// `descriptorCosine(rowA, rowB)`: `None` without the descriptor space or when either row lacks one.
    pub fn descriptor_cosine(&self, row_a: Option<usize>, row_b: Option<usize>) -> Option<f32> {
        let dc = self.shared.centered_descriptor.as_ref()?;
        let (a, b) = (row_a?, row_b?);
        (dc.present(a) && dc.present(b)).then(|| dc.dot(a, b))
    }

    /// `centeredCosines(reference)`: [`SmartSnapshot::centered_cosine`] of `reference` with every row.
    pub fn centered_cosines(&self, reference: Option<usize>) -> Vec<f32> {
        let n = self.size();
        let mut out = vec![0f32; n];
        let Some(reference) = reference.filter(|&r| r < n) else {
            return out;
        };
        let rows: Vec<usize> = (0..n).collect();
        self.shared
            .centered_audio
            .dots(reference, &rows, n, &mut out, Some(&*self.shared.kernel));
        out
    }

    /// `descriptorCosines(reference)`: [`SmartSnapshot::descriptor_cosine`] of `reference` with every
    /// row that has a descriptor (0 elsewhere); `None` when `reference` has none.
    pub fn descriptor_cosines(&self, reference: Option<usize>) -> Option<Vec<f32>> {
        let dc = self.shared.centered_descriptor.as_ref()?;
        let reference = reference?;
        if !dc.present(reference) {
            return None;
        }
        let n = self.size();
        let rows: Vec<usize> = (0..n).filter(|&r| dc.present(r)).collect();
        let mut out = vec![0f32; n];
        dc.dots(
            reference,
            &rows,
            rows.len(),
            &mut out,
            Some(&*self.shared.kernel),
        );
        Some(out)
    }

    /// `textCosine(rowA, rowB)`: `None` when either row has no text vector.
    pub fn text_cosine(&self, row_a: Option<usize>, row_b: Option<usize>) -> Option<f32> {
        let tc = self.shared.centered_text.as_ref()?;
        let has = self.shared.has_text.as_ref()?;
        let (a, b) = (row_a?, row_b?);
        (*has.get(a)? && *has.get(b)?).then(|| tc.dot(a, b))
    }

    /// `SmartSnapshot.build(tracks)` with the default options.
    pub fn build(tracks: &[SmartTrack<'_>]) -> Option<SmartSnapshot> {
        Self::build_with::<()>(tracks, BuildOptions::default())
    }

    /// `SmartSnapshot.build(tracks, batchDotProducts, scratch, descriptorKeyOf, hubPenaltyOf,
    /// descriptorOf)`: `None` when no track has a usable audio row (960 wide, norm ≥ 1e-3).
    pub fn build_with<K: Eq + Hash>(
        tracks: &[SmartTrack<'_>],
        options: BuildOptions<'_, K>,
    ) -> Option<SmartSnapshot> {
        let BuildOptions {
            kernel,
            descriptor_key_of,
            descriptor_of,
            hub_penalty_of,
        } = options;
        let usable: Vec<&SmartTrack<'_>> =
            tracks.iter().filter(|t| usable_audio(t.audio)).collect();
        let n = usable.len();
        if n == 0 {
            return None;
        }

        let audio_rows: Vec<Option<&[f32]>> = usable.iter().map(|t| Some(t.audio)).collect();
        let audio_scales: Vec<f32> = usable
            .iter()
            .map(|t| 1f32 / coerce_at_least(norm(t.audio), 1e-12))
            .collect();
        let raw = Arc::new(ScaledRows::new(&audio_rows, &audio_scales, AUDIO_DIM));
        drop(audio_rows);

        // The corpus mean and one scale per row (`(raw − mean) × scale` read on demand).
        let mut row = vec![0f32; AUDIO_DIM];
        let mut mean = vec![0f32; AUDIO_DIM];
        for i in 0..n {
            raw.copy_into(i, &mut row, 0);
            for d in 0..AUDIO_DIM {
                mean[d] += row[d];
            }
        }
        for d in 0..AUDIO_DIM {
            mean[d] /= n as f32;
        }
        let mut centered_scales = vec![0f32; n];
        for i in 0..n {
            raw.copy_into(i, &mut row, 0);
            let mut sum_sq = 0f64;
            for d in 0..AUDIO_DIM {
                let v = row[d] - mean[d];
                sum_sq += f64::from(v) * f64::from(v);
            }
            centered_scales[i] = 1f32 / coerce_at_least(sum_sq.sqrt() as f32, 1e-12);
        }
        let typicality = compute_typicality(&raw, &mean, n);
        let centered = Arc::new(CentredRows::recomputed(
            Arc::clone(&raw),
            mean,
            centered_scales,
            None,
        ));

        // Text: unit rows (rawText), centred through them.
        let mut text_has = vec![false; n];
        let text_vectors: Vec<Option<&[f32]>> = usable
            .iter()
            .enumerate()
            .map(|(i, t)| match t.text {
                Some(v) if v.len() == TEXT_DIM && norm(v) > 1e-9 => {
                    text_has[i] = true;
                    Some(v)
                }
                _ => None,
            })
            .collect();
        let any_text = text_has.iter().any(|&h| h);
        let (raw_text, centered_text, has_text) = if any_text {
            let scales: Vec<f32> = text_vectors
                .iter()
                .map(|v| v.map_or(0.0, |v| 1f32 / coerce_at_least(norm(v), 1e-12)))
                .collect();
            let raw_text = Arc::new(ScaledRows::new(&text_vectors, &scales, TEXT_DIM));
            let centred = Arc::new(centred_through(&raw_text, &text_has));
            (Some(raw_text), Some(centred), Some(text_has))
        } else {
            (None, None, None)
        };
        drop(text_vectors);

        // Engine B: artist-free text rows, centred the same way.
        let mut sem_has = vec![false; n];
        let sem_vectors: Vec<Option<&[f32]>> = usable
            .iter()
            .enumerate()
            .map(|(i, t)| match t.sem_text {
                Some(v) if v.len() == TEXT_DIM && norm(v) > 1e-9 => {
                    sem_has[i] = true;
                    Some(v)
                }
                _ => None,
            })
            .collect();
        let semantic_text = if sem_has.iter().any(|&h| h) {
            let scales: Vec<f32> = sem_vectors
                .iter()
                .map(|v| v.map_or(0.0, |v| 1f32 / coerce_at_least(norm(v), 1e-12)))
                .collect();
            let rows = Arc::new(ScaledRows::new(&sem_vectors, &scales, TEXT_DIM));
            Some(Arc::new(centred_through(&rows, &sem_has)))
        } else {
            None
        };
        drop(sem_vectors);

        // One width per snapshot: the first usable descriptor sets it.
        let read_descriptor = |t: &SmartTrack<'_>| -> Option<Vec<f32>> {
            match descriptor_of {
                Some(f) => f(t),
                None => t.descriptor.map(<[f32]>::to_vec),
            }
        };
        let descriptor_dim = usable
            .iter()
            .find_map(|t| {
                read_descriptor(t)
                    .filter(|v| !v.is_empty() && norm(v) > 1e-9)
                    .map(|v| v.len())
            })
            .unwrap_or(DESCRIPTOR_DIM);
        let centered_descriptor =
            centred_distinct(&usable, descriptor_dim, descriptor_key_of, &read_descriptor)
                .map(Arc::new);

        let ids: Vec<String> = usable.iter().map(|t| t.id.to_string()).collect();
        let hub_penalty = hub_penalty_of
            .and_then(|f| f(&ids))
            .filter(|p| p.len() == n)
            .unwrap_or_else(|| compute_hub_penalty(&centered, HUB_ANCHOR_SAMPLE, &*kernel));

        let tracks: Vec<SnapshotTrack> = usable
            .iter()
            .zip(ids)
            .map(|(t, id)| SnapshotTrack {
                id,
                energy: t.energy,
            })
            .collect();
        let mut row_by_id = HashMap::with_capacity(n);
        for (i, t) in tracks.iter().enumerate() {
            row_by_id.insert(t.id.clone(), i);
        }
        Some(SmartSnapshot {
            shared: Arc::new(Shared {
                tracks,
                raw_audio: raw,
                centered_audio: centered,
                typicality,
                centered_text,
                has_text,
                centered_descriptor,
                descriptor_dim,
                raw_text,
                kernel,
                semantic_text,
                row_by_id,
            }),
            hub_penalty: Arc::new(hub_penalty),
        })
    }
}

/// `computeTypicality(raw, mean, n)` (SmartSnapshot.kt:329): every row's projection onto the mean
/// direction, z-scored; all zeros when the mean is degenerate or every row projects alike.
fn compute_typicality(raw: &ScaledRows, mean: &[f32], n: usize) -> Vec<f32> {
    let mut out = vec![0f32; n];
    let mean_norm = norm(mean);
    if mean_norm < DEGENERATE_NORM_EPS {
        return out;
    }
    let scale = 1f32 / mean_norm;
    let mut row = vec![0f32; AUDIO_DIM];
    let mut sum = 0f64;
    for i in 0..n {
        raw.copy_into(i, &mut row, 0);
        let mut dot = 0f32;
        for d in 0..AUDIO_DIM {
            dot += row[d] * mean[d] * scale;
        }
        out[i] = dot;
        sum += f64::from(dot);
    }
    let average = (sum / n as f64) as f32;
    let mut sum_sq = 0f64;
    for &v in &out {
        let delta = v - average;
        sum_sq += f64::from(delta) * f64::from(delta);
    }
    let deviation = (sum_sq / n as f64).sqrt() as f32;
    if deviation < DEGENERATE_NORM_EPS {
        return vec![0f32; n];
    }
    for v in out.iter_mut() {
        *v = (*v - average) / deviation;
    }
    out
}

/// `centredThrough(raw, has)` (SmartSnapshot.kt:442): the mean over the rows that have a vector,
/// summed in row order, and one scale per row.
fn centred_through(raw: &Arc<ScaledRows>, has: &[bool]) -> CentredRows {
    let n = raw.size();
    let dim = raw.dim();
    let mut row = vec![0f32; dim];
    let mut mean = vec![0f32; dim];
    let mut present = 0i32;
    for i in 0..n {
        if has[i] {
            present += 1;
            raw.copy_into(i, &mut row, 0);
            for d in 0..dim {
                mean[d] += row[d];
            }
        }
    }
    for d in 0..dim {
        mean[d] /= present as f32;
    }
    let mut scales = vec![0f32; n];
    for i in 0..n {
        if !has[i] {
            continue;
        }
        raw.copy_into(i, &mut row, 0);
        let mut sum_sq = 0f64;
        for d in 0..dim {
            let v = row[d] - mean[d];
            sum_sq += f64::from(v) * f64::from(v);
        }
        scales[i] = 1f32 / coerce_at_least(sum_sq.sqrt() as f32, 1e-12);
    }
    CentredRows::recomputed(Arc::clone(raw), mean, scales, Some(has.to_vec()))
}

/// `centredDistinct(tracks, dim, scratch, keyOf, select)` (SmartSnapshot.kt:475): centred rows of a
/// space stored once per distinct unit vector (compared by bits); the mean still sums every present
/// row in row order.
fn centred_distinct<K: Eq + Hash>(
    tracks: &[&SmartTrack<'_>],
    dim: usize,
    key_of: Option<DescriptorKeyOf<'_, K>>,
    select: &dyn Fn(&SmartTrack<'_>) -> Option<Vec<f32>>,
) -> Option<CentredRows> {
    let n = tracks.len();
    let mut has = vec![false; n];
    let mut index: Vec<Option<usize>> = vec![None; n];
    let mut present = 0i32;
    let mut units: Vec<f32> = Vec::new();
    let mut unit_count = 0usize;
    // Hash of a unit row's bit patterns → the distinct rows with that hash, in insertion order.
    let mut by_hash: HashMap<i32, Vec<usize>> = HashMap::new();
    // A seen key → the stored row its descriptor went to (`None`: it had none).
    let mut by_key: HashMap<K, Option<usize>> = HashMap::new();
    for i in 0..n {
        let key = key_of.and_then(|f| f(tracks[i]));
        let key = match key {
            Some(key) => {
                if let Some(&seen) = by_key.get(&key) {
                    if let Some(u) = seen {
                        has[i] = true;
                        present += 1;
                        index[i] = Some(u);
                    }
                    continue;
                }
                Some(key)
            }
            None => None,
        };
        let v = select(tracks[i]);
        let found = match v {
            Some(v) if v.len() == dim => {
                let length = norm(&v);
                if length > 1e-9 {
                    has[i] = true;
                    present += 1;
                    let scale = 1f32 / coerce_at_least(length, 1e-12);
                    let unit: Vec<f32> = v.iter().map(|&x| x * scale).collect();
                    let hash = unit.iter().fold(17i32, |h, x| {
                        31i32.wrapping_mul(h).wrapping_add(x.to_bits() as i32)
                    });
                    let same = by_hash.entry(hash).or_default();
                    let existing = same.iter().copied().find(|&u| {
                        units[u * dim..(u + 1) * dim]
                            .iter()
                            .zip(&unit)
                            .all(|(a, b)| a.to_bits() == b.to_bits())
                    });
                    let u = existing.unwrap_or_else(|| {
                        units.extend_from_slice(&unit);
                        unit_count += 1;
                        same.push(unit_count - 1);
                        unit_count - 1
                    });
                    index[i] = Some(u);
                    Some(u)
                } else {
                    None
                }
            }
            _ => None,
        };
        if let Some(key) = key {
            by_key.insert(key, found);
        }
    }
    drop(by_key);
    if present == 0 {
        return None;
    }
    drop(by_hash);

    let mut mean = vec![0f32; dim];
    for i in 0..n {
        if let (true, Some(u)) = (has[i], index[i]) {
            let stored = &units[u * dim..(u + 1) * dim];
            for d in 0..dim {
                mean[d] += stored[d];
            }
        }
    }
    for d in 0..dim {
        mean[d] /= present as f32;
    }
    let mut centred = vec![0f32; unit_count * dim];
    for u in 0..unit_count {
        let values = &mut centred[u * dim..(u + 1) * dim];
        values.copy_from_slice(&units[u * dim..(u + 1) * dim]);
        let mut sum_sq = 0f64;
        for d in 0..dim {
            let v = values[d] - mean[d];
            values[d] = v;
            sum_sq += f64::from(v) * f64::from(v);
        }
        let scale = 1f32 / coerce_at_least(sum_sq.sqrt() as f32, 1e-12);
        for x in values.iter_mut() {
            *x *= scale;
        }
    }
    Some(CentredRows::indexed(centred, dim, index, has))
}
