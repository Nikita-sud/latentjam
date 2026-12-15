// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The rank half of `LibraryEnergy.kt` (`libraryEnergyRanks`, and `applyLibraryEnergy` over
//! plain (id, energy) rows). `energyScore()` reads `TrackSemantics`, which is ported with the
//! semantic head; callers pass the scores. Written here as the minimum the golden check needs;
//! should merge with the snapshot port's copy later.

use super::kt::java_float_compare;
use lj_history::kotlin::cmp_utf16;

/// `libraryEnergyRanks(scores)`: each finite score's percentile in `[0, 1]`, ordered by score and
/// then by track id (UTF-16 order), `rank / max(count - 1, 1)`. Non-finite scores are left out.
/// The result is in rank order (lowest first).
pub fn library_energy_ranks<S: AsRef<str>>(scores: &[(S, f32)]) -> Vec<(String, f32)> {
    let mut ordered: Vec<(&str, f32)> = scores
        .iter()
        .filter(|(_, v)| v.is_finite())
        .map(|(k, v)| (k.as_ref(), *v))
        .collect();
    ordered.sort_by(|a, b| java_float_compare(a.1, b.1).then_with(|| cmp_utf16(a.0, b.0)));
    let last = (ordered.len() as i32 - 1).max(1);
    ordered
        .iter()
        .enumerate()
        .map(|(rank, (id, _))| (id.to_string(), rank as f32 / last as f32))
        .collect()
}

/// `applyLibraryEnergy(rows, semantics, stored)` over `(id, energy, score)` rows, where `score`
/// is the row's `energyScore` from semantics or the stored pass (`None` for neither): a row that
/// already carries energy (not NaN) keeps it, a row with a rank takes it, others keep their
/// energy. Returns the energies in row order.
pub fn apply_library_energy<S: AsRef<str>>(rows: &[(S, f32, Option<f32>)]) -> Vec<f32> {
    // `mapNotNull { ... }.toMap()`: a repeated id keeps its last score.
    let mut scores: Vec<(&str, f32)> = Vec::new();
    let mut at: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for (id, _, score) in rows {
        if let Some(score) = score {
            match at.get(id.as_ref()) {
                Some(&i) => scores[i].1 = *score,
                None => {
                    at.insert(id.as_ref(), scores.len());
                    scores.push((id.as_ref(), *score));
                }
            }
        }
    }
    let ranks: std::collections::HashMap<String, f32> =
        library_energy_ranks(&scores).into_iter().collect();
    rows.iter()
        .map(|(id, energy, _)| {
            if !energy.is_nan() {
                *energy
            } else {
                ranks.get(id.as_ref()).copied().unwrap_or(*energy)
            }
        })
        .collect()
}
