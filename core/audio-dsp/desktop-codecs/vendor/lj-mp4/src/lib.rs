// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
// Android subset modified by LatentJam. See desktop-codecs/README.md.

//! An audio demuxer for ISO base media files (MP4, M4A, M4B, 3GP) and QuickTime movies, written
//! from ISO/IEC 14496-12, 14496-14, 14496-1 (descriptors) and Apple's QuickTime File Format
//! documentation, with no third-party code.
//!
//! [`Mp4Demuxer::new`] walks the top-level boxes by seeking (it never reads `mdat`), reads the
//! `moov` box and any movie fragments (`moof`) into memory, picks the first audio track and
//! builds a flat packet table. Packets are then read one at a time by seeking.
//!
//! What it understands: `ftyp`; `moov` before or after `mdat`; 64-bit box sizes and size 0
//! ("to the end of the file"); `free`/`skip`/unknown boxes anywhere; `mvhd`, `tkhd`, `mdhd`,
//! `hdlr`, `stsd`, `stts`, `stsc`, `stsz`, `stz2`, `stco`, `co64` (`stss` and `ctts` are not
//! needed for audio and ignored); `edts/elst`; `udta/meta/ilst` `iTunSMPB`; fragmented files
//! (`mvex/trex`, `moof/traf/tfhd/trun`, also with samples in `moov` before the fragments).
//! Sample entries: ISO `AudioSampleEntry` and QuickTime sound descriptions version 0, 1 and 2,
//! with the ALAC magic cookie (`alac` box, also inside `wave`), `esds` (decoded to
//! objectTypeIndication and the AudioSpecificConfig bytes) and `chan`.
//!
//! Every count and size is checked against what the box or the file holds before anything is
//! allocated; damaged files give errors, never panics or huge allocations.
//!
//! Decode times in fragments are taken as contiguous: `tfdt` is not used, so a gap between
//! fragments is not reproduced.

#![forbid(unsafe_code)]

mod ahead;
mod boxes;
mod entry;
mod gapless;
mod table;

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use lj_core::{Error, Result};

use ahead::read_full;
use boxes::{children, corrupt, find, find_strict, fourcc_str, Bytes};
use table::{StblBoxes, Table, TrackDefaults};

pub use ahead::ReadAhead;
pub use entry::{AudioSampleEntry, ChannelLayout, CodecConfig, EsDescriptor};
pub use gapless::{Edit, Gapless, GaplessSource, ITunSmpb};
pub use table::MAX_PACKETS;

/// Text of the error for content that is not an ISO base media / QuickTime file.
pub const NOT_MP4: &str = "lj-mp4: not an MP4 or QuickTime file";

/// True when `e` is the "not an MP4 file" error.
pub fn is_not_mp4(e: &Error) -> bool {
    matches!(e, Error::Unsupported(m) if m == NOT_MP4)
}

/// `moov` boxes larger than this are refused (a 99-hour track's tables take about 70 MB).
pub const MAX_MOOV: u64 = 2 << 20;
/// Each `moof` box larger than this is refused.
pub const MAX_MOOF: u64 = 0;

/// Box types that may open an ISO base media or QuickTime file.
const FIRST_BOXES: [&[u8; 4]; 9] = [
    b"ftyp", b"moov", b"mdat", b"free", b"skip", b"wide", b"pnot", b"uuid", b"styp",
];

/// True when `head` (the first 16 bytes or more of a file) starts like an MP4/QuickTime file.
pub fn sniff_bytes(head: &[u8]) -> bool {
    if head.len() < 8 {
        return false;
    }
    let size = u32::from_be_bytes([head[0], head[1], head[2], head[3]]);
    let kind = [head[4], head[5], head[6], head[7]];
    if !FIRST_BOXES.contains(&&kind) {
        return false;
    }
    match size {
        0 => kind != *b"ftyp",
        1 => head.len() >= 16,
        n => n >= 8 && (kind != *b"ftyp" || (16..=4096).contains(&n)),
    }
}

