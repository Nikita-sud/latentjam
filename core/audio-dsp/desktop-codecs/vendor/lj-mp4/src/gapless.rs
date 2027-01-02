// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Gapless information: iTunes' `iTunSMPB` tag (`udta/meta/ilst/----`) and the edit list
//! (`edts/elst`).

use crate::boxes::{children, find, Bytes};

/// The fields of an `iTunSMPB` tag: " 00000000 DDDDDDDD PPPPPPPP CCCCCCCCCCCCCCCC ...", hex.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ITunSmpb {
    /// Encoder delay (priming samples) at the start.
    pub delay: u32,
    /// Padding samples at the end.
    pub padding: u32,
    /// Samples the encoder was given; 0 when not written.
    pub original_samples: u64,
}

/// One edit list entry, times as stored: `segment_duration` in the movie timescale,
/// `media_time` in the track's timescale (-1 is an empty edit).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Edit {
    pub segment_duration: u64,
    pub media_time: i64,
    /// 16.16 fixed point; 0x10000 is normal speed.
    pub rate: i32,
}

/// Where [`Gapless`] came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GaplessSource {
    ITunSmpb,
    EditList,
}

/// Samples to drop at the start and at the end of the decoded track, in the track's timescale
/// (which is the sample rate for audio written by every common muxer).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Gapless {
    pub start_trim: u64,
    pub end_trim: u64,
    pub source: GaplessSource,
}

pub(crate) fn parse_smpb(text: &[u8]) -> Option<ITunSmpb> {
    let s = std::str::from_utf8(text).ok()?;
    let mut f = s.split_ascii_whitespace();
    let _zero = f.next()?;
    let delay = u32::from_str_radix(f.next()?, 16).ok()?;
    let padding = u32::from_str_radix(f.next()?, 16).ok()?;
    let original_samples = f
        .next()
        .and_then(|v| u64::from_str_radix(v, 16).ok())
        .unwrap_or(0);
    Some(ITunSmpb {
        delay,
        padding,
        original_samples,
    })
}

/// Sample rates sound is made at. A track with one of these for its timescale counts samples.
const RATES: [u32; 15] = [
    7350, 8000, 11_025, 12_000, 16_000, 22_050, 24_000, 32_000, 44_100, 48_000, 64_000, 88_200,
    96_000, 176_400, 192_000,
];

/// The tag's counts, which are of samples, in the track's timescale where that is another unit
/// (1/90000 s, say). Where the timescale is a sample rate they stand: the rate the file names may
/// be half of it or twice (HE-AAC).
pub(crate) fn in_timescale(s: ITunSmpb, sample_rate: f64, track_scale: u32) -> ITunSmpb {
    if sample_rate < 1.0 || track_scale == 0 || RATES.contains(&track_scale) {
        return s;
    }
    let turned = |samples: u64| (samples as f64 * f64::from(track_scale) / sample_rate).round();
    ITunSmpb {
        delay: turned(s.delay.into()) as u32,
        padding: turned(s.padding.into()) as u32,
        original_samples: turned(s.original_samples) as u64,
    }
}

/// The children of a `meta` box: ISO makes it a full box, QuickTime does not. A version/flags
/// word is skipped unless the body already starts with a box (`hdlr`).
fn meta_children(meta: &[u8]) -> &[u8] {
    if meta.len() >= 8 && matches!(&meta[4..8], b"hdlr" | b"ilst" | b"keys") {
        meta
    } else if meta.len() >= 4 {
        &meta[4..]
    } else {
        &[]
    }
}

/// The key names of a QuickTime `keys` atom (metadata handler `mdta`), in order.
fn mdta_keys(keys: &[u8]) -> Vec<&[u8]> {
    let mut out = Vec::new();
    let mut b = Bytes::new(keys);
    if b.full_header().is_err() {
        return out;
    }
    let Ok(n) = b.u32() else {
        return out;
    };
    for _ in 0..n {
        let (Ok(size), Ok(_namespace)) = (b.u32(), b.fourcc()) else {
            break;
        };
        let Some(len) = (size as usize).checked_sub(8) else {
            break;
        };
        let Ok(name) = b.take(len) else {
            break;
        };
        out.push(name);
    }
    out
}

fn is_smpb_name(n: &[u8]) -> bool {
    n.eq_ignore_ascii_case(b"iTunSMPB") || n.ends_with(b".iTunSMPB")
}

