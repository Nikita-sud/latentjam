// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
// Android subset modified by LatentJam. See desktop-codecs/README.md.

//! The flat packet table: where every packet is, how long it is and when it starts. Built from a
//! sample table (`stts`, `stsc`, `stsz`/`stz2`, `stco`/`co64`) and from movie fragments
//! (`trun`), so the rest of the crate never cares which one a file used.

use lj_core::{Error, Result};

use crate::boxes::{corrupt, Bytes};

/// More packets than this are refused: at 1024 samples per packet and 48 kHz it is 99 hours, and
/// it caps the table at about 200 MB even for a hostile file.
pub const MAX_PACKETS: usize = 1 << 16;

/// A run of packets with the same duration.
#[derive(Clone, Copy, Debug)]
struct Run {
    first_packet: usize,
    first_time: u64,
    count: usize,
    delta: u32,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Table {
    offsets: Vec<u64>,
    sizes: Vec<u32>,
    runs: Vec<Run>,
    total_time: u64,
}

impl Table {
    pub(crate) fn len(&self) -> usize {
        self.offsets.len()
    }

    pub(crate) fn total_time(&self) -> u64 {
        self.total_time
    }

    pub(crate) fn offset(&self, i: usize) -> u64 {
        self.offsets[i]
    }

    pub(crate) fn size(&self, i: usize) -> u32 {
        self.sizes[i]
    }

    fn run_of(&self, i: usize) -> &Run {
        let k = self.runs.partition_point(|r| r.first_packet <= i) - 1;
        &self.runs[k]
    }

    /// Decode time and duration of packet `i` (which must exist).
    pub(crate) fn time(&self, i: usize) -> (u64, u32) {
        let r = self.run_of(i);
        (
            r.first_time + (i - r.first_packet) as u64 * r.delta as u64,
            r.delta,
        )
    }

    /// The packet whose span holds time `t`; for `t` at or past the end, `None`. A packet of
    /// duration 0 never holds a time (the next one does).
    pub(crate) fn packet_at(&self, t: u64) -> Option<usize> {
        if t >= self.total_time || self.runs.is_empty() {
            return None;
        }
        let k = self.runs.partition_point(|r| r.first_time <= t);
        // Runs of duration 0 share their start time with the next run; walk forward to one that
        // covers `t`.
        let mut k = k.checked_sub(1)?;
        loop {
            let r = &self.runs[k];
            if r.delta > 0 {
                let i = ((t - r.first_time) / r.delta as u64) as usize;
                if i < r.count {
                    return Some(r.first_packet + i);
                }
            }
            k += 1;
            if k >= self.runs.len() {
                return None;
            }
        }
    }

    fn reserve(&mut self, n: usize) -> Result<()> {
        if self.offsets.len().saturating_add(n) > MAX_PACKETS {
            return Err(Error::Unsupported(format!(
                "lj-mp4: more than {MAX_PACKETS} packets in one track"
            )));
        }
        self.offsets.reserve(n);
        self.sizes.reserve(n);
        Ok(())
    }

    /// Appends one packet.
    pub(crate) fn push(&mut self, offset: u64, size: u32, duration: u32) {
        let i = self.offsets.len();
        self.offsets.push(offset);
        self.sizes.push(size);
        match self.runs.last_mut() {
            Some(r) if r.delta == duration => r.count += 1,
            _ => self.runs.push(Run {
                first_packet: i,
                first_time: self.total_time,
                count: 1,
                delta: duration,
            }),
        }
        self.total_time += duration as u64;
    }
}

/// The raw sample-table boxes of one track.
#[derive(Default)]
pub(crate) struct StblBoxes<'a> {
    pub stts: Option<&'a [u8]>,
    pub stsc: Option<&'a [u8]>,
    pub stsz: Option<&'a [u8]>,
    pub stz2: Option<&'a [u8]>,
    pub stco: Option<&'a [u8]>,
    pub co64: Option<&'a [u8]>,
}

/// Sample sizes, either one for all or one per sample.
enum Sizes<'a> {
    Constant(u32, usize),
    Table(Bytes<'a>, usize, u8),
}

impl Sizes<'_> {
    fn count(&self) -> usize {
        match self {
            Sizes::Constant(_, n) | Sizes::Table(_, n, _) => *n,
        }
    }
}

