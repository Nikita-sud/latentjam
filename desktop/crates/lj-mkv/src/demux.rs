// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The Segment's structure and one audio track's blocks.
//!
//! Opening reads the EBML header, finds the Segment and walks its level-1 elements up to the
//! first Cluster (SeekHead, Info, Tracks, Cues), then follows the SeekHead for what lies after
//! the clusters (usually the Cues). Blocks are then read in file order, one at a time: a
//! SimpleBlock, or a BlockGroup with its BlockDuration and DiscardPadding. Blocks of other
//! tracks are passed over unread.

use std::io::{Read, Seek};

use crate::ebml::{self, children, read_header, Header};
use crate::io::Src;
use crate::{damaged, MkvError, Result};

/// The largest block read: a second of 8-channel 32-bit 384 kHz PCM is 12 MB; nothing an audio
/// track holds comes close to this.
pub const MAX_BLOCK: u64 = 16 << 20;
/// Level-1 elements read whole into memory are capped at these sizes.
const MAX_SMALL: u64 = 1 << 20;
const MAX_TRACKS: u64 = 16 << 20;
const MAX_CUES: u64 = 64 << 20;
/// Frames in one laced block: the count is one byte plus one.
const MAX_LACED: usize = 256;
/// Bytes one search for the next Cluster after damage may read.
const RESYNC_BUDGET: u64 = 64 << 20;
/// Level-1 elements one walk of the Segment looks at, at most.
const MAX_LEVEL1: usize = 1 << 20;
/// Without Cues, the last cluster is looked for in this much of the file's end, then in
/// [`TAIL_WIDE`] when that holds no cluster start (one long cluster).
const TAIL: u64 = 1 << 20;
const TAIL_WIDE: u64 = 16 << 20;
/// The estimate reads at most this much of the last cluster, and this many blocks.
const ESTIMATE_BYTES: u64 = 32 << 20;
const ESTIMATE_BLOCKS: usize = 100_000;

/// The Segment's Info.
#[derive(Clone, Debug, PartialEq)]
pub struct SegmentInfo {
    /// Nanoseconds per tick of the Segment's timestamps (default 1,000,000: milliseconds).
    pub timestamp_scale: u64,
    /// The Segment's duration in ticks (a float), when stated; else estimated from the last
    /// block of the audio track, when one was found ([`duration_estimated`](Self::duration_estimated)).
    pub duration: Option<f64>,
    /// The file states no Duration and [`duration`](Self::duration) is the end of its last
    /// audio block (from the Cues, else from the clusters at the end of the file), counted from
    /// its first one: a live stream saved part-way keeps the timestamps of the stream.
    pub duration_estimated: bool,
    pub title: Option<String>,
}

impl Default for SegmentInfo {
    fn default() -> Self {
        SegmentInfo {
            timestamp_scale: 1_000_000,
            duration: None,
            duration_estimated: false,
            title: None,
        }
    }
}

impl SegmentInfo {
    /// The duration in nanoseconds, when stated and sane.
    pub fn duration_ns(&self) -> Option<u64> {
        let d = self.duration? * self.timestamp_scale as f64;
        (d.is_finite() && (0.0..1.8e19).contains(&d)).then_some(d.round() as u64)
    }
}

/// One TrackEntry.
#[derive(Clone, Debug, PartialEq)]
pub struct TrackInfo {
    pub number: u64,
    pub uid: u64,
    /// 1 video, 2 audio, 17 subtitle, ...
    pub track_type: u64,
    pub enabled: bool,
    pub default: bool,
    pub codec_id: String,
    pub codec_private: Vec<u8>,
    /// Hz (default 8000 by the specification).
    pub sampling_frequency: f64,
    pub output_sampling_frequency: Option<f64>,
    pub channels: u64,
    pub bit_depth: Option<u64>,
    /// Nanoseconds to subtract from every block timestamp (the codec's built-in delay).
    pub codec_delay_ns: u64,
    /// Nanoseconds a decoder must decode before a seek target to output the right samples.
    pub seek_preroll_ns: u64,
    pub default_duration_ns: Option<u64>,
    pub name: Option<String>,
    /// Bytes removed from the start of every frame (ContentCompression "header stripping"),
    /// put back by the demuxer.
    pub header_stripping: Vec<u8>,
    /// Why the frames cannot be read (zlib or LZO compression, encryption), when they cannot.
    pub unreadable: Option<String>,
}

impl Default for TrackInfo {
    fn default() -> Self {
        TrackInfo {
            number: 0,
            uid: 0,
            track_type: 0,
            enabled: true,
            default: true,
            codec_id: String::new(),
            codec_private: Vec::new(),
            sampling_frequency: 8000.0,
            output_sampling_frequency: None,
            channels: 1,
            bit_depth: None,
            codec_delay_ns: 0,
            seek_preroll_ns: 0,
            default_duration_ns: None,
            name: None,
            header_stripping: Vec::new(),
            unreadable: None,
        }
    }
}

