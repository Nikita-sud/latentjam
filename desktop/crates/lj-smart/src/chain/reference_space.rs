// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! A minimal stand-in for `SmartSnapshot.build` (`SmartSnapshot.kt`): the usable audio rows,
//! their centred and renormalised space (`RecomputedCentredRows`), the centred text rows
//! (`centredThrough`) and the centred descriptors (`centredDistinct`), with the same float
//! operations in the same order, so every cosine is the snapshot's float. No hub penalty, no
//! typicality, no Engine B text.
//!
//! Written for the leaves' tests and the golden check (test support); it should merge into the
//! snapshot port, which owns `SmartSnapshot`.

use lj_playback::kt::max_f32;

use super::space::ChainSpace;

/// `SmartSnapshot.AUDIO_DIM`.
pub const AUDIO_DIM: usize = 960;
/// `SmartSnapshot.TEXT_DIM`.
pub const TEXT_DIM: usize = 384;
/// `SmartSnapshot.DESCRIPTOR_DIM`: the descriptor width when no track carries one.
pub const DESCRIPTOR_DIM: usize = 768;
/// `SmartSnapshot.DEGENERATE_NORM_EPS`.
pub const DEGENERATE_NORM_EPS: f32 = 1e-3;

/// The parts of a `SmartTrack` and its `TrackMeta` the stand-in reads.
#[derive(Debug, Clone, Default)]
pub struct ReferenceTrack {
    /// `SmartTrack.id`.
    pub id: String,
    /// `SmartTrack.audioRow`, as stored (the half-rounded floats for the engine's audio table).
    pub audio: Vec<f32>,
    /// `SmartTrack.textRow`.
    pub text: Option<Vec<f32>>,
    /// The descriptor `descriptorOf` returns for the row.
    pub descriptor: Option<Vec<f32>>,
    /// `SmartTrack.energy` (NaN when unknown).
    pub energy: f32,
    /// `TrackMeta.artists`: the keys `sharesArtistWith` intersects.
    pub artists: Vec<String>,
    /// `TrackMeta.genreFamilies`.
    pub genre_families: Vec<String>,
    /// `TrackMeta.language`.
    pub language: Option<String>,
    /// `TrackMeta.eraYear`.
    pub era_year: Option<i32>,
}

impl ReferenceTrack {
    /// A track with an id and an audio row; everything else unknown.
    pub fn new(id: impl Into<String>, audio: Vec<f32>) -> ReferenceTrack {
        ReferenceTrack {
            id: id.into(),
            audio,
            energy: f32::NAN,
            ..ReferenceTrack::default()
        }
    }
}

/// Rows read through one scale each (`ScaledRows`) and centred (`RecomputedCentredRows`).
#[derive(Debug, Clone)]
struct Centred {
    rows: Vec<Option<Vec<f32>>>,
    raw_scales: Vec<f32>,
    mean: Vec<f32>,
    scales: Vec<f32>,
    dim: usize,
}

impl Centred {
    fn present(&self, row: usize) -> bool {
        self.rows[row].is_some()
    }

    /// `RecomputedCentredRows.copyRow`.
    fn copy_row(&self, row: usize, out: &mut [f32]) {
        match &self.rows[row] {
            None => out.fill(0.0),
            Some(v) => {
                let raw = self.raw_scales[row];
                let scale = self.scales[row];
                for d in 0..self.dim {
                    out[d] = (v[d] * raw - self.mean[d]) * scale;
                }
            }
        }
    }

    /// `RecomputedCentredRows.dot` (`at(a, d) * at(b, d)` summed in `d` order).
    fn dot(&self, a: usize, b: usize) -> f32 {
        let (Some(va), Some(vb)) = (&self.rows[a], &self.rows[b]) else {
            return 0.0;
        };
        let (ra, rb) = (self.raw_scales[a], self.raw_scales[b]);
        let (sa, sb) = (self.scales[a], self.scales[b]);
        let mut dot = 0f32;
        for d in 0..self.dim {
            dot += ((va[d] * ra - self.mean[d]) * sa) * ((vb[d] * rb - self.mean[d]) * sb);
        }
        dot
    }