/// True when the stream at its start looks like an MP4/QuickTime file. Leaves the position at 0.
pub fn sniff_reader<R: Read + Seek>(r: &mut R) -> Result<bool> {
    r.seek(SeekFrom::Start(0))?;
    let mut head = [0u8; 16];
    let n = read_full(r, &mut head)?;
    r.seek(SeekFrom::Start(0))?;
    Ok(sniff_bytes(&head[..n]))
}

/// True when the file at `path` looks like an MP4/QuickTime file.
pub fn sniff(path: &Path) -> Result<bool> {
    sniff_reader(&mut File::open(path)?)
}

/// One packet (an ISO "sample"): where it is and when it plays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PacketInfo {
    pub index: usize,
    /// Byte offset in the file.
    pub offset: u64,
    pub size: u32,
    /// Decode time in the track's timescale, counted from the first packet.
    pub time: u64,
    /// Duration in the track's timescale.
    pub duration: u32,
}

/// The audio track the demuxer picked.
#[derive(Clone, Debug, PartialEq)]
pub struct AudioTrack {
    pub track_id: u32,
    /// Track (media) timescale: units per second of packet times.
    pub timescale: u32,
    /// Movie timescale (`mvhd`), the unit of edit-list segment durations.
    pub movie_timescale: u32,
    /// Duration from `mdhd`, as stored (0 for many fragmented files).
    pub media_duration: u64,
    pub entry: AudioSampleEntry,
    /// Number of sample entries in `stsd` (only the first is used).
    pub entry_count: u32,
    pub edits: Vec<Edit>,
    pub smpb: Option<ITunSmpb>,
    /// Trims derived from `smpb` (first) or else the edit list.
    pub gapless: Option<Gapless>,
}

/// The file-level facts found while walking it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileInfo {
    pub major_brand: Option<[u8; 4]>,
    pub compatible_brands: Vec<[u8; 4]>,
    /// True when packets came from movie fragments.
    pub fragmented: bool,
    pub fragments: usize,
}

/// The audio track of an MP4/QuickTime file, read packet by packet.
pub struct Mp4Demuxer<R> {
    src: ReadAhead<R>,
    file_len: u64,
    info: FileInfo,
    track: AudioTrack,
    table: Table,
}

/// A top-level box: type, where it starts, header size and total size.
struct TopBox {
    kind: [u8; 4],
    start: u64,
    header: u64,
    size: u64,
}

fn read_top_box<R: Read + Seek>(r: &mut R, pos: u64, file_len: u64) -> Result<Option<TopBox>> {
    if file_len - pos < 8 {
        return Ok(None);
    }
    r.seek(SeekFrom::Start(pos))?;
    let mut h = [0u8; 16];
    let n = read_full(r, &mut h[..(file_len - pos).min(16) as usize])?;
    if n < 8 {
        return Ok(None);
    }
    let size32 = u32::from_be_bytes([h[0], h[1], h[2], h[3]]);
    let kind = [h[4], h[5], h[6], h[7]];
    let (header, size) = match size32 {
        0 => (8, file_len - pos),
        1 => {
            if n < 16 {
                return Err(corrupt("64-bit box size cut off"));
            }
            let mut a = [0u8; 8];
            a.copy_from_slice(&h[8..16]);
            (16, u64::from_be_bytes(a))
        }
        s => (8, s as u64),
    };
    if size < header {
        return Err(corrupt(&format!(
            "box '{}' smaller than its header",
            fourcc_str(&kind)
        )));
    }
    Ok(Some(TopBox {
        kind,
        start: pos,
        header,
        size,
    }))
}