fn parse_track(body: &[u8]) -> TrackInfo {
    let mut t = TrackInfo::default();
    for (id, v) in children(body) {
        match id {
            ebml::TRACK_NUMBER => t.number = ebml::uint(v),
            ebml::TRACK_UID => t.uid = ebml::uint(v),
            ebml::TRACK_TYPE => t.track_type = ebml::uint(v),
            ebml::FLAG_ENABLED => t.enabled = ebml::uint(v) != 0,
            ebml::FLAG_DEFAULT => t.default = ebml::uint(v) != 0,
            ebml::CODEC_ID => t.codec_id = ebml::string(v),
            ebml::CODEC_PRIVATE => t.codec_private = v.to_vec(),
            ebml::CODEC_DELAY => t.codec_delay_ns = ebml::uint(v),
            ebml::SEEK_PRE_ROLL => t.seek_preroll_ns = ebml::uint(v),
            ebml::DEFAULT_DURATION => t.default_duration_ns = Some(ebml::uint(v)),
            ebml::NAME => t.name = Some(ebml::string(v)),
            ebml::AUDIO => {
                for (aid, av) in children(v) {
                    match aid {
                        ebml::SAMPLING_FREQUENCY => {
                            if let Some(f) = ebml::float(av).filter(|f| f.is_finite() && *f > 0.0) {
                                t.sampling_frequency = f;
                            }
                        }
                        ebml::OUTPUT_SAMPLING_FREQUENCY => {
                            t.output_sampling_frequency =
                                ebml::float(av).filter(|f| f.is_finite() && *f > 0.0);
                        }
                        ebml::CHANNELS => t.channels = ebml::uint(av),
                        ebml::BIT_DEPTH => t.bit_depth = Some(ebml::uint(av)),
                        _ => {}
                    }
                }
            }
            ebml::CONTENT_ENCODINGS => parse_encodings(v, &mut t),
            _ => {}
        }
    }
    t
}

/// ContentEncodings: header stripping is undone here; anything else makes the frames unreadable.
fn parse_encodings(body: &[u8], t: &mut TrackInfo) {
    for (id, enc) in children(body) {
        if id != ebml::CONTENT_ENCODING {
            continue;
        }
        // Scope 1 (the default) is the frames; 2 and 4 are CodecPrivate and the next encoding.
        let scope = children(enc)
            .find(|&(i, _)| i == ebml::CONTENT_ENCODING_SCOPE)
            .map_or(1, |(_, v)| ebml::uint(v));
        if scope & 1 == 0 {
            continue;
        }
        for (cid, c) in children(enc) {
            match cid {
                ebml::CONTENT_COMPRESSION => {
                    let algo = children(c)
                        .find(|&(i, _)| i == ebml::CONTENT_COMP_ALGO)
                        .map_or(0, |(_, v)| ebml::uint(v));
                    if algo == 3 {
                        if let Some((_, s)) =
                            children(c).find(|&(i, _)| i == ebml::CONTENT_COMP_SETTINGS)
                        {
                            t.header_stripping.extend_from_slice(s);
                        }
                    } else {
                        t.unreadable = Some(format!("frames compressed with algorithm {algo}"));
                    }
                }
                ebml::CONTENT_ENCRYPTION => t.unreadable = Some("encrypted frames".into()),
                _ => {}
            }
        }
    }
}

pub(crate) fn parse_tracks(body: &[u8]) -> Vec<TrackInfo> {
    children(body)
        .filter(|&(id, _)| id == ebml::TRACK_ENTRY)
        .map(|(_, v)| parse_track(v))
        .collect()
}

/// The audio track to play: the first enabled audio track flagged default, else the first
/// enabled one, else the first one.
pub(crate) fn pick_audio(tracks: &[TrackInfo]) -> Option<usize> {
    let audio = |t: &&TrackInfo| t.track_type == 2 && t.number != 0;
    let pos = |pred: &dyn Fn(&TrackInfo) -> bool| tracks.iter().position(|t| audio(&t) && pred(t));
    pos(&|t| t.enabled && t.default)
        .or_else(|| pos(&|t| t.enabled))
        .or_else(|| pos(&|_| true))
}

pub(crate) fn parse_info(body: &[u8]) -> SegmentInfo {
    let mut info = SegmentInfo::default();
    for (id, v) in children(body) {
        match id {
            ebml::TIMESTAMP_SCALE => {
                let s = ebml::uint(v);
                if s > 0 {
                    info.timestamp_scale = s;
                }
            }
            ebml::DURATION => info.duration = ebml::float(v).filter(|d| d.is_finite()),
            ebml::TITLE => info.title = Some(ebml::string(v)).filter(|s| !s.is_empty()),
            _ => {}
        }
    }
    info
}

/// SeekHead entries as (element ID, position relative to the Segment's data).
fn parse_seek_head(body: &[u8]) -> Vec<(u32, u64)> {
    let mut out = Vec::new();
    for (id, seek) in children(body) {
        if id != ebml::SEEK {
            continue;
        }
        let mut sid = None;
        let mut spos = None;
        for (cid, v) in children(seek) {
            match cid {
                ebml::SEEK_ID if v.len() <= 4 => sid = Some(ebml::uint(v) as u32),
                ebml::SEEK_POSITION => spos = Some(ebml::uint(v)),
                _ => {}
            }
        }
        if let (Some(i), Some(p)) = (sid, spos) {
            out.push((i, p));
        }
    }
    out
}

