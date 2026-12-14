// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The order a pass takes the library in (the phone's `analysisOrder`, AnalysisOrder.kt): spread
//! over the library rather than by title or folder, so what is analysed is representative long
//! before a large library is done. Fixed per track id, so a pass taken up again walks the same
//! order and passes what is done at no cost.

/// Changing this reshuffles every library's analysis order once; there is no reason to.
const SALT: &str = "latentjam-analysis-order-v1\u{0}";
const FNV_OFFSET_BASIS: u64 = 0xCBF2_9CE4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01B3;

/// FNV-1a over the salted id, then a 64-bit finaliser (ids that differ only in their last
/// characters would otherwise sort close together).
pub fn rank(id: &str) -> u64 {
    let mut hash = FNV_OFFSET_BASIS;
    for &b in SALT.as_bytes().iter().chain(id.as_bytes()) {
        hash = (hash ^ u64::from(b)).wrapping_mul(FNV_PRIME);
    }
    hash = (hash ^ (hash >> 33)).wrapping_mul(0xFF51_AFD7_ED55_8CCD);
    hash = (hash ^ (hash >> 33)).wrapping_mul(0xC4CE_B9FE_1A85_EC53);
    hash ^ (hash >> 33)
}

/// `tracks` in analysis order: by [`rank`], then by id.
pub fn analysis_order<T>(tracks: &mut [T], id: impl Fn(&T) -> &str) {
    tracks.sort_by(|a, b| rank(id(a)).cmp(&rank(id(b))).then_with(|| id(a).cmp(id(b))));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_order_is_fixed_and_spread() {
        let mut ids: Vec<String> = (0..200)
            .map(|i| format!("/music/album/{i:03}.flac"))
            .collect();
        analysis_order(&mut ids, |s| s.as_str());
        let mut again = ids.clone();
        again.reverse();
        analysis_order(&mut again, |s| s.as_str());
        assert_eq!(ids, again);
        // Neighbours by name do not stay neighbours: the first ten come from all over.
        let first: Vec<usize> = ids[..10]
            .iter()
            .map(|s| s[13..16].parse().unwrap())
            .collect();
        let spread = first.iter().max().unwrap() - first.iter().min().unwrap();
        assert!(spread > 100, "{first:?}");
    }
}
