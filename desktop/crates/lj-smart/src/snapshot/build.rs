// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `SmartSnapshot` (SmartSnapshot.kt:14-579): the library prepared for chain building — centred
//! spaces, the hub penalty, typicality and availability masks — computed once per press.

#![allow(clippy::needless_range_loop)]

use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use std::sync::{Arc, Mutex, PoisonError};

use lj_analysis::half;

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

/// A track's audio row: floats, or the IEEE halves a half table stores, each standing for the
/// float it represents exactly ([`half::to_float`]). The desktop hands the sound table's halves
/// over in place, so a snapshot build no longer widens every row into a float copy first (384 MB
/// at 100,000 tracks); every value read is the float the copy held. When every row lies in one
/// shared buffer ([`AudioRow::Shared`]) the snapshot reads that buffer instead of keeping a copy
/// of its own (192 MB at 100,000 tracks), as the Kotlin reads the index's arrays. Engine B's text
/// rows, another half table's, are handed over the same way.
#[derive(Debug, Clone, Copy)]
pub enum AudioRow<'a> {
    /// The row as floats.
    Floats(&'a [f32]),
    /// The row as halves.
    Halves(&'a [u16]),
    /// The row as halves, `len` of them from `start` in a shared buffer.
    Shared {
        /// The buffer (a half table's).
        buffer: &'a Arc<Vec<u16>>,
        /// Where the row starts.
        start: usize,
        /// Values in the row.
        len: usize,
    },
}

impl<'a> AudioRow<'a> {
    /// The row's halves, for a half row (a shared row past the buffer's end reads as empty).
    pub fn halves(&self) -> Option<&'a [u16]> {
        match *self {
            AudioRow::Floats(_) => None,
            AudioRow::Halves(h) => Some(h),
            AudioRow::Shared { buffer, start, len } => {
                Some(buffer.get(start..start + len).unwrap_or(&[]))
            }
        }
    }

    /// Values in the row.
    pub fn len(&self) -> usize {
        match self {
            AudioRow::Floats(v) => v.len(),
            _ => self.halves().map_or(0, <[u16]>::len),
        }
    }

    /// Whether the row is empty.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// `norm` of the row's floats: the same squares summed in the same order.
    pub fn norm(&self) -> f32 {
        match self.halves() {
            None => match self {
                AudioRow::Floats(v) => norm(v),
                _ => 0.0,
            },
            Some(h) => {
                let mut sum_sq = 0f64;
                for &b in h {
                    let x = half::to_float(b);
                    sum_sq += f64::from(x) * f64::from(x);
                }
                sum_sq.sqrt() as f32
            }
        }
    }

    /// [`usable_audio`] of the row's floats.
    pub fn usable(&self) -> bool {
        self.len() == AUDIO_DIM && self.norm() >= DEGENERATE_NORM_EPS
    }
}

/// `SmartTrack` (SmartSnapshot.kt:18): one track's inputs. Only the audio row is required. The
/// Kotlin's `meta` (`TrackMeta`) is not carried: the snapshot's rows are in input order, so a caller
/// pairs its metadata by row.
#[derive(Debug, Clone, Copy)]
pub struct SmartTrack<'a> {
    /// `id`.
    pub id: &'a str,
    /// `audioRow`: the stored audio vector, as the index reads it back.
    pub audio: AudioRow<'a>,
    /// `textRow`: the trusted-text vector.
    pub text: Option<&'a [f32]>,
    /// `descriptor`: the artist descriptor (read through [`BuildOptions::descriptor_of`] when given).
    pub descriptor: Option<&'a [f32]>,
    /// `energy`: NaN when unknown.
    pub energy: f32,
    /// `semTextRow`: Engine B's artist-free text vector.
    pub sem_text: Option<AudioRow<'a>>,
}