/// Cue points as (time in ticks, cluster position relative to the Segment's data): those of
/// `track` when it has any, else every cue point (a cluster holds all tracks in time order).
fn parse_cues(body: &[u8], track: u64) -> Vec<(i64, u64)> {
    let mut ours = Vec::new();
    let mut all = Vec::new();
    for (id, cp) in children(body) {
        if id != ebml::CUE_POINT {
            continue;
        }
        let mut time = None;
        for (cid, v) in children(cp) {
            match cid {
                ebml::CUE_TIME => time = Some(ebml::uint(v) as i64),
                ebml::CUE_TRACK_POSITIONS => {
                    let mut tr = 0;
                    let mut cl = None;
                    for (pid, pv) in children(v) {
                        match pid {
                            ebml::CUE_TRACK => tr = ebml::uint(pv),
                            ebml::CUE_CLUSTER_POSITION => cl = Some(ebml::uint(pv)),
                            _ => {}
                        }
                    }
                    if let (Some(t), Some(c)) = (time, cl) {
                        all.push((t, c));
                        if tr == track {
                            ours.push((t, c));
                        }
                    }
                }
                _ => {}
            }
        }
    }
    let mut v = if ours.is_empty() { all } else { ours };
    v.sort_unstable();
    v.dedup_by_key(|c| c.0);
    v
}

/// What the walk over the Segment found.
#[derive(Default)]
pub(crate) struct Layout {
    pub doc_type: String,
    pub seg_data: u64,
    pub seg_end: u64,
    pub info: Option<SegmentInfo>,
    pub tracks: Option<Vec<TrackInfo>>,
    pub cues: Option<u64>,
    pub tags: Vec<u64>,
    pub attachments: Vec<u64>,
    pub first_cluster: Option<u64>,
    /// SeekHead entries, positions absolute.
    seek: Vec<(u32, u64)>,
    pub seek_heads: Vec<u64>,
}

/// Reads an element's data whole, when its size is known, fits `cap` and lies in the file.
pub(crate) fn read_data<R: Read + Seek>(
    src: &mut Src<R>,
    h: &Header,
    cap: u64,
) -> Result<Option<Vec<u8>>> {
    let Some(size) = h.size else {
        return Ok(None);
    };
    if size > cap || h.data.saturating_add(size) > src.len() {
        return Ok(None);
    }
    let mut v = vec![0u8; size as usize];
    src.read_at(h.data, &mut v)?;
    Ok(Some(v))
}

impl Layout {
    /// Reads the EBML header and finds the Segment.
    pub(crate) fn open<R: Read + Seek>(src: &mut Src<R>) -> Result<Layout> {
        let h = match read_header(src, 0) {
            Ok(Some(h)) if h.id == ebml::EBML => h,
            Ok(_) | Err(MkvError::Damaged(_)) => return Err(MkvError::NotMatroska),
            Err(e) => return Err(e),
        };
        let body = read_data(src, &h, 4096)?.ok_or(MkvError::NotMatroska)?;
        let mut doc_type = None;
        for (id, v) in children(&body) {
            match id {
                ebml::DOC_TYPE => doc_type = Some(ebml::string(v)),
                ebml::EBML_MAX_ID_LENGTH if ebml::uint(v) > 4 => {
                    return Err(MkvError::Unsupported(
                        "element IDs longer than 4 bytes".into(),
                    ))
                }
                ebml::EBML_MAX_SIZE_LENGTH if ebml::uint(v) > 8 => {
                    return Err(MkvError::Unsupported("sizes longer than 8 bytes".into()))
                }
                _ => {}
            }
        }
        let doc_type = doc_type.ok_or(MkvError::NotMatroska)?;
        if doc_type != "matroska" && doc_type != "webm" {
            return Err(MkvError::NotMatroska);
        }
        let mut pos = h.end_within(src.len());
        for _ in 0..64 {
            let Some(s) = read_header(src, pos)? else {
                break;
            };
            if s.id == ebml::SEGMENT {
                let seg_end = s.end_within(src.len());
                return Ok(Layout {
                    doc_type,
                    seg_data: s.data,
                    seg_end,
                    ..Layout::default()
                });
            }
            // Void, CRC-32 or anything else before the Segment is passed over.
            match s.size {
                Some(n) => pos = s.data.saturating_add(n),
                None => break,
            }
        }
        Err(damaged("no Segment"))
    }

