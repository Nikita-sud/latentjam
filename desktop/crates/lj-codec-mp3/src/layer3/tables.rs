// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Layer III scalefactor band boundaries (11172-3 Table B.8, 13818-3 Table B.2 and the
//! MPEG-2.5 extension) and the small fixed tables of the scalefactor syntax.

use crate::header::{FrameHeader, Version};

/// Band edges in spectral lines: 23 long-block edges (22 bands) and 14 short-block edges
/// (13 bands, per window).
pub(crate) struct Bands {
    pub long: [u16; 23],
    pub short: [u16; 14],
}

#[rustfmt::skip]
const BANDS: [Bands; 9] = [
    // MPEG-1 44.1 kHz
    Bands {
        long: [0, 4, 8, 12, 16, 20, 24, 30, 36, 44, 52, 62, 74, 90, 110, 134, 162, 196, 238, 288, 342, 418, 576],
        short: [0, 4, 8, 12, 16, 22, 30, 40, 52, 66, 84, 106, 136, 192],
    },
    // MPEG-1 48 kHz
    Bands {
        long: [0, 4, 8, 12, 16, 20, 24, 30, 36, 42, 50, 60, 72, 88, 106, 128, 156, 190, 230, 276, 330, 384, 576],
        short: [0, 4, 8, 12, 16, 22, 28, 38, 50, 64, 80, 100, 126, 192],
    },
    // MPEG-1 32 kHz
    Bands {
        long: [0, 4, 8, 12, 16, 20, 24, 30, 36, 44, 54, 66, 82, 102, 126, 156, 194, 240, 296, 364, 448, 550, 576],
        short: [0, 4, 8, 12, 16, 22, 30, 42, 58, 78, 104, 138, 180, 192],
    },
    // MPEG-2 22.05 kHz
    Bands {
        long: [0, 6, 12, 18, 24, 30, 36, 44, 54, 66, 80, 96, 116, 140, 168, 200, 238, 284, 336, 396, 464, 522, 576],
        short: [0, 4, 8, 12, 18, 24, 32, 42, 56, 74, 100, 132, 174, 192],
    },
    // MPEG-2 24 kHz
    Bands {
        long: [0, 6, 12, 18, 24, 30, 36, 44, 54, 66, 80, 96, 114, 136, 162, 194, 232, 278, 332, 394, 464, 540, 576],
        short: [0, 4, 8, 12, 18, 26, 36, 48, 62, 80, 104, 136, 180, 192],
    },
    // MPEG-2 16 kHz
    Bands {
        long: [0, 6, 12, 18, 24, 30, 36, 44, 54, 66, 80, 96, 116, 140, 168, 200, 238, 284, 336, 396, 464, 522, 576],
        short: [0, 4, 8, 12, 18, 26, 36, 48, 62, 80, 104, 134, 174, 192],
    },
    // MPEG-2.5 11.025 kHz
    Bands {
        long: [0, 6, 12, 18, 24, 30, 36, 44, 54, 66, 80, 96, 116, 140, 168, 200, 238, 284, 336, 396, 464, 522, 576],
        short: [0, 4, 8, 12, 18, 26, 36, 48, 62, 80, 104, 134, 174, 192],
    },
    // MPEG-2.5 12 kHz
    Bands {
        long: [0, 6, 12, 18, 24, 30, 36, 44, 54, 66, 80, 96, 116, 140, 168, 200, 238, 284, 336, 396, 464, 522, 576],
        short: [0, 4, 8, 12, 18, 26, 36, 48, 62, 80, 104, 134, 174, 192],
    },
    // MPEG-2.5 8 kHz
    Bands {
        long: [0, 12, 24, 36, 48, 60, 72, 88, 108, 132, 160, 192, 232, 280, 336, 400, 476, 566, 568, 570, 572, 574, 576],
        short: [0, 8, 16, 24, 36, 52, 72, 96, 124, 160, 162, 164, 166, 192],
    },
];

pub(crate) fn bands(h: &FrameHeader) -> &'static Bands {
    let v = match h.version {
        Version::Mpeg1 => 0,
        Version::Mpeg2 => 3,
        Version::Mpeg25 => 6,
    };
    &BANDS[v + h.sample_rate_index as usize]
}

/// Added to long-block scalefactors when `preflag` is set.
pub(crate) const PRETAB: [u8; 22] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 3, 3, 3, 2, 0,
];

/// MPEG-1 `scalefac_compress` to (slen1, slen2).
pub(crate) const SLEN: [(u8, u8); 16] = [
    (0, 0),
    (0, 1),
    (0, 2),
    (0, 3),
    (3, 0),
    (1, 1),
    (1, 2),
    (1, 3),
    (2, 1),
    (2, 2),
    (2, 3),
    (3, 1),
    (3, 2),
    (3, 3),
    (4, 2),
    (4, 3),
];

/// MPEG-2 scalefactor counts per group (13818-3 Table B.1 "nr_of_sfb"), by the partition the
/// `scalefac_compress` value selects, then long / short / mixed blocks. Short and mixed counts
/// are in scalefactors (bands times three windows).
pub(crate) const NR_OF_SFB: [[[u8; 4]; 3]; 6] = [
    [[6, 5, 5, 5], [9, 9, 9, 9], [6, 9, 9, 9]],
    [[6, 5, 7, 3], [9, 9, 12, 6], [6, 9, 12, 6]],
    [[11, 10, 0, 0], [18, 18, 0, 0], [15, 18, 0, 0]],
    [[7, 7, 7, 0], [12, 12, 12, 0], [6, 15, 12, 0]],
    [[6, 6, 6, 3], [12, 9, 9, 6], [6, 12, 9, 6]],
    [[8, 8, 5, 0], [15, 12, 9, 0], [6, 18, 9, 0]],
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn band_tables_are_sane() {
        for b in &BANDS {
            assert_eq!(b.long[0], 0);
            assert_eq!(b.long[22], 576);
            assert_eq!(b.short[0], 0);
            assert_eq!(b.short[13], 192);
            assert!(b.long.windows(2).all(|w| w[0] < w[1]));
            assert!(b.short.windows(2).all(|w| w[0] < w[1]));
            // Even widths: Huffman pairs never straddle a band edge.
            assert!(b.long.iter().all(|&e| e % 2 == 0));
            assert!(b.short.iter().all(|&e| e % 2 == 0));
        }
        // Every MPEG-2 partition covers exactly the bands that carry scalefactors: 21 long
        // bands, 12 short bands times three windows, and mixed = 6 long + 9 short times three.
        for p in &NR_OF_SFB {
            assert_eq!(p[0].iter().map(|&n| n as u32).sum::<u32>(), 21);
            assert_eq!(p[1].iter().map(|&n| n as u32).sum::<u32>(), 36);
            assert_eq!(p[2].iter().map(|&n| n as u32).sum::<u32>(), 33);
        }
        assert_eq!(PRETAB.iter().map(|&n| n as u32).sum::<u32>(), 19);
    }
}
