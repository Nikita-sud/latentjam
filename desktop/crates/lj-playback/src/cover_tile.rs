// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `CoverTile.kt`: the cover the system shows for a track that has none (media controls,
//! lock screen, a car), drawn as the app draws its own placeholder: one quiet tile in the theme's
//! colours under LatentJam's waveform mark, the same for every track, so a coverless track looks
//! the same in the app and everywhere else.
//!
//! The colours are the app theme's surfaceVariant and onSurfaceVariant at 45 %.

/// The tile's background and its mark, as ARGB (Kotlin `Int`, so the alpha byte is the sign).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CoverTileColors {
    pub background_argb: i32,
    pub mark_argb: i32,
}

pub fn cover_tile_colors(dark: bool) -> CoverTileColors {
    if dark {
        CoverTileColors {
            background_argb: 0xFF2A2A2Au32 as i32,
            mark_argb: 0x739A9A9A,
        }
    } else {
        CoverTileColors {
            background_argb: 0xFFE3E3E8u32 as i32,
            mark_argb: 0x732E2E2E,
        }
    }
}

/// Five rounded bars, tallest in the middle: heights as shares of the tile.
pub const COVER_TILE_WAVE_HEIGHTS: [f32; 5] = [0.20, 0.40, 0.62, 0.40, 0.20];

/// The bars' spacing as a share of the tile.
pub const COVER_TILE_WAVE_SPACING: f32 = 0.13;

/// The bars' stroke as a share of the tile.
pub const COVER_TILE_WAVE_STROKE: f32 = 0.055;