    fn note<R: Read + Seek>(&mut self, src: &mut Src<R>, h: &Header) -> Result<()> {
        match h.id {
            ebml::SEEK_HEAD if !self.seek_heads.contains(&h.start) => {
                self.seek_heads.push(h.start);
                if let Some(b) = read_data(src, h, MAX_SMALL)? {
                    let base = self.seg_data;
                    self.seek.extend(
                        parse_seek_head(&b)
                            .into_iter()
                            .map(|(id, p)| (id, base.saturating_add(p))),
                    );
                }
            }
            ebml::INFO if self.info.is_none() => {
                if let Some(b) = read_data(src, h, MAX_SMALL)? {
                    self.info = Some(parse_info(&b));
                }
            }
            ebml::TRACKS if self.tracks.is_none() => {
                if let Some(b) = read_data(src, h, MAX_TRACKS)? {
                    self.tracks = Some(parse_tracks(&b));
                }
            }
            ebml::CUES if self.cues.is_none() => self.cues = Some(h.start),
            ebml::TAGS if !self.tags.contains(&h.start) => self.tags.push(h.start),
            ebml::ATTACHMENTS if !self.attachments.contains(&h.start) => {
                self.attachments.push(h.start)
            }
            ebml::CLUSTER if self.first_cluster.is_none_or(|c| h.start < c) => {
                self.first_cluster = Some(h.start);
            }
            _ => {}
        }
        Ok(())
    }

    /// Walks the level-1 elements from the Segment's start. Stops at the first Cluster unless
    /// `through_clusters` (then it hops over clusters of known size to find what follows).
    pub(crate) fn walk<R: Read + Seek>(
        &mut self,
        src: &mut Src<R>,
        through_clusters: bool,
    ) -> Result<()> {
        let mut pos = self.seg_data;
        for _ in 0..MAX_LEVEL1 {
            if pos >= self.seg_end {
                break;
            }
            let h = match read_header(src, pos) {
                Ok(Some(h)) => h,
                Ok(None) | Err(MkvError::Damaged(_)) => break,
                Err(e) => return Err(e),
            };
            if h.id == ebml::EBML || h.id == ebml::SEGMENT {
                break;
            }
            self.note(src, &h)?;
            if h.id == ebml::CLUSTER && !through_clusters {
                break;
            }
            match h.size {
                Some(s) => pos = h.data.saturating_add(s),
                None => break,
            }
        }
        // What the SeekHead points at (including a second SeekHead) that the walk did not see.
        let mut i = 0;
        while i < self.seek.len() {
            let (id, at) = self.seek[i];
            i += 1;
            if at >= self.seg_end
                || !matches!(
                    id,
                    ebml::SEEK_HEAD
                        | ebml::INFO
                        | ebml::TRACKS
                        | ebml::CUES
                        | ebml::TAGS
                        | ebml::ATTACHMENTS
                )
            {
                continue;
            }
            if let Ok(Some(h)) = read_header(src, at) {
                if h.id == id && self.seek_heads.len() < 16 {
                    self.note(src, &h)?;
                }
            }
        }
        Ok(())
    }
}

/// One block of the chosen track.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlockInfo {
    /// Absolute timestamp in Segment ticks (Cluster Timestamp plus the block's own offset),
    /// before CodecDelay is subtracted.
    pub timestamp: i64,
    /// Frames in the block (1 without lacing).
    pub frames: usize,
    /// BlockDuration (ticks), when in a BlockGroup that says.
    pub duration: Option<u64>,
    /// DiscardPadding in nanoseconds: positive at the end of the block, negative at its start.
    pub discard_padding_ns: i64,
    pub keyframe: bool,
}

#[derive(Clone, Copy)]
struct ClusterState {
    start: u64,
    end: Option<u64>,
    ts: i64,
}

/// Matroska/WebM demuxer for one audio track.
pub struct MkvDemuxer<R> {
    src: Src<R>,
    doc_type: String,
    seg_data: u64,
    seg_end: u64,
    info: SegmentInfo,
    tracks: Vec<TrackInfo>,
    track: usize,
    first_cluster: u64,
    /// Cue points: (ticks, absolute cluster offset).
    cues: Vec<(i64, u64)>,
    /// Clusters seen so far: (offset, timestamp), sorted by offset.
    clusters: Vec<(u64, i64)>,
    pos: u64,
    cluster: Option<ClusterState>,
    ended: bool,
    raw: Vec<u8>,
    data: Vec<u8>,
    frames: Vec<(usize, usize)>,
    damaged: u64,
}

impl<R: Read + Seek> MkvDemuxer<R> {
    /// Reads the file's structure and picks its audio track. [`MkvError::NotMatroska`] for
    /// other content.
    pub fn new(r: R) -> Result<Self> {
        let mut src = Src::new(r)?;
        let mut layout = Layout::open(&mut src)?;
        layout.walk(&mut src, false)?;
        let tracks = layout
            .tracks
            .take()
            .ok_or_else(|| damaged("no Tracks element"))?;
        let track =
            pick_audio(&tracks).ok_or_else(|| MkvError::Unsupported("no audio track".into()))?;
        if let Some(why) = &tracks[track].unreadable {
            return Err(MkvError::Unsupported(why.clone()));
        }
        let info = layout.info.take().unwrap_or_default();
        let first_cluster = layout.first_cluster.unwrap_or(layout.seg_end);
        let mut cues = Vec::new();
        if let Some(at) = layout.cues {
            if let Some(h) = read_header(&mut src, at).ok().flatten() {
                if let Some(b) = read_data(&mut src, &h, MAX_CUES)? {
                    cues = parse_cues(&b, tracks[track].number)
                        .into_iter()
                        .filter_map(|(t, p)| {
                            let abs = layout.seg_data.checked_add(p)?;
                            (abs < layout.seg_end).then_some((t, abs))
                        })
                        .collect();
                }
            }
        }
        let mut d = MkvDemuxer {
            src,
            doc_type: layout.doc_type,
            seg_data: layout.seg_data,
            seg_end: layout.seg_end,
            info,
            tracks,
            track,
            first_cluster,
            cues,
            clusters: Vec::new(),
            pos: first_cluster,
            cluster: None,
            ended: false,
            raw: Vec::new(),
            data: Vec::new(),
            frames: Vec::new(),
            damaged: 0,
        };
        if d.info.duration_ns().is_none() {
            if let Some(ticks) = d.estimate_end_ticks()? {
                d.info.duration = Some(ticks as f64);
                d.info.duration_estimated = true;
            }
        }
        Ok(d)
    }

