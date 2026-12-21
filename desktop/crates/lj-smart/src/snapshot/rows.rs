// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `ScaledRows` (SmartSnapshot.kt:581-683): unit-normalised rows kept as the vectors they were built
//! from, each with the scale that normalises it. Element `d` of row `r` is `vectors[r][d] * scales[r]`,
//! one float multiplication repeated on every read, so every value, copy and sum is the float a
//! matrix of its own would store.
//!
//! The Kotlin reads the index's own arrays in place. Here the snapshot keeps its own copy of the
//! vectors, as IEEE halves when every value of the space is exactly a half (the phone's audio rows
//! and Engine B rows are: `HalfRowStore`), else as floats: either way each read gives back exactly
//! the float that was handed in.

#![allow(clippy::needless_range_loop)]

use std::sync::Arc;

use lj_analysis::half;

use super::build::AudioRow;

/// The stored vectors of one space, flat (`dim` values per row; an absent row holds zeros).
#[derive(Debug, Clone)]
enum Values {
    Floats(Vec<f32>),
    /// Halves; every value handed in round-tripped through a half bit for bit.
    Halves(Vec<u16>),
    /// Halves read in place from a shared buffer (a half table's): row `r` is `dim` values
    /// from `starts[r]` (0 for an absent row, which is never read).
    Shared {
        buffer: Arc<Vec<u16>>,
        starts: Vec<usize>,
    },
    /// Floats read in place from a shared buffer (a float table's: the trusted text's), as
    /// [`Values::Shared`] does for halves.
    SharedFloats {
        buffer: Arc<Vec<f32>>,
        starts: Vec<usize>,
    },
}

/// Where each present row of `vectors` starts in `buffer`, when every one of them is a `dim`-long
/// slice of it starting at a multiple of `dim`; `None` otherwise.
fn starts_in(
    buffer: &[f32],
    vectors: &[Option<&[f32]>],
    present: &[bool],
    dim: usize,
) -> Option<Vec<usize>> {
    let base = buffer.as_ptr() as usize;
    let size = std::mem::size_of::<f32>();
    let mut starts = vec![0usize; vectors.len()];
    for (r, (v, &p)) in vectors.iter().zip(present).enumerate() {
        if !p {
            continue;
        }
        let at = (*v)?.as_ptr() as usize;
        let offset = at.checked_sub(base)?;
        if !offset.is_multiple_of(size) {
            return None;
        }
        let start = offset / size;
        if !start.is_multiple_of(dim) || start + dim > buffer.len() {
            return None;
        }
        starts[r] = start;
    }
    Some(starts)
}

/// `ScaledRows`: rows `vectors[r] * scales[r]`; an absent row reads as zeros.
#[derive(Debug, Clone)]
pub struct ScaledRows {
    dim: usize,
    present: Vec<bool>,
    values: Values,
    scales: Vec<f32>,
}

impl ScaledRows {
    /// `ScaledRows(vectors, scales, dim)`. Rows that are not `dim` wide are kept as absent (the
    /// Kotlin never builds such rows); `scales` shorter than `vectors` scale the rest by 0.
    pub fn new(vectors: &[Option<&[f32]>], scales: &[f32], dim: usize) -> ScaledRows {
        ScaledRows::new_in(vectors, scales, dim, None)
    }

