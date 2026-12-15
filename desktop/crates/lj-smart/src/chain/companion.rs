// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `CompanionMembership.kt`: the listener's marked playlists ("Keep together in SMART") as rows of
//! one snapshot. Ported here because `JourneySequencer` weighs neighbours with it.

use std::collections::{HashMap, HashSet};

use crate::kt::coerce_in_f32;

use super::chain_config::{COMPANION_NESTING_CONTAINMENT, COMPANION_SPECIFICITY_FLOOR};
use super::space::CompanionWeights;
use crate::kt::compare_int_lists;

/// `CompanionMembership`: each row's groups (ascending) and each group's rows (ascending).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompanionMembership {
    groups_by_row: Vec<Vec<usize>>,
    rows_by_group: Vec<Vec<usize>>,
}

impl CompanionMembership {
    /// `CompanionMembership.build(rowIds, groups)`: groups mapped to rows (unknown ids dropped,
    /// rows distinct and sorted), groups under two rows and repeated groups dropped, and the rest
    /// sorted (element-wise, then by length) so the playlists' order does not matter.
    ///
    /// `groups` are Kotlin `Set<TrackId>`s: their iteration order does not reach the result,
    /// because the rows are sorted.
    pub fn build<S: AsRef<str>, G: AsRef<str>>(
        row_ids: &[S],
        groups: &[Vec<G>],
    ) -> CompanionMembership {
        if groups.is_empty() {
            // No playlist marked: what the loop below gives for no groups, without hashing
            // every row's id.
            return CompanionMembership {
                groups_by_row: vec![Vec::new(); row_ids.len()],
                rows_by_group: Vec::new(),
            };
        }
        let mut row_by_id: HashMap<&str, usize> = HashMap::with_capacity(row_ids.len());
        for (row, id) in row_ids.iter().enumerate() {
            row_by_id.entry(id.as_ref()).or_insert(row);
        }
        let mut normalized: Vec<Vec<usize>> = Vec::new();
        let mut seen: HashSet<Vec<usize>> = HashSet::new();
        for group in groups {
            let mut rows: Vec<usize> = group
                .iter()
                .filter_map(|id| row_by_id.get(id.as_ref()).copied())
                .collect();
            rows.sort_unstable();
            rows.dedup();
            if rows.len() >= 2 && seen.insert(rows.clone()) {
                normalized.push(rows);
            }
        }
        normalized.sort_by(|l, r| compare_int_lists(l, r));
        let mut groups_by_row = vec![Vec::new(); row_ids.len()];
        for (group, rows) in normalized.iter().enumerate() {
            for &row in rows {
                groups_by_row[row].push(group);
            }
        }
        CompanionMembership {
            groups_by_row,
            rows_by_group: normalized,
        }
    }

    /// `groupCount`.
    pub fn group_count(&self) -> usize {
        self.rows_by_group.len()
    }

    /// `populationSize`.
    pub fn population_size(&self) -> usize {
        self.groups_by_row.len()
    }

    /// `groupsOf(row)`.
    pub fn groups_of(&self, row: usize) -> &[usize] {
        self.groups_by_row.get(row).map_or(&[], Vec::as_slice)
    }

    /// `rowsOf(group)`.
    pub fn rows_of(&self, group: usize) -> &[usize] {
        self.rows_by_group.get(group).map_or(&[], Vec::as_slice)
    }

    /// `quotaGroupsOf(row)`: the row's groups minus those another of its groups is nested in.
    pub fn quota_groups_of(&self, row: usize) -> Vec<usize> {
        let groups = self.groups_of(row);
        if groups.len() <= 1 {
            return groups.to_vec();
        }
        groups
            .iter()
            .copied()
            .filter(|&outer| {
                !groups
                    .iter()
                    .any(|&inner| inner != outer && self.absorbs_quota_of(inner, outer))
            })
            .collect()
    }

    fn absorbs_quota_of(&self, inner: usize, outer: usize) -> bool {
        let inner_rows = self.rows_of(inner);
        let outer_rows = self.rows_of(outer);
        if inner_rows.len() >= outer_rows.len() {
            return false;
        }
        let shared = shared_count(inner_rows, outer_rows);
        shared as f32 / inner_rows.len() as f32 >= COMPANION_NESTING_CONTAINMENT
    }

    /// `sharesGroup(rowA, rowB)`.
    pub fn shares_group(&self, row_a: usize, row_b: usize) -> bool {
        self.first_shared_group(row_a, row_b).is_some()
    }

    /// `contains(group, row)`.
    pub fn contains(&self, group: usize, row: usize) -> bool {
        self.groups_of(row).binary_search(&group).is_ok()
    }

    /// `specificity(group)`: `1 - size/population`, within `[floor, 1]`.
    pub fn specificity(&self, group: usize) -> f32 {
        if self.population_size() == 0 {
            return 0.0;
        }
        let size = self.rows_of(group).len() as f32;
        coerce_in_f32(
            1.0 - size / self.population_size() as f32,
            COMPANION_SPECIFICITY_FLOOR,
            1.0,
        )
    }

    /// `weight(rowA, rowB)`: the specificity of the smallest group both rows are in, 0 for none.
    pub fn weight(&self, row_a: usize, row_b: usize) -> f32 {
        let left = self.groups_of(row_a);
        let right = self.groups_of(row_b);
        let (mut l, mut r) = (0, 0);
        let mut smallest: Option<usize> = None;
        while l < left.len() && r < right.len() {
            if left[l] < right[r] {
                l += 1;
            } else if left[l] > right[r] {
                r += 1;
            } else {
                let size = self.rows_of(left[l]).len();
                smallest = Some(smallest.map_or(size, |s| s.min(size)));
                l += 1;
                r += 1;
            }
        }
        match smallest {
            Some(size) if self.population_size() != 0 => coerce_in_f32(
                1.0 - size as f32 / self.population_size() as f32,
                COMPANION_SPECIFICITY_FLOOR,
                1.0,
            ),
            _ => 0.0,
        }
    }

    fn first_shared_group(&self, row_a: usize, row_b: usize) -> Option<usize> {
        let left = self.groups_of(row_a);
        let right = self.groups_of(row_b);
        let (mut l, mut r) = (0, 0);
        while l < left.len() && r < right.len() {
            if left[l] < right[r] {
                l += 1;
            } else if left[l] > right[r] {
                r += 1;
            } else {
                return Some(left[l]);
            }
        }
        None
    }
}

fn shared_count(a: &[usize], b: &[usize]) -> usize {
    let (mut l, mut r, mut shared) = (0, 0, 0);
    while l < a.len() && r < b.len() {
        if a[l] < b[r] {
            l += 1;
        } else if a[l] > b[r] {
            r += 1;
        } else {
            shared += 1;
            l += 1;
            r += 1;
        }
    }
    shared
}

impl CompanionWeights for CompanionMembership {
    fn shares_group(&self, row_a: usize, row_b: usize) -> bool {
        CompanionMembership::shares_group(self, row_a, row_b)
    }

    fn weight(&self, row_a: usize, row_b: usize) -> f32 {
        CompanionMembership::weight(self, row_a, row_b)
    }
}