/// Reads a whole top-level box body (at most `cap` bytes), after checking its size.
fn read_body<R: Read + Seek>(r: &mut R, b: &TopBox, file_len: u64, cap: u64) -> Result<Vec<u8>> {
    let body_len = b.size - b.header;
    if body_len > cap {
        return Err(Error::Unsupported(format!(
            "lj-mp4: '{}' box of {body_len} bytes is larger than this reader allows",
            fourcc_str(&b.kind)
        )));
    }
    let body_start = b.start + b.header;
    if body_start + body_len > file_len {
        return Err(corrupt(&format!(
            "'{}' box runs past the end of the file",
            fourcc_str(&b.kind)
        )));
    }
    r.seek(SeekFrom::Start(body_start))?;
    let mut v = vec![0u8; body_len as usize];
    if read_full(r, &mut v)? != v.len() {
        return Err(corrupt("file ended inside a box"));
    }
    Ok(v)
}

/// What one `trak` box says about an audio track.
struct ParsedTrak {
    track_id: u32,
    timescale: u32,
    media_duration: u64,
    entry: AudioSampleEntry,
    entry_count: u32,
    edits: Vec<Edit>,
    smpb: Option<gapless::ITunSmpb>,
}

fn handler_type(mdia: &[u8]) -> Option<[u8; 4]> {
    let hdlr = find(mdia, b"hdlr")?;
    let mut b = Bytes::new(hdlr);
    b.full_header().ok()?;
    b.u32().ok()?; // pre_defined (QuickTime: component type)
    b.fourcc().ok()
}

/// Parses a `trak` when it is an audio track; `None` for other tracks.
fn parse_trak<'a>(trak: &'a [u8]) -> Result<Option<(ParsedTrak, StblBoxes<'a>)>> {
    let Some(mdia) = find_strict(trak, b"mdia")? else {
        return Ok(None);
    };
    if handler_type(mdia) != Some(*b"soun") {
        return Ok(None);
    }
    let mut track_id = 0;
    if let Some(tkhd) = find(trak, b"tkhd") {
        let mut b = Bytes::new(tkhd);
        if let Ok((v, _)) = b.full_header() {
            let skip = if v == 1 { 16 } else { 8 };
            if b.skip(skip).is_ok() {
                track_id = b.u32().unwrap_or(0);
            }
        }
    }
    let mdhd = find_strict(mdia, b"mdhd")?.ok_or_else(|| corrupt("audio track without mdhd"))?;
    let mut b = Bytes::new(mdhd);
    let (v, _) = b.full_header()?;
    let (timescale, media_duration) = if v == 1 {
        b.skip(16)?;
        (b.u32()?, b.u64()?)
    } else {
        b.skip(8)?;
        (b.u32()?, b.u32()? as u64)
    };
    if timescale == 0 {
        return Err(corrupt("audio track with timescale 0"));
    }
    let minf = find_strict(mdia, b"minf")?.ok_or_else(|| corrupt("audio track without minf"))?;
    let stbl = find_strict(minf, b"stbl")?.ok_or_else(|| corrupt("audio track without stbl"))?;
    let mut s = StblBoxes::default();
    let mut stsd = None;
    for c in children(stbl) {
        let c = c?;
        match &c.kind {
            b"stsd" => stsd = Some(c.body),
            b"stts" => s.stts = Some(c.body),
            b"stsc" => s.stsc = Some(c.body),
            b"stsz" => s.stsz = Some(c.body),
            b"stz2" => s.stz2 = Some(c.body),
            b"stco" => s.stco = Some(c.body),
            b"co64" => s.co64 = Some(c.body),
            _ => {}
        }
    }
    let stsd = stsd.ok_or_else(|| corrupt("audio track without stsd"))?;
    let (entry, entry_count) = entry::parse_stsd(stsd)?;
    let edits = find(trak, b"edts")
        .and_then(|e| find(e, b"elst"))
        .map(gapless::parse_elst)
        .unwrap_or_default();
    let smpb = find(trak, b"udta").and_then(gapless::smpb_in_udta);
    Ok(Some((
        ParsedTrak {
            track_id,
            timescale,
            media_duration,
            entry,
            entry_count,
            edits,
            smpb,
        },
        s,
    )))
}