/// Finds `iTunSMPB` in a `udta` body: an iTunes `----` item (mean / name / data), or a QuickTime
/// metadata item whose `keys` entry is named iTunSMPB.
pub(crate) fn smpb_in_udta(udta: &[u8]) -> Option<ITunSmpb> {
    let meta = find(udta, b"meta")?;
    let items = meta_children(meta);
    let ilst = find(items, b"ilst")?;
    let keys = find(items, b"keys").map(mdta_keys).unwrap_or_default();
    for item in children(ilst) {
        let Ok(item) = item else {
            break;
        };
        let mut name = None;
        let mut data = None;
        for c in children(item.body) {
            let Ok(c) = c else {
                break;
            };
            match &c.kind {
                b"name" if c.body.len() >= 4 => name = Some(&c.body[4..]),
                b"data" if c.body.len() >= 8 && data.is_none() => data = Some(&c.body[8..]),
                _ => {}
            }
        }
        let named = if &item.kind == b"----" {
            name.is_some_and(is_smpb_name)
        } else {
            let idx = u32::from_be_bytes(item.kind) as usize;
            idx >= 1 && keys.get(idx - 1).is_some_and(|k| is_smpb_name(k))
        };
        if named {
            if let Some(v) = data.and_then(parse_smpb) {
                return Some(v);
            }
        }
    }
    None
}

/// Parses an `elst` body (bounded by the box size).
pub(crate) fn parse_elst(body: &[u8]) -> Vec<Edit> {
    let mut b = Bytes::new(body);
    let Ok((version, _)) = b.full_header() else {
        return Vec::new();
    };
    let Ok(n) = b.u32() else {
        return Vec::new();
    };
    let per = if version == 1 { 20 } else { 12 };
    let n = (n as usize).min(b.remaining() / per);
    let mut out = Vec::with_capacity(n);
    for _ in 0..n {
        let e = if version == 1 {
            (b.u64(), b.u64().map(|v| v as i64))
        } else {
            (b.u32().map(u64::from), b.i32().map(i64::from))
        };
        let (Ok(segment_duration), Ok(media_time), Ok(rate)) = (e.0, e.1, b.i32()) else {
            break;
        };
        out.push(Edit {
            segment_duration,
            media_time,
            rate,
        });
    }
    out
}

/// Gapless trims from what the file carries. `total` is the track's decoded length (sum of
/// packet durations) in the track timescale.
pub(crate) fn derive(
    smpb: Option<ITunSmpb>,
    edits: &[Edit],
    total: u64,
    track_scale: u32,
    movie_scale: u32,
) -> Option<Gapless> {
    if let Some(s) = smpb {
        let start = (s.delay as u64).min(total);
        let end = if s.original_samples > 0 {
            total
                .saturating_sub(start)
                .saturating_sub(s.original_samples)
        } else {
            (s.padding as u64).min(total - start)
        };
        return Some(Gapless {
            start_trim: start,
            end_trim: end,
            source: GaplessSource::ITunSmpb,
        });
    }
    // The edit list: leading empty edits are skipped (a delay before the track plays is not
    // audio of this file); exactly one normal-speed edit must follow.
    let used: Vec<&Edit> = edits.iter().filter(|e| e.media_time >= 0).collect();
    if used.len() != 1 || used[0].rate != 0x10000 {
        return None;
    }
    let e = used[0];
    let start = (e.media_time as u64).min(total);
    let mut end = 0;
    if e.segment_duration > 0 && movie_scale > 0 && track_scale > 0 {
        let seg = (e.segment_duration as u128 * track_scale as u128 + movie_scale as u128 / 2)
            / movie_scale as u128;
        let kept_end = (start as u128 + seg).min(total as u128) as u64;
        let trim = total - kept_end;
        // A segment duration in a coarse movie timescale (often 1/1000 s) cannot say where the
        // last sample is; a "trim" no larger than one movie tick is that rounding, not padding.
        let tick = (track_scale as u64).div_ceil(movie_scale as u64);
        if trim > tick {
            end = trim;
        }
    }
    if start == 0 && end == 0 {
        return None;
    }
    Some(Gapless {
        start_trim: start,
        end_trim: end,
        source: GaplessSource::EditList,
    })
}