    /// `CentredRows.dots` with the portable kernel: each row's products with the reference's
    /// copied row, summed in `d` order.
    fn dots(&self, reference: usize, rows: impl Iterator<Item = usize>, out: &mut [f32]) {
        let mut query = vec![0f32; self.dim];
        self.copy_row(reference, &mut query);
        let mut row_buf = vec![0f32; self.dim];
        for row in rows {
            self.copy_row(row, &mut row_buf);
            let mut dot = 0f32;
            for d in 0..self.dim {
                dot += row_buf[d] * query[d];
            }
            out[row] = dot;
        }
    }
}

/// `SmartSnapshot.norm`: the square root of a `Double` sum of squares, as a float.
pub fn norm(v: &[f32]) -> f32 {
    let mut sum_sq = 0.0f64;
    for &x in v {
        sum_sq += x as f64 * x as f64;
    }
    sum_sq.sqrt() as f32
}

/// The `Double` sum of squared differences from the mean, inverted as `SmartSnapshot.build` does.
fn centred_scale(row: &[f32], raw_scale: f32, mean: &[f32]) -> f32 {
    let mut sum_sq = 0.0f64;
    for d in 0..mean.len() {
        let v = row[d] * raw_scale - mean[d];
        sum_sq += v as f64 * v as f64;
    }
    1.0 / max_f32(sum_sq.sqrt() as f32, 1e-12)
}

/// `centredThrough(raw, has)` over rows with their raw scales (absent rows `None`).
fn centred_through(rows: Vec<Option<Vec<f32>>>, raw_scales: Vec<f32>, dim: usize) -> Centred {
    let mut mean = vec![0f32; dim];
    let mut present = 0i32;
    for (i, row) in rows.iter().enumerate() {
        if let Some(v) = row {
            present += 1;
            for d in 0..dim {
                mean[d] += v[d] * raw_scales[i];
            }
        }
    }
    for m in mean.iter_mut() {
        *m /= present as f32;
    }
    let scales = rows
        .iter()
        .enumerate()
        .map(|(i, row)| match row {
            Some(v) => centred_scale(v, raw_scales[i], &mean),
            None => 0.0,
        })
        .collect();
    Centred {
        rows,
        raw_scales,
        mean,
        scales,
        dim,
    }
}

/// The stand-in snapshot.
#[derive(Debug, Clone)]
pub struct ReferenceSpace {
    tracks: Vec<ReferenceTrack>,
    audio: Centred,
    text: Option<Centred>,
    descriptor: Option<Centred>,
    has_descriptor: Option<Vec<bool>>,
}