    /// The end of the audio track's last block, in ticks from its first block: for a file that states
    /// no Duration (a recording cut short, a stream saved to disk). The last cluster is the last cue
    /// point's, or the last cluster start in the file's end; it alone is read, bounded, and the
    /// demuxer is left where it was. A block's length is its BlockDuration, else the track's
    /// DefaultDuration per frame, else nothing (the estimate is then short by one block).
    fn estimate_end_ticks(&mut self) -> Result<Option<i64>> {
        let Some(start) = self.last_cluster_start()? else {
            return Ok(None);
        };
        // The clusters noted while reading here would make the seek walk start at the last.
        let saved = (self.pos, self.cluster, self.ended, self.damaged);
        let known = std::mem::take(&mut self.clusters);
        self.pos = start;
        self.cluster = None;
        self.ended = false;
        let stop = start.saturating_add(ESTIMATE_BYTES);
        let mut last: Option<BlockInfo> = None;
        for _ in 0..ESTIMATE_BLOCKS {
            if self.pos > stop {
                break;
            }
            match self.next_block()? {
                Some(b) => {
                    if last.is_none_or(|l| b.timestamp >= l.timestamp) {
                        last = Some(b);
                    }
                }
                None => break,
            }
        }
        let last = match last {
            Some(b) => {
                self.rewind();
                self.next_block()?.map(|first| (first.timestamp, b))
            }
            None => None,
        };
        (self.pos, self.cluster, self.ended, self.damaged) = saved;
        self.clusters = known;
        let Some((origin, b)) = last else {
            return Ok(None);
        };
        let scale = self.info.timestamp_scale.max(1);
        let length = match b.duration {
            Some(ticks) => ticks as i64,
            None => self.tracks[self.track]
                .default_duration_ns
                .map_or(0, |ns| (ns.saturating_mul(b.frames as u64) / scale) as i64),
        };
        let start = b.timestamp.saturating_sub(origin);
        Ok(Some(start.saturating_add(length).max(0)))
    }

    /// Where the last cluster starts: the last Cluster ID in the file's last megabyte that reads
    /// as a cluster header, else the last cue point that is a cluster (the Cues may point at
    /// every few clusters only), else the last cluster start in a wider end.
    fn last_cluster_start(&mut self) -> Result<Option<u64>> {
        if let Some(at) = self.last_cluster_in(TAIL)? {
            return Ok(Some(at));
        }
        for &(_, at) in self.cues.iter().rev().take(4) {
            if matches!(read_header(&mut self.src, at), Ok(Some(h)) if h.id == ebml::CLUSTER) {
                return Ok(Some(at));
            }
        }
        self.last_cluster_in(TAIL_WIDE)
    }

    /// The last cluster start in the Segment's last `tail` bytes (never before the first).
    fn last_cluster_in(&mut self, tail: u64) -> Result<Option<u64>> {
        const ID: [u8; 4] = [0x1F, 0x43, 0xB6, 0x75];
        {
            let from = self.seg_end.saturating_sub(tail).max(self.first_cluster);
            let mut found = None;
            let mut pos = from;
            while pos + 4 <= self.seg_end {
                let w = self.src.peek(pos, 64 * 1024)?;
                if w.len() < 4 {
                    break;
                }
                let hits: Vec<u64> = w
                    .windows(4)
                    .enumerate()
                    .filter(|(_, x)| *x == ID)
                    .map(|(i, _)| pos + i as u64)
                    .collect();
                let step = (w.len() - 3) as u64;
                for at in hits {
                    if matches!(read_header(&mut self.src, at), Ok(Some(h)) if h.id == ebml::CLUSTER)
                    {
                        found = Some(at);
                    }
                }
                pos += step;
            }
            Ok(found)
        }
    }

    /// "matroska" or "webm".
    pub fn doc_type(&self) -> &str {
        &self.doc_type
    }

    pub fn info(&self) -> &SegmentInfo {
        &self.info
    }

    /// Every track of the file.
    pub fn tracks(&self) -> &[TrackInfo] {
        &self.tracks
    }