fn trex_for(moov: &[u8], track_id: u32) -> TrackDefaults {
    let mut d = TrackDefaults {
        description_index: 1,
        ..TrackDefaults::default()
    };
    let Some(mvex) = find(moov, b"mvex") else {
        return d;
    };
    for c in children(mvex) {
        let Ok(c) = c else {
            break;
        };
        if &c.kind != b"trex" {
            continue;
        }
        let mut b = Bytes::new(c.body);
        let fields = (|| -> Result<(u32, u32, u32, u32)> {
            b.full_header()?;
            Ok((b.u32()?, b.u32()?, b.u32()?, b.u32()?))
        })();
        if let Ok((id, desc, dur, size)) = fields {
            if id == track_id {
                d = TrackDefaults {
                    description_index: desc,
                    duration: dur,
                    size,
                };
            }
        }
    }
    d
}

impl Mp4Demuxer<File> {
    /// Opens the file at `path`.
    pub fn open(path: &Path) -> Result<Self> {
        Mp4Demuxer::new(File::open(path)?)
    }
}

impl<R: Read + Seek> Mp4Demuxer<R> {
    /// Reads the structure of the file. Errors: [`NOT_MP4`] (see [`is_not_mp4`]) when the content
    /// is not an MP4/QuickTime file, `Unsupported` when it has no audio track, `Decode` when it is
    /// damaged.
    pub fn new(mut src: R) -> Result<Self> {
        let file_len = src.seek(SeekFrom::End(0))?;
        if !sniff_reader(&mut src)? {
            return Err(Error::Unsupported(NOT_MP4.into()));
        }
        let mut info = FileInfo::default();
        let mut moov: Option<Vec<u8>> = None;
        let moofs: Vec<u64> = Vec::new();
        let mut pos = 0u64;
        let mut first = true;
        loop {
            let b = match read_top_box(&mut src, pos, file_len) {
                Ok(Some(b)) => b,
                Ok(None) => break,
                // Junk after the boxes that matter.
                Err(Error::Decode(_)) if moov.is_some() => break,
                Err(e) => return Err(e),
            };
            if b.size > file_len - pos {
                // A box cut short by truncation: the last one in the file. Only a `moov` needs
                // all of itself.
                if &b.kind == b"moov" && moov.is_none() {
                    return Err(corrupt("moov box runs past the end of the file"));
                }
                if first {
                    return Err(Error::Unsupported(NOT_MP4.into()));
                }
                break;
            }
            match &b.kind {
                b"ftyp" => {
                    if info.major_brand.is_some() {
                        return Err(corrupt("mobile: repeated file type"));
                    }
                    let body = read_body(&mut src, &b, file_len, 4096)?;
                    let mut r = Bytes::new(&body);
                    info.major_brand = r.fourcc().ok();
                    let _minor = r.u32();
                    while let Ok(c) = r.fourcc() {
                        info.compatible_brands.push(c);
                    }
                }
                b"moov" => {
                    if moov.is_none() {
                        moov = Some(read_body(&mut src, &b, file_len, MAX_MOOV)?);
                    }
                }
                b"moof" => return Err(corrupt("mobile: fragmented MP4")),
                _ => {}
            }
            first = false;
            pos = b.start + b.size;
        }
        let moov = moov.ok_or_else(|| corrupt("no moov box (file cut off or not a movie)"))?;

        let mut movie_timescale = 0;
        if let Some(mvhd) = find(&moov, b"mvhd") {
            let mut b = Bytes::new(mvhd);
            if let Ok((v, _)) = b.full_header() {
                let skip = if v == 1 { 16 } else { 8 };
                if b.skip(skip).is_ok() {
                    movie_timescale = b.u32().unwrap_or(0);
                }
            }
        }

        // Avoid selecting a different track from MediaExtractor.
        if children(&moov)
            .filter_map(Result::ok)
            .filter(|c| &c.kind == b"trak")
            .count()
            != 1
        {
            return Err(corrupt("mobile: expected one track"));
        }
        let mut picked = None;
        for c in children(&moov) {
            let c = c?;
            if &c.kind != b"trak" {
                continue;
            }
            if let Some(t) = parse_trak(c.body)? {
                picked = Some(t);
                break;
            }
        }
        let Some((trak, stbl)) = picked else {
            return Err(Error::Unsupported("lj-mp4: no audio track".into()));
        };
        let mut table = Table::default();
        table::from_stbl(&stbl, file_len, &mut table)?;

        if !moofs.is_empty() {
            let trex = trex_for(&moov, trak.track_id);
            for &start in &moofs {
                let b = read_top_box(&mut src, start, file_len)?
                    .ok_or_else(|| corrupt("moof vanished"))?;
                let body = read_body(&mut src, &b, file_len, MAX_MOOF)?;
                table::from_moof(&body, start, trak.track_id, trex, file_len, &mut table)?;
            }
            info.fragmented = true;
            info.fragments = moofs.len();
        }

        let smpb = trak
            .smpb
            .or_else(|| find(&moov, b"udta").and_then(gapless::smpb_in_udta));
        let gapless = gapless::derive(
            smpb.map(|s| gapless::in_timescale(s, trak.entry.sample_rate, trak.timescale)),
            &trak.edits,
            table.total_time(),
            trak.timescale,
            movie_timescale,
        );
        let track = AudioTrack {
            track_id: trak.track_id,
            timescale: trak.timescale,
            movie_timescale,
            media_duration: trak.media_duration,
            entry: trak.entry,
            entry_count: trak.entry_count,
            edits: trak.edits,
            smpb,
            gapless,
        };
        Ok(Mp4Demuxer {
            src: ReadAhead::new(src),
            file_len,
            info,
            track,
            table,
        })
    }