impl ReferenceSpace {
    /// `SmartSnapshot.build(tracks)`: rows whose audio is [`AUDIO_DIM`] wide with a norm of at
    /// least [`DEGENERATE_NORM_EPS`], in input order; `None` when there is none.
    pub fn build(tracks: Vec<ReferenceTrack>) -> Option<ReferenceSpace> {
        let usable: Vec<ReferenceTrack> = tracks
            .into_iter()
            .filter(|t| t.audio.len() == AUDIO_DIM && norm(&t.audio) >= DEGENERATE_NORM_EPS)
            .collect();
        let n = usable.len();
        if n == 0 {
            return None;
        }
        // Audio: every row present; the mean summed row by row in float, then divided by n.
        let raw_scales: Vec<f32> = usable
            .iter()
            .map(|t| 1.0 / max_f32(norm(&t.audio), 1e-12))
            .collect();
        let rows: Vec<Option<Vec<f32>>> = usable.iter().map(|t| Some(t.audio.clone())).collect();
        let audio = centred_through(rows, raw_scales, AUDIO_DIM);

        // Text: rows of TEXT_DIM with a norm above 1e-9.
        let text_rows: Vec<Option<Vec<f32>>> = usable
            .iter()
            .map(|t| {
                t.text
                    .as_ref()
                    .filter(|v| v.len() == TEXT_DIM && norm(v) > 1e-9)
                    .cloned()
            })
            .collect();
        let text = if text_rows.iter().any(Option::is_some) {
            let scales = text_rows
                .iter()
                .map(|r| r.as_ref().map_or(0.0, |v| 1.0 / max_f32(norm(v), 1e-12)))
                .collect();
            Some(centred_through(text_rows, scales, TEXT_DIM))
        } else {
            None
        };

        // Descriptors (`centredDistinct`): the first usable descriptor sets the width; a row's
        // unit vector is `v * (1 / max(norm, 1e-12))`, and the units are centred like the rest.
        let descriptor_dim = usable
            .iter()
            .find_map(|t| {
                t.descriptor
                    .as_ref()
                    .filter(|v| !v.is_empty() && norm(v) > 1e-9)
                    .map(Vec::len)
            })
            .unwrap_or(DESCRIPTOR_DIM);
        let units: Vec<Option<Vec<f32>>> = usable
            .iter()
            .map(|t| {
                let v = t.descriptor.as_ref()?;
                if v.len() != descriptor_dim {
                    return None;
                }
                let length = norm(v);
                if !(length > 1e-9) {
                    return None;
                }
                let scale = 1.0 / max_f32(length, 1e-12);
                Some(v.iter().map(|x| x * scale).collect())
            })
            .collect();
        let (descriptor, has_descriptor) = if units.iter().any(Option::is_some) {
            let has: Vec<bool> = units.iter().map(Option::is_some).collect();
            // The units are stored already scaled: their raw scale is 1, and `x * 1.0` is exact.
            let ones = vec![1.0; n];
            (
                Some(centred_through(units, ones, descriptor_dim)),
                Some(has),
            )
        } else {
            (None, None)
        };
        Some(ReferenceSpace {
            tracks: usable,
            audio,
            text,
            descriptor,
            has_descriptor,
        })
    }

    /// The usable tracks, in row order.
    pub fn tracks(&self) -> &[ReferenceTrack] {
        &self.tracks
    }

    /// `rowOf(id)`: the first row of `id`.
    pub fn row_of(&self, id: &str) -> Option<usize> {
        self.tracks.iter().position(|t| t.id == id)
    }
}

impl ChainSpace for ReferenceSpace {
    fn size(&self) -> usize {
        self.tracks.len()
    }

    fn centered_cosine(&self, row_a: usize, row_b: usize) -> f32 {
        self.audio.dot(row_a, row_b)
    }

    fn descriptor_cosine(&self, row_a: usize, row_b: usize) -> Option<f32> {
        let d = self.descriptor.as_ref()?;
        if !d.present(row_a) || !d.present(row_b) {
            return None;
        }
        Some(d.dot(row_a, row_b))
    }

    fn text_cosine(&self, row_a: usize, row_b: usize) -> Option<f32> {
        let t = self.text.as_ref()?;
        if !t.present(row_a) || !t.present(row_b) {
            return None;
        }
        Some(t.dot(row_a, row_b))
    }

    fn centered_cosines(&self, reference: usize) -> Vec<f32> {
        let mut out = vec![0f32; self.size()];
        self.audio.dots(reference, 0..self.size(), &mut out);
        out
    }

    fn descriptor_cosines(&self, reference: usize) -> Option<Vec<f32>> {
        let d = self.descriptor.as_ref()?;
        if !d.present(reference) {
            return None;
        }
        let mut out = vec![0f32; self.size()];
        d.dots(
            reference,
            (0..self.size()).filter(|&r| d.present(r)),
            &mut out,
        );
        Some(out)
    }

    fn has_descriptor(&self) -> Option<&[bool]> {
        self.has_descriptor.as_deref()
    }

    fn energy(&self, row: usize) -> f32 {
        self.tracks[row].energy
    }

    fn shares_artist(&self, row_a: usize, row_b: usize) -> bool {
        let other = &self.tracks[row_b].artists;
        self.tracks[row_a].artists.iter().any(|a| other.contains(a))
    }

    fn genre_families(&self, row: usize) -> &[String] {
        &self.tracks[row].genre_families
    }

    fn language(&self, row: usize) -> Option<&str> {
        self.tracks[row].language.as_deref()
    }

    fn era_year(&self, row: usize) -> Option<i32> {
        self.tracks[row].era_year
    }
}