    /// The audio track being read.
    pub fn track(&self) -> &TrackInfo {
        &self.tracks[self.track]
    }

    /// True when the file has Cues for seeking.
    pub fn has_cues(&self) -> bool {
        !self.cues.is_empty()
    }

    /// Blocks skipped as damaged, and stretches of damage passed over looking for a Cluster.
    pub fn damaged(&self) -> u64 {
        self.damaged
    }

    pub fn file_len(&self) -> u64 {
        self.src.len()
    }

    /// Offset of the Segment's data (Cue and SeekHead positions count from it).
    pub fn segment_data_offset(&self) -> u64 {
        self.seg_data
    }

    /// Frame `i` of the block [`next_block`](Self::next_block) returned last.
    pub fn frame(&self, i: usize) -> &[u8] {
        self.frames
            .get(i)
            .and_then(|&(a, b)| self.data.get(a..b))
            .unwrap_or(&[])
    }

    /// Gives the underlying reader back.
    pub fn into_inner(self) -> R {
        self.src.into_inner()
    }

    fn note_cluster(&mut self, off: u64, ts: i64) {
        match self.clusters.binary_search_by_key(&off, |c| c.0) {
            Ok(i) => self.clusters[i].1 = ts,
            Err(i) => self.clusters.insert(i, (off, ts)),
        }
    }

    /// Damage: passes over bytes to the next Cluster ID after `from`.
    fn resync(&mut self, from: u64) -> Result<()> {
        self.damaged += 1;
        self.cluster = None;
        const ID: [u8; 4] = [0x1F, 0x43, 0xB6, 0x75];
        let mut pos = from.saturating_add(1);
        let stop = self.seg_end.min(from.saturating_add(RESYNC_BUDGET));
        while pos + 4 <= stop {
            let chunk = 64 * 1024;
            let w = self.src.peek(pos, chunk)?;
            if w.len() < 4 {
                break;
            }
            if let Some(i) = w.windows(4).position(|x| x == ID) {
                let at = pos + i as u64;
                if let Ok(Some(h)) = read_header(&mut self.src, at) {
                    if h.id == ebml::CLUSTER {
                        self.pos = at;
                        return Ok(());
                    }
                }
                pos = at + 1;
            } else {
                pos += (w.len() - 3) as u64;
            }
        }
        self.ended = true;
        Ok(())
    }

    /// The next block of the audio track; `Ok(None)` at the end of the Segment.
    pub fn next_block(&mut self) -> Result<Option<BlockInfo>> {
        loop {
            if self.ended {
                return Ok(None);
            }
            let limit = match &self.cluster {
                Some(c) => c.end.unwrap_or(self.seg_end),
                None => self.seg_end,
            };
            if self.pos >= limit {
                if self.cluster.take().is_some() {
                    continue;
                }
                self.ended = true;
                return Ok(None);
            }
            let h = match read_header(&mut self.src, self.pos) {
                Ok(Some(h)) => h,
                Ok(None) => {
                    self.ended = true;
                    return Ok(None);
                }
                Err(MkvError::Damaged(_)) => {
                    self.resync(self.pos)?;
                    continue;
                }
                Err(e) => return Err(e),
            };
            let Some(mut c) = self.cluster else {
                match h.id {
                    ebml::CLUSTER => {
                        self.cluster = Some(ClusterState {
                            start: h.start,
                            end: h.size.map(|s| h.data.saturating_add(s).min(self.seg_end)),
                            ts: 0,
                        });
                        self.pos = h.data;
                    }
                    // A second Segment (a chained file) is not followed.
                    ebml::EBML | ebml::SEGMENT => self.ended = true,
                    _ => match h.size {
                        Some(s) if !h.overruns(self.seg_end) => self.pos = h.data + s,
                        Some(_) => self.resync(h.start)?,
                        None => self.ended = true,
                    },
                }
                continue;
            };
            if c.end.is_none()
                && (ebml::LEVEL1.contains(&h.id) || h.id == ebml::EBML || h.id == ebml::SEGMENT)
            {
                // An unknown-size Cluster ends at the next element of its level or higher.
                self.cluster = None;
                continue;
            }
            let Some(size) = h.size.filter(|_| !h.overruns(limit)) else {
                self.resync(h.start)?;
                continue;
            };
            self.pos = h.data + size;
            match h.id {
                ebml::TIMESTAMP if size <= 8 => {
                    let mut b = [0u8; 8];
                    self.src.read_at(h.data, &mut b[..size as usize])?;
                    c.ts = ebml::uint(&b[..size as usize]) as i64;
                    self.cluster = Some(c);
                    self.note_cluster(c.start, c.ts);
                }
                ebml::SIMPLE_BLOCK | ebml::BLOCK_GROUP => {
                    if size > MAX_BLOCK + 4096 {
                        self.damaged += 1;
                        continue;
                    }
                    self.raw.resize(size as usize, 0);
                    self.src.read_at(h.data, &mut self.raw)?;
                    let got = if h.id == ebml::SIMPLE_BLOCK {
                        self.parse_block(0, size as usize, None, 0)
                    } else {
                        self.parse_group()
                    };
                    match got {
                        Some(Ok(b)) => return Ok(Some(b)),
                        Some(Err(())) => self.damaged += 1,
                        None => {}
                    }
                }
                _ => {}
            }
        }
    }

