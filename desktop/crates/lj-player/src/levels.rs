// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The output levels as the saved file holds them ([`crate::PlayerState::output_levels`]), read for
//! a backup.

use lj_playback::preamp_routes::EqualizerPreampRoutes;

/// The levels set by hand, as a backup carries them (`exportOutputLevels`); `None`: there is none.
pub fn for_backup(stored: Option<&str>) -> Option<String> {
    let table = EqualizerPreampRoutes::decode_checked(stored);
    Some(EqualizerPreampRoutes::encode_portable(
        &table.levels,
        &table.inherited,
    ))
    .filter(|text| !text.is_empty())
}

/// Whether the levels of `backup` are folded into `stored`: folding them in again changes nothing.
pub fn holds(stored: Option<&str>, backup: &str) -> bool {
    let table = EqualizerPreampRoutes::decode_checked(stored);
    let restored = EqualizerPreampRoutes::decode_portable(Some(backup));
    let (levels, inherited) =
        EqualizerPreampRoutes::merged_lowest(&table.levels, &table.inherited, &restored);
    levels == table.levels && inherited == table.inherited
}