    pub fn track(&self) -> &AudioTrack {
        &self.track
    }

    pub fn file_info(&self) -> &FileInfo {
        &self.info
    }

    pub fn file_len(&self) -> u64 {
        self.file_len
    }

    pub fn packet_count(&self) -> usize {
        self.table.len()
    }

    /// Sum of all packet durations in the track timescale (before gapless trimming).
    pub fn total_duration(&self) -> u64 {
        self.table.total_time()
    }

    /// Facts about packet `i`, or `None` past the last one.
    pub fn packet(&self, i: usize) -> Option<PacketInfo> {
        if i >= self.table.len() {
            return None;
        }
        let (time, duration) = self.table.time(i);
        Some(PacketInfo {
            index: i,
            offset: self.table.offset(i),
            size: self.table.size(i),
            time,
            duration,
        })
    }

    /// All packets in order.
    pub fn packets(&self) -> impl Iterator<Item = PacketInfo> + '_ {
        (0..self.table.len()).filter_map(|i| self.packet(i))
    }

    /// True when packet `i` lies wholly inside the file (a cut-off file loses its last ones).
    pub fn packet_in_file(&self, i: usize) -> bool {
        self.packet(i).is_some_and(|p| {
            p.offset
                .checked_add(p.size as u64)
                .is_some_and(|e| e <= self.file_len)
        })
    }

    /// The packet whose time span holds `t` (track timescale); `None` at or past the end.
    pub fn packet_at(&self, t: u64) -> Option<usize> {
        self.table.packet_at(t)
    }

    /// Reads packet `i` into `buf` (replacing its content).
    pub fn read_packet(&mut self, i: usize, buf: &mut Vec<u8>) -> Result<PacketInfo> {
        let p = self
            .packet(i)
            .ok_or_else(|| Error::Decode(format!("lj-mp4: no packet {i}")))?;
        p.offset
            .checked_add(p.size as u64)
            .filter(|&e| e <= self.file_len)
            .ok_or_else(|| corrupt(&format!("packet {i} lies past the end of the file")))?;
        if p.size > 256 << 10 {
            return Err(corrupt("mobile: oversized packet"));
        }
        buf.resize(p.size as usize, 0);
        if self.src.read_at(p.offset, buf)? != buf.len() {
            return Err(corrupt("file ended inside a packet"));
        }
        Ok(p)
    }

    /// Gives the underlying reader back.
    pub fn into_inner(self) -> R {
        self.src.into_inner()
    }
}