fn read_sizes<'a>(s: &StblBoxes<'a>, file_len: u64) -> Result<Sizes<'a>> {
    if let Some(body) = s.stsz {
        let mut b = Bytes::new(body);
        b.full_header()?;
        let size = b.u32()?;
        let count = b.u32()? as usize;
        if size != 0 {
            // Every packet takes `size` bytes of the file.
            if (count as u64).saturating_mul(size as u64) > file_len {
                return Err(corrupt("stsz claims more data than the file holds"));
            }
            return Ok(Sizes::Constant(size, count));
        }
        if count > b.remaining() / 4 {
            return Err(corrupt("stsz table cut off"));
        }
        return Ok(Sizes::Table(b, count, 32));
    }
    if let Some(body) = s.stz2 {
        let mut b = Bytes::new(body);
        b.full_header()?;
        let field = (b.u32()? & 0xFF) as u8;
        let count = b.u32()? as usize;
        let bytes_needed = match field {
            4 => count.div_ceil(2),
            8 => count,
            16 => count.saturating_mul(2),
            _ => return Err(corrupt("stz2 field size not 4, 8 or 16")),
        };
        if bytes_needed > b.remaining() {
            return Err(corrupt("stz2 table cut off"));
        }
        return Ok(Sizes::Table(b, count, field));
    }
    Ok(Sizes::Constant(0, 0))
}

/// Builds the packet table from a track's sample-table boxes.
pub(crate) fn from_stbl(s: &StblBoxes<'_>, file_len: u64, table: &mut Table) -> Result<()> {
    let mut sizes = read_sizes(s, file_len)?;
    let count = sizes.count();
    if count == 0 {
        return Ok(());
    }
    table.reserve(count)?;

    // Chunk offsets.
    let (mut co, wide, chunks) = if let Some(body) = s.stco {
        let mut b = Bytes::new(body);
        b.full_header()?;
        let n = b.u32()? as usize;
        if n > b.remaining() / 4 {
            return Err(corrupt("stco table cut off"));
        }
        (b, false, n)
    } else if let Some(body) = s.co64 {
        let mut b = Bytes::new(body);
        b.full_header()?;
        let n = b.u32()? as usize;
        if n > b.remaining() / 8 {
            return Err(corrupt("co64 table cut off"));
        }
        (b, true, n)
    } else {
        return Err(corrupt("sample table without chunk offsets"));
    };

    // Sample-to-chunk runs.
    let stsc = s.stsc.ok_or_else(|| corrupt("sample table without stsc"))?;
    let mut sc = Bytes::new(stsc);
    sc.full_header()?;
    let sc_n = sc.u32()? as usize;
    if sc_n > sc.remaining() / 12 {
        return Err(corrupt("stsc table cut off"));
    }
    let mut sc_entries = Vec::with_capacity(sc_n);
    for _ in 0..sc_n {
        let first = sc.u32()?;
        let per = sc.u32()?;
        let desc = sc.u32()?;
        sc_entries.push((first, per, desc));
    }
    if sc_entries.is_empty() || sc_entries[0].0 != 1 {
        return Err(corrupt("stsc does not start at chunk 1"));
    }
    if sc_entries.windows(2).any(|w| w[1].0 <= w[0].0) {
        return Err(corrupt("stsc chunks out of order"));
    }
    if sc_entries.iter().any(|e| e.2 != sc_entries[0].2) {
        return Err(Error::Unsupported(
            "lj-mp4: the audio track switches between sample descriptions".into(),
        ));
    }

    // Time-to-sample runs.
    let stts = s.stts.ok_or_else(|| corrupt("sample table without stts"))?;
    let mut tt = Bytes::new(stts);
    tt.full_header()?;
    let tt_n = tt.u32()? as usize;
    if tt_n > tt.remaining() / 8 {
        return Err(corrupt("stts table cut off"));
    }
    let mut tt_left = 0u64;
    let mut tt_delta = 0u32;
    let mut tt_read = 0usize;
    let mut next_duration = |tt: &mut Bytes<'_>| -> Result<u32> {
        while tt_left == 0 && tt_read < tt_n {
            tt_left = tt.u32()? as u64;
            tt_delta = tt.u32()?;
            tt_read += 1;
        }
        // Past the table's end the last duration goes on.
        tt_left = tt_left.saturating_sub(1);
        Ok(tt_delta)
    };

    let mut half: Option<u8> = None;
    let mut next_size = |sizes: &mut Sizes<'_>| -> Result<u32> {
        match sizes {
            Sizes::Constant(v, _) => Ok(*v),
            Sizes::Table(b, _, 32) => b.u32(),
            Sizes::Table(b, _, 16) => Ok(b.u16()? as u32),
            Sizes::Table(b, _, 8) => Ok(b.u8()? as u32),
            Sizes::Table(b, _, _) => {
                if let Some(lo) = half.take() {
                    Ok(lo as u32)
                } else {
                    let v = b.u8()?;
                    half = Some(v & 0x0F);
                    Ok((v >> 4) as u32)
                }
            }
        }
    };

    let mut done = 0usize;
    let mut k = 0usize;
    for chunk in 1..=chunks as u64 {
        while k + 1 < sc_entries.len() && sc_entries[k + 1].0 as u64 <= chunk {
            k += 1;
        }
        let mut off = if wide { co.u64()? } else { co.u32()? as u64 };
        let per = sc_entries[k].1 as usize;
        for _ in 0..per {
            if done == count {
                break;
            }
            let size = next_size(&mut sizes)?;
            let dur = next_duration(&mut tt)?;
            table.push(off, size, dur);
            off = off
                .checked_add(size as u64)
                .ok_or_else(|| corrupt("chunk runs past 2^64"))?;
            done += 1;
        }
        if done == count {
            break;
        }
    }
    if done < count {
        return Err(corrupt("chunks hold fewer samples than stsz lists"));
    }
    Ok(())
}