    fn parse_group(&mut self) -> Option<std::result::Result<BlockInfo, ()>> {
        let mut block = None;
        let mut duration = None;
        let mut discard = 0i64;
        for (id, v) in children(&self.raw) {
            // `children` hands out slices of `raw`: their offsets are recovered from pointers'
            // distance, which needs no unsafe code.
            let at = v.as_ptr() as usize - self.raw.as_ptr() as usize;
            match id {
                ebml::BLOCK if block.is_none() => block = Some((at, v.len())),
                ebml::BLOCK_DURATION => duration = Some(ebml::uint(v)),
                ebml::DISCARD_PADDING => discard = ebml::int(v),
                _ => {}
            }
        }
        let (at, len) = block?;
        self.parse_block(at, at + len, duration, discard)
    }

    /// Parses the block in `raw[a..b]`. `None` for another track's block; `Some(Err(()))` when
    /// damaged.
    fn parse_block(
        &mut self,
        a: usize,
        b: usize,
        duration: Option<u64>,
        discard_padding_ns: i64,
    ) -> Option<std::result::Result<BlockInfo, ()>> {
        let c = self.cluster?;
        let raw = self.raw.get(a..b)?;
        let Some((number, n)) = ebml::parse_vint(raw) else {
            return Some(Err(()));
        };
        if number != self.tracks[self.track].number {
            return None;
        }
        let Some(head) = raw.get(n..n + 3) else {
            return Some(Err(()));
        };
        let rel = i16::from_be_bytes([head[0], head[1]]) as i64;
        let flags = head[2];
        let body = &raw[n + 3..];
        let mut sizes: Vec<usize> = Vec::new();
        let payload = match split_lacing(flags, body, &mut sizes) {
            Some(p) => p,
            None => return Some(Err(())),
        };
        let prefix = &self.tracks[self.track].header_stripping;
        // Put back before every frame, of which there may be 256 with nothing in them: together
        // no longer than a block may be. Real ones are a few bytes.
        let whole = (prefix.len() as u64)
            .saturating_mul(sizes.len() as u64)
            .saturating_add(body.len() as u64);
        if whole > MAX_BLOCK {
            return Some(Err(()));
        }
        self.data.clear();
        self.frames.clear();
        let mut at = 0usize;
        let base = payload;
        for &s in &sizes {
            let f = &body[base + at..base + at + s];
            let start = self.data.len();
            self.data.extend_from_slice(prefix);
            self.data.extend_from_slice(f);
            self.frames.push((start, self.data.len()));
            at += s;
        }
        Some(Ok(BlockInfo {
            timestamp: c.ts.saturating_add(rel),
            frames: self.frames.len(),
            duration,
            discard_padding_ns,
            keyframe: flags & 0x80 != 0,
        }))
    }

    /// Moves so that the next block is the first of the cluster that starts at or before
    /// `ticks` (from the Cues, else from the clusters' own timestamps). Returns true when that
    /// is the first cluster: decoding then starts exactly as from the beginning.
    pub fn seek(&mut self, ticks: i64) -> Result<bool> {
        let mut start = self.first_cluster;
        let mut from_cues = false;
        if !self.cues.is_empty() {
            let i = self.cues.partition_point(|c| c.0 <= ticks);
            if i > 0 {
                let at = self.cues[i - 1].1;
                if matches!(read_header(&mut self.src, at), Ok(Some(h)) if h.id == ebml::CLUSTER) {
                    start = at;
                    from_cues = true;
                }
            }
            if i == 0 {
                from_cues = true;
            }
        }
        if !from_cues {
            self.scan_clusters(ticks)?;
            if let Some(&(off, _)) = self.clusters.iter().rev().find(|c| c.1 <= ticks) {
                start = off;
            }
        }
        self.pos = start;
        self.cluster = None;
        self.ended = false;
        Ok(start <= self.first_cluster)
    }

    /// Back to the first block.
    pub fn rewind(&mut self) {
        self.pos = self.first_cluster;
        self.cluster = None;
        self.ended = false;
    }

