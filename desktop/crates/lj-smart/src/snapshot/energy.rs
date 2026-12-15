// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Library energy (LibraryEnergy.kt): the semantic head's energy score (high minus low, see
//! `lj_analysis::semantic::energy`) as a percentile of the rows the chain walks.

use std::collections::HashMap;

use lj_history::kotlin::cmp_utf16;

use super::build::SmartTrack;
use crate::kt::compare_f32;

/// `libraryEnergyRanks(scores)`: each finite score's rank over `max(count − 1, 1)`, in `[0, 1]`;
/// equal scores are ordered by id (UTF-16 order), non-finite scores are left out. The input is a
/// list of distinct ids (a later duplicate replaces an earlier one, as `toMap()` does).
pub fn library_energy_ranks(scores: &[(&str, f32)]) -> HashMap<String, f32> {
    let mut unique: HashMap<&str, f32> = HashMap::with_capacity(scores.len());
    for &(id, score) in scores {
        unique.insert(id, score);
    }
    let mut ordered: Vec<(&str, f32)> = unique.into_iter().filter(|(_, s)| s.is_finite()).collect();
    // Ids are distinct, so (score, id) is a total order and the result does not depend on the map.
    ordered.sort_by(|a, b| compare_f32(a.1, b.1).then_with(|| cmp_utf16(a.0, b.0)));
    let last = (ordered.len() as i64 - 1).max(1) as f32;
    ordered
        .into_iter()
        .enumerate()
        .map(|(rank, (id, _))| (id.to_string(), rank as f32 / last))
        .collect()
}

/// `applyLibraryEnergy(rows, semantics, stored)`: each row's percentile among the rows `semantics`
/// (scores computed this process) or else `stored` (the persisted energy pass) cover. A row that
/// already carries energy keeps it; a row with neither keeps NaN.
pub fn apply_library_energy(
    rows: &mut [SmartTrack<'_>],
    semantics: &HashMap<String, f32>,
    stored: &HashMap<String, f32>,
) {
    let scores: Vec<(&str, f32)> = rows
        .iter()
        .filter_map(|row| {
            semantics
                .get(row.id)
                .or_else(|| stored.get(row.id))
                .map(|&s| (row.id, s))
        })
        .collect();
    let ranks = library_energy_ranks(&scores);
    if ranks.is_empty() {
        return;
    }
    for row in rows.iter_mut() {
        if row.energy.is_nan() {
            if let Some(&rank) = ranks.get(row.id) {
                row.energy = rank;
            }
        }
    }
}