/// Defaults for fragments of one track (`trex`, overridden per fragment by `tfhd`).
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct TrackDefaults {
    pub description_index: u32,
    pub duration: u32,
    pub size: u32,
}

/// Adds the packets of one movie fragment (`moof` body, which starts at `moof_start` in the file)
/// for `track_id`.
pub(crate) fn from_moof(
    moof: &[u8],
    moof_start: u64,
    track_id: u32,
    trex: TrackDefaults,
    file_len: u64,
    table: &mut Table,
) -> Result<()> {
    use crate::boxes::children;
    // Where the previous traf's data ended, the base for a traf without an explicit base.
    let mut prev_end = moof_start;
    for traf in children(moof) {
        let traf = traf?;
        if &traf.kind != b"traf" {
            continue;
        }
        let mut tfhd = None;
        for c in children(traf.body) {
            let c = c?;
            if &c.kind == b"tfhd" {
                tfhd = Some(c.body);
                break;
            }
        }
        let tfhd = tfhd.ok_or_else(|| corrupt("traf without tfhd"))?;
        let mut h = Bytes::new(tfhd);
        let (_, flags) = h.full_header()?;
        // Other tracks' runs are walked too: without an explicit base, the next traf's data
        // starts where theirs ended.
        let keep = h.u32()? == track_id;
        let base = if flags & 0x01 != 0 {
            h.u64()?
        } else if flags & 0x02_0000 != 0 {
            moof_start
        } else {
            prev_end
        };
        let mut desc = trex.description_index;
        if flags & 0x02 != 0 {
            desc = h.u32()?;
        }
        if keep && desc > 1 {
            return Err(Error::Unsupported(
                "lj-mp4: a fragment uses another sample description".into(),
            ));
        }
        let mut def_dur = trex.duration;
        if flags & 0x08 != 0 {
            def_dur = h.u32()?;
        }
        let mut def_size = trex.size;
        if flags & 0x10 != 0 {
            def_size = h.u32()?;
        }
        if flags & 0x20 != 0 {
            let _default_flags = h.u32()?;
        }
        let duration_is_empty = flags & 0x01_0000 != 0;

        let mut pos = base;
        for c in children(traf.body) {
            let c = c?;
            if &c.kind != b"trun" {
                continue;
            }
            let mut t = Bytes::new(c.body);
            let (_, tf) = t.full_header()?;
            let n = t.u32()? as usize;
            if tf & 0x01 != 0 {
                let off = t.i32()? as i64;
                pos = base
                    .checked_add_signed(off)
                    .ok_or_else(|| corrupt("trun data offset outside the file"))?;
            }
            if tf & 0x04 != 0 {
                let _first_flags = t.u32()?;
            }
            let per_sample = [0x100u32, 0x200, 0x400, 0x800]
                .iter()
                .filter(|&&f| tf & f != 0)
                .count()
                * 4;
            if let Some(fit) = t.remaining().checked_div(per_sample) {
                if n > fit {
                    return Err(corrupt("trun table cut off"));
                }
            } else if (n as u64).saturating_mul(def_size.max(1) as u64) > file_len {
                return Err(corrupt("trun claims more data than the file holds"));
            }
            if !keep && per_sample == 0 {
                pos = pos
                    .checked_add(n as u64 * def_size as u64)
                    .ok_or_else(|| corrupt("trun runs past 2^64"))?;
                continue;
            }
            if keep {
                table.reserve(n)?;
            }
            for _ in 0..n {
                let dur = if tf & 0x100 != 0 {
                    t.u32()?
                } else if duration_is_empty {
                    0
                } else {
                    def_dur
                };
                let size = if tf & 0x200 != 0 { t.u32()? } else { def_size };
                if tf & 0x400 != 0 {
                    let _flags = t.u32()?;
                }
                if tf & 0x800 != 0 {
                    let _cto = t.u32()?;
                }
                if keep {
                    table.push(pos, size, dur);
                }
                pos = pos
                    .checked_add(size as u64)
                    .ok_or_else(|| corrupt("trun runs past 2^64"))?;
            }
        }
        prev_end = pos;
    }
    Ok(())
}