    /// [`Self::new`] over rows that may all be rows of `lent` (a float table's buffer, each row
    /// starting at a multiple of `dim`): then they are read there in place, the same floats a
    /// copy would hold, and the snapshot keeps no copy of its own (the trusted text's rows:
    /// 1.5 KB a track). Rows from anywhere else are copied as `new` copies them.
    pub fn new_in(
        vectors: &[Option<&[f32]>],
        scales: &[f32],
        dim: usize,
        lent: Option<&Arc<Vec<f32>>>,
    ) -> ScaledRows {
        let n = vectors.len();
        let present: Vec<bool> = vectors
            .iter()
            .map(|v| v.is_some_and(|v| v.len() == dim))
            .collect();
        if let Some(buffer) = lent {
            if let Some(starts) = starts_in(buffer, vectors, &present, dim) {
                return ScaledRows {
                    dim,
                    present,
                    values: Values::SharedFloats {
                        buffer: Arc::clone(buffer),
                        starts,
                    },
                    scales: (0..n)
                        .map(|r| scales.get(r).copied().unwrap_or(0.0))
                        .collect(),
                };
            }
        }
        let exact_halves = vectors
            .iter()
            .zip(&present)
            .filter(|(_, &p)| p)
            .flat_map(|(v, _)| v.unwrap_or(&[]).iter())
            .all(|&x| half::to_float(half::to_half(x)).to_bits() == x.to_bits());
        let values = if exact_halves {
            let mut out = vec![0u16; n * dim];
            for (r, v) in vectors.iter().enumerate() {
                if let (true, Some(v)) = (present[r], v) {
                    for (o, &x) in out[r * dim..(r + 1) * dim].iter_mut().zip(v.iter()) {
                        *o = half::to_half(x);
                    }
                }
            }
            Values::Halves(out)
        } else {
            let mut out = vec![0f32; n * dim];
            for (r, v) in vectors.iter().enumerate() {
                if let (true, Some(v)) = (present[r], v) {
                    out[r * dim..(r + 1) * dim].copy_from_slice(v);
                }
            }
            Values::Floats(out)
        };
        let scales = (0..n)
            .map(|r| scales.get(r).copied().unwrap_or(0.0))
            .collect();
        ScaledRows {
            dim,
            present,
            values,
            scales,
        }
    }

