// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Snapshot-local representation of the listener's marked ("keep together") playlist
//! memberships: port of `smart/chain/CompanionMembership.kt`, with the two `ChainConfig`
//! constants it reads.
//!
//! Group count is unbounded by a machine word, empty, one-row and duplicate groups collapse, and
//! the groups are put in a canonical order (lexicographic over their sorted rows, then by size), so
//! the order the listener arranged playlists in never changes a queue.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use lj_history::types::TrackId;

use super::kt;

/// `ChainConfig.COMPANION_SPECIFICITY_FLOOR` (`SmartChain.kt`).
pub const COMPANION_SPECIFICITY_FLOOR: f32 = 0.25;
/// `ChainConfig.COMPANION_NESTING_CONTAINMENT` (`SmartChain.kt`).
pub const COMPANION_NESTING_CONTAINMENT: f32 = 0.9;

/// `CompanionMembership`. Rows outside the snapshot read as members of no group.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompanionMembership {
    groups_by_row: Vec<Vec<i32>>,
    rows_by_group: Vec<Vec<i32>>,
}

impl CompanionMembership {
    /// `CompanionMembership.build(rowIds, groups)`: each group is a set of ids (duplicates within
    /// one collapse); a row id seen twice maps to its first row.
    pub fn build(row_ids: &[TrackId], groups: &[Vec<TrackId>]) -> Self {
        let mut row_by_id: HashMap<&TrackId, i32> = HashMap::with_capacity(row_ids.len());
        for (row, id) in row_ids.iter().enumerate() {
            row_by_id.entry(id).or_insert(row as i32);
        }
        let mut normalized: Vec<Vec<i32>> = Vec::new();
        let mut seen: HashSet<Vec<i32>> = HashSet::new();
        for group in groups {
            let mut distinct = HashSet::new();
            let mut rows: Vec<i32> = group
                .iter()
                .filter_map(|id| row_by_id.get(id).copied())
                .filter(|r| distinct.insert(*r))
                .collect();
            rows.sort_unstable();
            // Zero- and one-row groups cannot relate two tracks in this snapshot.
            if rows.len() >= 2 && seen.insert(rows.clone()) {
                normalized.push(rows);
            }
        }
        // Playlist drag order is presentation, not recommendation policy.
        normalized.sort_by(|left, right| compare_groups(left, right));
        let mut by_row: Vec<Vec<i32>> = vec![Vec::new(); row_ids.len()];
        for (group, rows) in normalized.iter().enumerate() {
            for &row in rows {
                by_row[row as usize].push(group as i32);
            }
        }
        CompanionMembership {
            groups_by_row: by_row,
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

    /// `groupsOf`: the row's groups, ascending.
    pub fn groups_of(&self, row: usize) -> &[i32] {
        self.groups_by_row.get(row).map_or(&[], Vec::as_slice)
    }

    /// `rowsOf`: the group's rows, ascending.
    pub fn rows_of(&self, group: usize) -> &[i32] {
        self.rows_by_group.get(group).map_or(&[], Vec::as_slice)
    }

    fn rows(&self, group: i32) -> &[i32] {
        usize::try_from(group).map_or(&[], |g| self.rows_of(g))
    }

    /// `quotaGroupsOf`: the groups quota rotation and pool injection may act for on behalf of
    /// [row]: its groups minus every (near-)superset of another, smaller group it is also in.
    pub fn quota_groups_of(&self, row: usize) -> Vec<i32> {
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

    /// True when the strictly smaller [inner] sits (almost) entirely inside [outer].
    fn absorbs_quota_of(&self, inner: i32, outer: i32) -> bool {
        let inner_rows = self.rows(inner);
        let outer_rows = self.rows(outer);
        if inner_rows.len() >= outer_rows.len() {
            return false;
        }
        let (mut left, mut right, mut shared) = (0usize, 0usize, 0usize);
        while left < inner_rows.len() && right < outer_rows.len() {
            match inner_rows[left].cmp(&outer_rows[right]) {
                Ordering::Less => left += 1,
                Ordering::Greater => right += 1,
                Ordering::Equal => {
                    shared += 1;
                    left += 1;
                    right += 1;
                }
            }
        }
        shared as f32 / inner_rows.len() as f32 >= COMPANION_NESTING_CONTAINMENT
    }

    /// `sharesGroup`.
    pub fn shares_group(&self, row_a: usize, row_b: usize) -> bool {
        self.first_shared_group(row_a, row_b) >= 0
    }

    /// `contains`: whether [row] is a member of [group].
    pub fn contains(&self, group: i32, row: usize) -> bool {
        self.groups_of(row).binary_search(&group).is_ok()
    }

    /// `specificity`: `1 - size/librarySize`, floored at [COMPANION_SPECIFICITY_FLOOR].
    pub fn specificity(&self, group: usize) -> f32 {
        if self.population_size() == 0 {
            return 0.0;
        }
        kt::coerce_in_f32(
            1.0 - self.rows_of(group).len() as f32 / self.population_size() as f32,
            COMPANION_SPECIFICITY_FLOOR,
            1.0,
        )
    }

    /// `weight`: the specificity of the smallest group shared by two rows.
    pub fn weight(&self, row_a: usize, row_b: usize) -> f32 {
        let left = self.groups_of(row_a);
        let right = self.groups_of(row_b);
        let (mut li, mut ri) = (0usize, 0usize);
        let mut smallest = usize::MAX;
        while li < left.len() && ri < right.len() {
            match left[li].cmp(&right[ri]) {
                Ordering::Less => li += 1,
                Ordering::Greater => ri += 1,
                Ordering::Equal => {
                    smallest = smallest.min(self.rows(left[li]).len());
                    li += 1;
                    ri += 1;
                }
            }
        }
        if smallest == usize::MAX || self.population_size() == 0 {
            return 0.0;
        }
        kt::coerce_in_f32(
            1.0 - smallest as f32 / self.population_size() as f32,
            COMPANION_SPECIFICITY_FLOOR,
            1.0,
        )
    }

    fn first_shared_group(&self, row_a: usize, row_b: usize) -> i32 {
        let left = self.groups_of(row_a);
        let right = self.groups_of(row_b);
        let (mut li, mut ri) = (0usize, 0usize);
        while li < left.len() && ri < right.len() {
            match left[li].cmp(&right[ri]) {
                Ordering::Less => li += 1,
                Ordering::Greater => ri += 1,
                Ordering::Equal => return left[li],
            }
        }
        -1
    }
}

/// The canonical group order: element by element, then the shorter first.
fn compare_groups(left: &[i32], right: &[i32]) -> Ordering {
    for i in 0..left.len().min(right.len()) {
        let c = left[i].cmp(&right[i]);
        if c != Ordering::Equal {
            return c;
        }
    }
    left.len().cmp(&right.len())
}