    /// Walks cluster headers forward from the last one known until one starts after `ticks`,
    /// noting each cluster's timestamp. Clusters of unknown size are walked child by child.
    fn scan_clusters(&mut self, ticks: i64) -> Result<()> {
        if self.clusters.last().is_some_and(|c| c.1 > ticks) {
            return Ok(());
        }
        let mut pos = self.clusters.last().map_or(self.first_cluster, |c| c.0);
        for _ in 0..MAX_LEVEL1 {
            if pos >= self.seg_end {
                break;
            }
            let Ok(Some(h)) = read_header(&mut self.src, pos) else {
                break;
            };
            if h.id == ebml::EBML || h.id == ebml::SEGMENT {
                break;
            }
            if h.id != ebml::CLUSTER {
                match h.size {
                    Some(s) if !h.overruns(self.seg_end) => {
                        pos = h.data + s;
                        continue;
                    }
                    _ => break,
                }
            }
            let end = h.size.map(|s| h.data.saturating_add(s).min(self.seg_end));
            let mut p = h.data;
            let mut ts = None;
            let limit = end.unwrap_or(self.seg_end);
            // Children: the Timestamp, and for an unknown size the end of the cluster.
            loop {
                if p >= limit || (ts.is_some() && end.is_some()) {
                    break;
                }
                let Ok(Some(ch)) = read_header(&mut self.src, p) else {
                    break;
                };
                if end.is_none() && (ebml::LEVEL1.contains(&ch.id) || ch.id == ebml::EBML) {
                    break;
                }
                let Some(s) = ch.size.filter(|_| !ch.overruns(limit)) else {
                    break;
                };
                if ch.id == ebml::TIMESTAMP && s <= 8 {
                    let mut b = [0u8; 8];
                    self.src.read_at(ch.data, &mut b[..s as usize])?;
                    ts = Some(ebml::uint(&b[..s as usize]) as i64);
                }
                p = ch.data + s;
            }
            let ts = ts.unwrap_or(0);
            self.note_cluster(h.start, ts);
            if ts > ticks {
                break;
            }
            let next = end.unwrap_or(p);
            if next <= pos {
                break;
            }
            pos = next;
        }
        Ok(())
    }
}

/// Splits a block's data after its 4-byte header by lacing (flags bits 1-2). Fills `sizes` and
/// returns where the first frame starts in `body`; `None` when the lacing is damaged.
fn split_lacing(flags: u8, body: &[u8], sizes: &mut Vec<usize>) -> Option<usize> {
    sizes.clear();
    let lacing = (flags >> 1) & 3;
    if lacing == 0 {
        sizes.push(body.len());
        return Some(0);
    }
    let count = *body.first()? as usize + 1;
    debug_assert!(count <= MAX_LACED);
    let mut at = 1usize;
    match lacing {
        // Xiph: each size but the last as a run of 255s and a final byte below 255.
        1 => {
            for _ in 0..count - 1 {
                let mut s = 0usize;
                loop {
                    let b = *body.get(at)? as usize;
                    at += 1;
                    s += b;
                    if b != 255 {
                        break;
                    }
                }
                sizes.push(s);
            }
        }
        // Fixed: equal sizes.
        2 => {
            let rest = body.len() - at;
            if !rest.is_multiple_of(count) {
                return None;
            }
            sizes.extend(std::iter::repeat_n(rest / count, count));
            return Some(at);
        }
        // One frame is the last one, whose size is never written.
        _ if count == 1 => {}
        // EBML: the first size, then signed differences.
        _ => {
            let (first, n) = ebml::parse_vint(body.get(at..)?)?;
            at += n;
            let mut prev = i64::try_from(first).ok()?;
            sizes.push(first as usize);
            for _ in 1..count - 1 {
                let (raw, n) = ebml::parse_vint(body.get(at..)?)?;
                at += n;
                let bias = (1i64 << (7 * n as u32 - 1)) - 1;
                prev = prev.checked_add(raw as i64 - bias)?;
                if prev < 0 {
                    return None;
                }
                sizes.push(prev as usize);
            }
        }
    }
    let used: usize = sizes.iter().try_fold(0usize, |a, &s| a.checked_add(s))?;
    let rest = body.len().checked_sub(at)?.checked_sub(used)?;
    sizes.push(rest);
    Some(at)
}

#[cfg(test)]
mod lacing_tests {
    use super::split_lacing;

    #[test]
    fn three_lacings() {
        let mut s = Vec::new();
        // Xiph: 3 frames of 300, 2 and the rest (4).
        let mut b = vec![2, 255, 45, 2];
        b.extend(vec![0u8; 306]);
        assert_eq!(split_lacing(0x02, &b, &mut s), Some(4));
        assert_eq!(s, vec![300, 2, 4]);
        // Fixed: 2 frames of 3.
        assert_eq!(split_lacing(0x04, &[1, 0, 0, 0, 0, 0, 0], &mut s), Some(1));
        assert_eq!(s, vec![3, 3]);
        assert_eq!(split_lacing(0x04, &[1, 0, 0, 0], &mut s), None);
        // EBML: 3 frames: 5, then 0xBD (61 - 63 = -2) gives 3, then the rest.
        let mut b = vec![2, 0x85, 0xBD];
        b.extend(vec![0u8; 5 + 3 + 7]);
        assert_eq!(split_lacing(0x06, &b, &mut s), Some(3));
        assert_eq!(s, vec![5, 3, 7]);
        // One frame alone: no size is written for it.
        for flags in [0x02, 0x04, 0x06] {
            assert_eq!(split_lacing(flags, &[0, 0x81, 9, 9], &mut s), Some(1));
            assert_eq!(s, vec![3]);
        }
        // Sizes past the data.
        assert_eq!(split_lacing(0x06, &[2, 0x85, 0xBD, 0], &mut s), None);
        assert_eq!(split_lacing(0x02, &[3, 255, 255], &mut s), None);
    }
}