    /// [`Self::new`] over stored rows (the sound's, Engine B's text), each present (`dim` wide)
    /// or kept absent as `new` keeps it:
    /// the same stored values, without widening rows handed over as halves. A finite half `h`
    /// comes back from `to_half(to_float(h))` as itself (`tests/snapshot_hub_parallel.rs` checks
    /// every half), so it passes `new`'s exactness test and is stored as the same half; an
    /// infinite or NaN half (stored rows are finite, so never in practice; `to_half` saturates an
    /// infinity) is tested and stored exactly as `new` does it.
    ///
    /// When every present row is [`AudioRow::Shared`] in one buffer and no value is infinite or
    /// a NaN, the rows are read from that buffer in place: the same halves a copy would hold.
    pub fn from_audio_rows(rows: &[AudioRow<'_>], scales: &[f32], dim: usize) -> ScaledRows {
        let n = rows.len();
        let present: Vec<bool> = rows.iter().map(|r| r.len() == dim).collect();
        let special = |h: u16| h & 0x7c00 == 0x7c00;
        let exact = |x: f32| half::to_float(half::to_half(x)).to_bits() == x.to_bits();
        let mut finite = true;
        let exact_halves = rows
            .iter()
            .zip(&present)
            .filter(|(_, &p)| p)
            .all(|(r, _)| match r {
                AudioRow::Floats(v) => v.iter().all(|&x| exact(x)),
                _ => r.halves().unwrap_or(&[]).iter().all(|&b| {
                    if special(b) {
                        finite = false;
                        exact(half::to_float(b))
                    } else {
                        true
                    }
                }),
            });
        let shared = if exact_halves && finite {
            let mut buffer: Option<&Arc<Vec<u16>>> = None;
            let mut starts = vec![0usize; n];
            let all = rows.iter().zip(&present).enumerate().all(|(r, (row, &p))| {
                if !p {
                    return true;
                }
                let AudioRow::Shared {
                    buffer: b, start, ..
                } = *row
                else {
                    return false;
                };
                if buffer.is_some_and(|first| !Arc::ptr_eq(first, b)) {
                    return false;
                }
                buffer = Some(b);
                starts[r] = start;
                true
            });
            match buffer {
                Some(b) if all => Some(Values::Shared {
                    buffer: Arc::clone(b),
                    starts,
                }),
                _ => None,
            }
        } else {
            None
        };
        let values = if let Some(values) = shared {
            values
        } else if exact_halves {
            let mut out = vec![0u16; n * dim];
            for (r, row) in rows.iter().enumerate() {
                if !present[r] {
                    continue;
                }
                let slot = &mut out[r * dim..(r + 1) * dim];
                match row {
                    AudioRow::Floats(v) => {
                        for (o, &x) in slot.iter_mut().zip(v.iter()) {
                            *o = half::to_half(x);
                        }
                    }
                    _ => {
                        let h = row.halves().unwrap_or(&[]);
                        for (o, &b) in slot.iter_mut().zip(h.iter()) {
                            *o = if special(b) {
                                half::to_half(half::to_float(b))
                            } else {
                                b
                            };
                        }
                    }
                }
            }
            Values::Halves(out)
        } else {
            let mut out = vec![0f32; n * dim];
            for (r, row) in rows.iter().enumerate() {
                if !present[r] {
                    continue;
                }
                let slot = &mut out[r * dim..(r + 1) * dim];
                match row {
                    AudioRow::Floats(v) => slot.copy_from_slice(v),
                    _ => {
                        let h = row.halves().unwrap_or(&[]);
                        for (o, &b) in slot.iter_mut().zip(h.iter()) {
                            *o = half::to_float(b);
                        }
                    }
                }
            }
            Values::Floats(out)
        };
        let scales = (0..n)
            .map(|r| scales.get(r).copied().unwrap_or(0.0))
            .collect();
        ScaledRows {
            dim,
            present,
            values,
            scales,
        }
    }

    /// Row width.
    pub fn dim(&self) -> usize {
        self.dim
    }

    /// Rows.
    pub fn size(&self) -> usize {
        self.present.len()
    }

    /// Whether row `row` has a vector.
    pub fn present(&self, row: usize) -> bool {
        self.present.get(row).copied().unwrap_or(false)
    }

    /// The scale of row `row`.
    pub fn scale(&self, row: usize) -> f32 {
        self.scales.get(row).copied().unwrap_or(0.0)
    }

    /// Bytes the stored vectors take (two per value when kept as halves).
    pub fn value_bytes(&self) -> usize {
        match &self.values {
            Values::Floats(v) => v.len() * 4,
            Values::Halves(v) => v.len() * 2,
            // Read in place: the rows are the tables'.
            Values::Shared { .. } | Values::SharedFloats { .. } => 0,
        }
    }

    /// Whether the rows are read in place from a shared buffer.
    pub fn shares_rows(&self) -> bool {
        matches!(
            self.values,
            Values::Shared { .. } | Values::SharedFloats { .. }
        )
    }

    /// Row `row`'s stored halves, for half values (`None` for floats).
    fn halves_of(&self, row: usize) -> Option<&[u16]> {
        let dim = self.dim;
        match &self.values {
            Values::Floats(_) | Values::SharedFloats { .. } => None,
            Values::Halves(v) => Some(&v[row * dim..(row + 1) * dim]),
            Values::Shared { buffer, starts } => Some(&buffer[starts[row]..starts[row] + dim]),
        }
    }

    /// Row `row`'s stored floats, for float values (`None` for halves).
    fn floats_of(&self, row: usize) -> Option<&[f32]> {
        let dim = self.dim;
        match &self.values {
            Values::Floats(v) => Some(&v[row * dim..(row + 1) * dim]),
            Values::SharedFloats { buffer, starts } => {
                Some(&buffer[starts[row]..starts[row] + dim])
            }
            Values::Halves(_) | Values::Shared { .. } => None,
        }
    }

    /// The stored (unscaled) floats of row `row` into `out` (`dim` long); zeros for an absent row.
    fn stored_into(&self, row: usize, out: &mut [f32]) {
        match (self.floats_of(row), self.halves_of(row)) {
            (Some(v), _) => out.copy_from_slice(v),
            (_, h) => {
                for (o, &h) in out.iter_mut().zip(h.unwrap_or(&[])) {
                    *o = half::to_float(h);
                }
            }
        }
    }

    /// `get(row, d)`: `vectors[row][d] * scales[row]`, 0 for an absent row (or one out of range).
    pub fn get(&self, row: usize, d: usize) -> f32 {
        if !self.present(row) || d >= self.dim {
            return 0.0;
        }
        let i = row * self.dim + d;
        let v = match &self.values {
            Values::Floats(v) => v[i],
            Values::Halves(v) => half::to_float(v[i]),
            Values::Shared { buffer, starts } => half::to_float(buffer[starts[row] + d]),
            Values::SharedFloats { buffer, starts } => buffer[starts[row] + d],
        };
        v * self.scales[row]
    }

    /// `copyInto(row, out, offset)`: row `row` into `out[offset..offset + dim]`; zeros for an absent
    /// row. Does nothing when `out` is too short.
    pub fn copy_into(&self, row: usize, out: &mut [f32], offset: usize) {
        let Some(slot) = out.get_mut(offset..offset + self.dim) else {
            return;
        };
        if !self.present(row) {
            slot.fill(0.0);
            return;
        }
        self.stored_into(row, slot);
        let scale = self.scales[row];
        for x in slot.iter_mut() {
            *x *= scale;
        }
    }

    /// `row(row)`: a fresh copy of row `row`.
    pub fn row(&self, row: usize) -> Vec<f32> {
        let mut out = vec![0f32; self.dim];
        self.copy_into(row, &mut out, 0);
        out
    }

    /// Row `row` centred into `out` (`dim` long): `(copy[d] − mean[d]) · centred_scale` where
    /// `copy` is what [`Self::copy_into`] writes, the same three roundings per value
    /// (`lj_smart_kernels::centre_halves` / `centre_floats`, vector code with plain twins that
    /// their tests hold bit for bit; the scans of `CentredRows` read every row this way).
    pub fn centre_into(&self, row: usize, mean: &[f32], centred_scale: f32, out: &mut [f32]) {
        let dim = self.dim;
        if out.len() != dim || mean.len() != dim {
            return;
        }
        if !self.present(row) {
            // `copy_into` writes zeros without scaling them.
            for d in 0..dim {
                out[d] = (0f32 - mean[d]) * centred_scale;
            }
            return;
        }
        let scale = self.scales[row];
        match (self.floats_of(row), self.halves_of(row)) {
            (Some(v), _) => lj_smart_kernels::centre_floats(v, scale, mean, centred_scale, out),
            (_, h) => {
                lj_smart_kernels::centre_halves(h.unwrap_or(&[]), scale, mean, centred_scale, out)
            }
        }
    }

    /// The stored floats of `row` (zeros when absent), for reads that apply the scale themselves.
    fn values_of(&self, row: usize, scratch: &mut [f32]) {
        if self.present(row) {
            self.stored_into(row, scratch);
        } else {
            scratch.fill(0.0);
        }
    }

    /// `dot(row, query, offset)`: `Σ (v[d] · scale) · query[offset + d]`, `d` ascending. 0 when the
    /// query is too short.
    pub fn dot(&self, row: usize, query: &[f32], offset: usize) -> f32 {
        let Some(q) = query.get(offset..offset + self.dim) else {
            return 0.0;
        };
        let mut v = vec![0f32; self.dim];
        self.values_of(row, &mut v);
        let scale = self.scale(row);
        let mut dot = 0f32;
        for d in 0..self.dim {
            dot += v[d] * scale * q[d];
        }
        dot
    }

    /// `dots(query, offset, rows, count, out)`: [`ScaledRows::dot`] for the first `count` of `rows`,
    /// into `out[rows[i]]`, four rows side by side (the same floats). Does nothing when a row, the
    /// query or `out` is out of range.
    pub fn dots(
        &self,
        query: &[f32],
        offset: usize,
        rows: &[usize],
        count: usize,
        out: &mut [f32],
    ) {
        let dim = self.dim;
        if count > rows.len()
            || query.len() < offset + dim
            || rows[..count]
                .iter()
                .any(|&r| r >= out.len() || r >= self.size())
        {
            return;
        }
        let q = &query[offset..offset + dim];
        let mut v0 = vec![0f32; dim];
        let mut v1 = vec![0f32; dim];
        let mut v2 = vec![0f32; dim];
        let mut v3 = vec![0f32; dim];
        let mut index = 0;
        while index + 4 <= count {
            let (row0, row1, row2, row3) = (
                rows[index],
                rows[index + 1],
                rows[index + 2],
                rows[index + 3],
            );
            self.values_of(row0, &mut v0);
            self.values_of(row1, &mut v1);
            self.values_of(row2, &mut v2);
            self.values_of(row3, &mut v3);
            let (s0, s1, s2, s3) = (
                self.scales[row0],
                self.scales[row1],
                self.scales[row2],
                self.scales[row3],
            );
            let mut dot0 = 0f32;
            let mut dot1 = 0f32;
            let mut dot2 = 0f32;
            let mut dot3 = 0f32;
            for d in 0..dim {
                let qd = q[d];
                dot0 += v0[d] * s0 * qd;
                dot1 += v1[d] * s1 * qd;
                dot2 += v2[d] * s2 * qd;
                dot3 += v3[d] * s3 * qd;
            }
            out[row0] = dot0;
            out[row1] = dot1;
            out[row2] = dot2;
            out[row3] = dot3;
            index += 4;
        }
        while index < count {
            out[rows[index]] = self.dot(rows[index], query, offset);
            index += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_lent_by_a_table_read_as_the_copied_rows_without_a_copy() {
        let dim = 6;
        // Some values that are not halves, so a copy keeps floats.
        let buffer: Arc<Vec<f32>> =
            Arc::new((0..dim * 5).map(|i| (i as f32 * 0.37).sin()).collect());
        let row = |r: usize| Some(&buffer[r * dim..(r + 1) * dim]);
        let vectors = vec![row(3), None, row(0), row(4)];
        let scales = [0.5, 0.0, 2.0, 1.25];
        let copied = ScaledRows::new(&vectors, &scales, dim);
        let lent = ScaledRows::new_in(&vectors, &scales, dim, Some(&buffer));
        assert!(lent.shares_rows() && !copied.shares_rows());
        assert_eq!(lent.value_bytes(), 0);
        assert_eq!(copied.value_bytes(), 4 * dim * 4);
        let mean: Vec<f32> = (0..dim).map(|d| d as f32 * 0.01).collect();
        let query: Vec<f32> = (0..dim).map(|d| 1.0 - d as f32 * 0.1).collect();
        for r in 0..vectors.len() {
            for d in 0..dim {
                assert_eq!(lent.get(r, d).to_bits(), copied.get(r, d).to_bits());
            }
            let (a, b) = (lent.row(r), copied.row(r));
            assert_eq!(a, b);
            let (mut a, mut b) = (vec![0f32; dim], vec![0f32; dim]);
            lent.centre_into(r, &mean, 0.7, &mut a);
            copied.centre_into(r, &mean, 0.7, &mut b);
            assert_eq!(a, b);
            assert_eq!(
                lent.dot(r, &query, 0).to_bits(),
                copied.dot(r, &query, 0).to_bits()
            );
        }
        // A row from elsewhere: the rows are copied as `new` does.
        let other = vec![0.25f32; dim];
        let mixed = vec![row(1), Some(&other[..])];
        assert!(!ScaledRows::new_in(&mixed, &[1.0, 1.0], dim, Some(&buffer)).shares_rows());
        // A slice that does not start on a row: copied as well.
        let off = vec![Some(&buffer[1..1 + dim])];
        assert!(!ScaledRows::new_in(&off, &[1.0], dim, Some(&buffer)).shares_rows());
    }
}