impl<'a> SmartTrack<'a> {
    /// A track with only its audio row (energy unknown).
    pub fn new(id: &'a str, audio: &'a [f32]) -> SmartTrack<'a> {
        SmartTrack {
            id,
            audio: AudioRow::Floats(audio),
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
/// (`Sync`: the rows' keys are worked out on several threads, each by itself.)
pub type DescriptorKeyOf<'f, K> = &'f (dyn Fn(&SmartTrack<'_>) -> Option<K> + Sync);
/// `descriptorOf`: a row's descriptor. (`Sync`: distinct rows are read on several threads.)
pub type DescriptorOf<'f> = &'f (dyn Fn(&SmartTrack<'_>) -> Option<Vec<f32>> + Sync);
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
    /// The buffer the rows' trusted-text vectors are slices of (a float table's), when they
    /// are: the snapshot reads them there instead of keeping a copy ([`ScaledRows::new_in`]).
    pub text_rows: Option<Arc<Vec<f32>>>,
}

impl<K> Default for BuildOptions<'_, K> {
    fn default() -> Self {
        BuildOptions {
            kernel: Arc::new(Portable),
            descriptor_key_of: None,
            descriptor_of: None,
            hub_penalty_of: None,
            text_rows: None,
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
    /// The last [`SmartSnapshot::centered_cosines`] and [`SmartSnapshot::descriptor_cosines`]
    /// answered, by reference row: a press asks for its seed's twice (the pool's ranking and the
    /// theme's features). Pure functions of the snapshot, so the kept answer is the computed one.
    last_cosines: Mutex<Option<(usize, Vec<f32>)>>,
    last_descriptor_cosines: Mutex<Option<(usize, Option<Vec<f32>>)>>,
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
        let memo = &self.shared.last_cosines;
        if let Some(r) = reference.filter(|&r| r < n) {
            let kept = memo.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some((_, v)) = kept.as_ref().filter(|(at, _)| *at == r) {
                return v.clone();
            }
        }
        let out = self.compute_centered_cosines(reference);
        if let Some(r) = reference.filter(|&r| r < n) {
            *memo.lock().unwrap_or_else(PoisonError::into_inner) = Some((r, out.clone()));
        }
        out
    }

    fn compute_centered_cosines(&self, reference: Option<usize>) -> Vec<f32> {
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
        let r = reference?;
        let memo = &self.shared.last_descriptor_cosines;
        {
            let kept = memo.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some((_, v)) = kept.as_ref().filter(|(at, _)| *at == r) {
                return v.clone();
            }
        }
        let out = self.compute_descriptor_cosines(reference);
        *memo.lock().unwrap_or_else(PoisonError::into_inner) = Some((r, out.clone()));
        out
    }

    fn compute_descriptor_cosines(&self, reference: Option<usize>) -> Option<Vec<f32>> {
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
    pub fn build_with<K: Eq + Hash + Send>(
        tracks: &[SmartTrack<'_>],
        options: BuildOptions<'_, K>,
    ) -> Option<SmartSnapshot> {
        let BuildOptions {
            kernel,
            descriptor_key_of,
            descriptor_of,
            hub_penalty_of,
            text_rows: lent_text,
        } = options;
        let usable: Vec<&SmartTrack<'_>> = tracks.iter().filter(|t| t.audio.usable()).collect();
        let n = usable.len();
        if n == 0 {
            return None;
        }

        let _st = crate::stage::t("    raw audio rows");
        let audio_rows: Vec<AudioRow<'_>> = usable.iter().map(|t| t.audio).collect();
        let audio_scales: Vec<f32> = usable
            .iter()
            .map(|t| 1f32 / coerce_at_least(t.audio.norm(), 1e-12))
            .collect();
        let raw = Arc::new(ScaledRows::from_audio_rows(
            &audio_rows,
            &audio_scales,
            AUDIO_DIM,
        ));
        drop(audio_rows);

        drop(_st);
        let _st = crate::stage::t("    centring+typicality");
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

        drop(_st);
        let _st = crate::stage::t("    text+sem rows");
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
            let raw_text = Arc::new(ScaledRows::new_in(
                &text_vectors,
                &scales,
                TEXT_DIM,
                lent_text.as_ref(),
            ));
            let centred = Arc::new(centred_through(&raw_text, &text_has));
            (Some(raw_text), Some(centred), Some(text_has))
        } else {
            (None, None, None)
        };
        drop(text_vectors);

        // Engine B: artist-free text rows, centred the same way.
        let mut sem_has = vec![false; n];
        let absent = AudioRow::Halves(&[]);
        let mut sem_scales = vec![0f32; n];
        let sem_rows: Vec<AudioRow<'_>> = usable
            .iter()
            .enumerate()
            .map(|(i, t)| match t.sem_text {
                Some(v) if v.len() == TEXT_DIM => {
                    let length = v.norm();
                    if length > 1e-9 {
                        sem_has[i] = true;
                        sem_scales[i] = 1f32 / coerce_at_least(length, 1e-12);
                        v
                    } else {
                        absent
                    }
                }
                _ => absent,
            })
            .collect();
        let semantic_text = if sem_has.iter().any(|&h| h) {
            let rows = Arc::new(ScaledRows::from_audio_rows(
                &sem_rows,
                &sem_scales,
                TEXT_DIM,
            ));
            Some(Arc::new(centred_through(&rows, &sem_has)))
        } else {
            None
        };
        drop(sem_rows);

        drop(_st);
        let _st = crate::stage::t("    descriptors");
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

        drop(_st);
        let _st = crate::stage::t("    hub penalty");
        let ids: Vec<String> = usable.iter().map(|t| t.id.to_string()).collect();
        let hub_penalty = hub_penalty_of
            .and_then(|f| f(&ids))
            .filter(|p| p.len() == n)
            .unwrap_or_else(|| compute_hub_penalty(&centered, HUB_ANCHOR_SAMPLE, &*kernel));

        drop(_st);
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
                last_cosines: Mutex::new(None),
                last_descriptor_cosines: Mutex::new(None),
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
///
/// The desktop reads the keys, and then the descriptors of the rows the loop will read (each key's
/// first row, and every keyless row), on [`crate::parallel`]'s workers before the loop, which then
/// runs as the Kotlin's over those answers: `key_of` and `select` are pure (`BuildOptions`), so a
/// row's answer is the same whichever thread computed it, and the loop takes them in row order.
fn centred_distinct<K: Eq + Hash + Send>(
    tracks: &[&SmartTrack<'_>],
    dim: usize,
    key_of: Option<DescriptorKeyOf<'_, K>>,
    select: &(dyn Fn(&SmartTrack<'_>) -> Option<Vec<f32>> + Sync),
) -> Option<CentredRows> {
    let n = tracks.len();
    const CHUNK: usize = 256;
    let mut keys: Vec<Option<K>> = match key_of {
        Some(f) => crate::parallel::map_ranges(n, CHUNK, |rows| {
            tracks[rows].iter().map(|t| f(t)).collect::<Vec<_>>()
        })
        .into_iter()
        .flatten()
        .collect(),
        None => (0..n).map(|_| None).collect(),
    };
    // The rows whose descriptor the loop reads: keyless rows, and each key's first row.
    let mut read = vec![false; n];
    {
        let mut first: HashSet<&K> = HashSet::new();
        for (i, key) in keys.iter().enumerate() {
            read[i] = key.as_ref().is_none_or(|k| first.insert(k));
        }
    }
    let to_read: Vec<usize> = (0..n).filter(|&i| read[i]).collect();
    let mut selected: Vec<Option<Vec<f32>>> = vec![None; n];
    let answers = crate::parallel::map_ranges(to_read.len(), 16, |part| {
        to_read[part]
            .iter()
            .map(|&i| select(tracks[i]))
            .collect::<Vec<_>>()
    });
    for (&i, v) in to_read.iter().zip(answers.into_iter().flatten()) {
        selected[i] = v;
    }
    drop(read);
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
        let key = keys[i].take();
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
        let v = selected[i].take();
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
