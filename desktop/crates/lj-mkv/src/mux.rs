// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! A small Matroska writer for tests (this crate's and the decoders'): one audio track, packets
//! given with their timestamps, every lacing, BlockGroups with DiscardPadding, Cues and a
//! SeekHead or not, unknown-size Segment and Clusters, 8-byte sizes, Tags and attachments, and
//! a decoy video track whose blocks are interleaved with the audio's. Not used by the app.

use crate::ebml;

/// The audio track to write.
#[derive(Clone, Debug)]
pub struct MuxTrack {
    pub number: u64,
    pub uid: u64,
    pub codec_id: String,
    pub codec_private: Vec<u8>,
    pub rate: f64,
    pub output_rate: Option<f64>,
    pub channels: u64,
    pub bit_depth: Option<u64>,
    pub codec_delay_ns: u64,
    pub seek_preroll_ns: u64,
    /// DefaultDuration, when set.
    pub default_duration_ns: Option<u64>,
    /// Written as ContentCompression algorithm 3 and stripped from every frame.
    pub header_stripping: Vec<u8>,
}

impl MuxTrack {
    pub fn audio(codec_id: &str, codec_private: Vec<u8>, rate: f64, channels: u64) -> Self {
        MuxTrack {
            number: 2,
            uid: 0xA0D1_0001,
            codec_id: codec_id.into(),
            codec_private,
            rate,
            output_rate: None,
            channels,
            bit_depth: None,
            codec_delay_ns: 0,
            seek_preroll_ns: 0,
            default_duration_ns: None,
            header_stripping: Vec::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lacing {
    None,
    Xiph,
    Fixed,
    Ebml,
}

/// One packet (frame) with its timestamp.
#[derive(Clone, Debug, Default)]
pub struct MuxPacket {
    pub ts_ns: i64,
    pub data: Vec<u8>,
    /// Written in a BlockGroup of its own when not 0.
    pub discard_padding_ns: i64,
}

/// A Tag: Targets and (name, value, nested (name, value)) SimpleTags.
#[derive(Clone, Debug, Default)]
pub struct MuxTag {
    pub target_type_value: Option<u64>,
    pub track_uid: Option<u64>,
    #[allow(clippy::type_complexity)]
    pub simple: Vec<(String, String, Vec<(String, String)>)>,
}

impl MuxTag {
    pub fn new(target: Option<u64>, pairs: &[(&str, &str)]) -> Self {
        MuxTag {
            target_type_value: target,
            track_uid: None,
            simple: pairs
                .iter()
                .map(|(n, v)| (n.to_string(), v.to_string(), Vec::new()))
                .collect(),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct MuxAttachment {
    pub name: String,
    pub mime: String,
    pub data: Vec<u8>,
}

#[derive(Clone, Debug)]
pub struct Options {
    pub timestamp_scale: u64,
    pub lacing: Lacing,
    /// Packets per block when lacing.
    pub per_block: usize,
    /// Longest stretch of one cluster, in nanoseconds.
    pub cluster_ns: u64,
    pub cues: bool,
    pub seek_head: bool,
    pub unknown_sizes: bool,
    /// Every size written in 8 bytes.
    pub wide_sizes: bool,
    pub doc_type: String,
    pub duration_ns: Option<u64>,
    pub title: Option<String>,
    pub tags: Vec<MuxTag>,
    pub attachments: Vec<MuxAttachment>,
    /// A video track (number 1) whose blocks come before each audio block.
    pub decoy_video: bool,
    /// Every block in a BlockGroup.
    pub block_groups: bool,
    /// Void elements between level-1 elements and inside clusters.
    pub voids: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            timestamp_scale: 1_000_000,
            lacing: Lacing::None,
            per_block: 1,
            cluster_ns: 1_000_000_000,
            cues: true,
            seek_head: true,
            unknown_sizes: false,
            wide_sizes: false,
            doc_type: "matroska".into(),
            duration_ns: None,
            title: None,
            tags: Vec::new(),
            attachments: Vec::new(),
            decoy_video: false,
            block_groups: false,
            voids: false,
        }
    }
}

fn id_bytes(id: u32) -> Vec<u8> {
    let b = id.to_be_bytes();
    let n = if id >= 1 << 24 {
        4
    } else if id >= 1 << 16 {
        3
    } else if id >= 1 << 8 {
        2
    } else {
        1
    };
    b[4 - n..].to_vec()
}

/// A size as a VINT: the shortest form, or 8 bytes when `wide`.
pub fn size_bytes(v: u64, wide: bool) -> Vec<u8> {
    let mut n = 1;
    while n < 8 && v >= (1u64 << (7 * n)) - 1 {
        n += 1;
    }
    if wide {
        n = 8;
    }
    let marked = v | (1u64 << (7 * n));
    marked.to_be_bytes()[8 - n..].to_vec()
}

const UNKNOWN: [u8; 8] = [0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF];

pub fn el(id: u32, body: &[u8], wide: bool) -> Vec<u8> {
    let mut v = id_bytes(id);
    v.extend(size_bytes(body.len() as u64, wide));
    v.extend_from_slice(body);
    v
}

fn uint_body(v: u64) -> Vec<u8> {
    let b = v.to_be_bytes();
    let skip = (v.leading_zeros() / 8).min(7) as usize;
    b[skip..].to_vec()
}

pub fn uint_el(id: u32, v: u64, wide: bool) -> Vec<u8> {
    el(id, &uint_body(v), wide)
}

fn uint8_el(id: u32, v: u64, wide: bool) -> Vec<u8> {
    el(id, &v.to_be_bytes(), wide)
}

fn float_el(id: u32, v: f64, wide: bool) -> Vec<u8> {
    el(id, &v.to_be_bytes(), wide)
}

fn str_el(id: u32, v: &str, wide: bool) -> Vec<u8> {
    el(id, v.as_bytes(), wide)
}

fn lace(lacing: Lacing, frames: &[&[u8]]) -> (u8, Vec<u8>) {
    let mut lacing = lacing;
    if frames.len() == 1 {
        lacing = Lacing::None;
    }
    if lacing == Lacing::Fixed && frames.iter().any(|f| f.len() != frames[0].len()) {
        lacing = Lacing::Ebml;
    }
    let mut out = Vec::new();
    let flag = match lacing {
        Lacing::None => 0,
        Lacing::Xiph => {
            out.push((frames.len() - 1) as u8);
            for f in &frames[..frames.len() - 1] {
                let mut s = f.len();
                while s >= 255 {
                    out.push(255);
                    s -= 255;
                }
                out.push(s as u8);
            }
            0x02
        }
        Lacing::Fixed => {
            out.push((frames.len() - 1) as u8);
            0x04
        }
        Lacing::Ebml => {
            out.push((frames.len() - 1) as u8);
            out.extend(size_bytes(frames[0].len() as u64, false));
            for w in frames[..frames.len() - 1].windows(2) {
                let d = w[1].len() as i64 - w[0].len() as i64;
                let mut n = 1u32;
                while n < 8 && d.unsigned_abs() as i64 > (1i64 << (7 * n - 1)) - 2 {
                    n += 1;
                }
                let raw = (d + (1i64 << (7 * n - 1)) - 1) as u64 | (1u64 << (7 * n));
                out.extend_from_slice(&raw.to_be_bytes()[8 - n as usize..]);
            }
            0x06
        }
    };
    for f in frames {
        out.extend_from_slice(f);
    }
    (flag, out)
}

fn block_body(track: u64, rel: i16, flags: u8, laced: &[u8]) -> Vec<u8> {
    let mut b = size_bytes(track, false);
    b.extend(rel.to_be_bytes());
    b.push(flags);
    b.extend_from_slice(laced);
    b
}

/// Writes the file.
pub fn mux(track: &MuxTrack, packets: &[MuxPacket], o: &Options) -> Vec<u8> {
    let w = o.wide_sizes;
    let ticks = |ns: i64| -> i64 {
        let s = o.timestamp_scale as i64;
        (ns + s / 2).div_euclid(s)
    };
    let mut ebml_head = uint_el(0x4286, 1, w);
    ebml_head.extend(uint_el(0x42F7, 1, w));
    ebml_head.extend(uint_el(ebml::EBML_MAX_ID_LENGTH, 4, w));
    ebml_head.extend(uint_el(ebml::EBML_MAX_SIZE_LENGTH, 8, w));
    ebml_head.extend(str_el(ebml::DOC_TYPE, &o.doc_type, w));
    ebml_head.extend(uint_el(0x4287, 4, w));
    ebml_head.extend(uint_el(0x4285, 2, w));
    let mut file = el(ebml::EBML, &ebml_head, w);

    // Info and Tracks.
    let mut info = uint_el(ebml::TIMESTAMP_SCALE, o.timestamp_scale, w);
    if let Some(d) = o.duration_ns {
        info.extend(float_el(
            ebml::DURATION,
            d as f64 / o.timestamp_scale as f64,
            w,
        ));
    }
    if let Some(t) = &o.title {
        info.extend(str_el(ebml::TITLE, t, w));
    }
    info.extend(str_el(0x4D80, "lj-mkv test muxer", w));
    let info = el(ebml::INFO, &info, w);
    let mut tracks = Vec::new();
    if o.decoy_video {
        let mut v = uint_el(ebml::TRACK_NUMBER, 1, w);
        v.extend(uint_el(ebml::TRACK_UID, 77, w));
        v.extend(uint_el(ebml::TRACK_TYPE, 1, w));
        v.extend(str_el(ebml::CODEC_ID, "V_UNCOMPRESSED", w));
        tracks.extend(el(ebml::TRACK_ENTRY, &v, w));
    }
    let mut a = uint_el(ebml::TRACK_NUMBER, track.number, w);
    a.extend(uint_el(ebml::TRACK_UID, track.uid, w));
    a.extend(uint_el(ebml::TRACK_TYPE, 2, w));
    a.extend(str_el(ebml::CODEC_ID, &track.codec_id, w));
    if !track.codec_private.is_empty() {
        a.extend(el(ebml::CODEC_PRIVATE, &track.codec_private, w));
    }
    if track.codec_delay_ns > 0 {
        a.extend(uint_el(ebml::CODEC_DELAY, track.codec_delay_ns, w));
    }
    if track.seek_preroll_ns > 0 {
        a.extend(uint_el(ebml::SEEK_PRE_ROLL, track.seek_preroll_ns, w));
    }
    if let Some(d) = track.default_duration_ns {
        a.extend(uint_el(ebml::DEFAULT_DURATION, d, w));
    }
    if !track.header_stripping.is_empty() {
        let mut comp = uint_el(ebml::CONTENT_COMP_ALGO, 3, w);
        comp.extend(el(ebml::CONTENT_COMP_SETTINGS, &track.header_stripping, w));
        let enc = el(ebml::CONTENT_COMPRESSION, &comp, w);
        a.extend(el(
            ebml::CONTENT_ENCODINGS,
            &el(ebml::CONTENT_ENCODING, &enc, w),
            w,
        ));
    }
    let mut audio = float_el(ebml::SAMPLING_FREQUENCY, track.rate, w);
    if let Some(r) = track.output_rate {
        audio.extend(float_el(ebml::OUTPUT_SAMPLING_FREQUENCY, r, w));
    }
    audio.extend(uint_el(ebml::CHANNELS, track.channels, w));
    if let Some(b) = track.bit_depth {
        audio.extend(uint_el(ebml::BIT_DEPTH, b, w));
    }
    a.extend(el(ebml::AUDIO, &audio, w));
    tracks.extend(el(ebml::TRACK_ENTRY, &a, w));
    let tracks = el(ebml::TRACKS, &tracks, w);

    let attachments = if o.attachments.is_empty() {
        Vec::new()
    } else {
        let mut v = Vec::new();
        for (i, at) in o.attachments.iter().enumerate() {
            let mut f = str_el(ebml::FILE_NAME, &at.name, w);
            f.extend(str_el(ebml::FILE_MEDIA_TYPE, &at.mime, w));
            f.extend(el(ebml::FILE_DATA, &at.data, w));
            f.extend(uint_el(ebml::FILE_UID, i as u64 + 1, w));
            v.extend(el(ebml::ATTACHED_FILE, &f, w));
        }
        el(ebml::ATTACHMENTS, &v, w)
    };

    let tags = if o.tags.is_empty() {
        Vec::new()
    } else {
        let mut v = Vec::new();
        for t in &o.tags {
            let mut targets = Vec::new();
            if let Some(tt) = t.target_type_value {
                targets.extend(uint_el(ebml::TARGET_TYPE_VALUE, tt, w));
            }
            if let Some(u) = t.track_uid {
                targets.extend(uint_el(ebml::TAG_TRACK_UID, u, w));
            }
            let mut tag = el(ebml::TARGETS, &targets, w);
            for (name, value, nested) in &t.simple {
                let mut s = str_el(ebml::TAG_NAME, name, w);
                s.extend(str_el(ebml::TAG_STRING, value, w));
                for (n2, v2) in nested {
                    let mut c = str_el(ebml::TAG_NAME, n2, w);
                    c.extend(str_el(ebml::TAG_STRING, v2, w));
                    s.extend(el(ebml::SIMPLE_TAG, &c, w));
                }
                tag.extend(el(ebml::SIMPLE_TAG, &s, w));
            }
            v.extend(el(ebml::TAG, &tag, w));
        }
        el(ebml::TAGS, &v, w)
    };

    // Clusters: (timestamp, bytes).
    let mut clusters: Vec<(i64, Vec<u8>)> = Vec::new();
    let mut cur: Option<(i64, Vec<u8>)> = None;
    let span = ticks(o.cluster_ns as i64).clamp(1, 32_000);
    let mut i = 0;
    while i < packets.len() {
        let t0 = ticks(packets[i].ts_ns);
        let mut n = 1;
        if o.lacing != Lacing::None && packets[i].discard_padding_ns == 0 {
            while n < o.per_block.clamp(1, 256)
                && i + n < packets.len()
                && packets[i + n].discard_padding_ns == 0
                && ticks(packets[i + n].ts_ns) - t0 < span
            {
                n += 1;
            }
        }
        let new_cluster = match &cur {
            None => true,
            Some((ct, _)) => t0 - ct >= span || t0 < *ct,
        };
        if new_cluster {
            if let Some(c) = cur.take() {
                clusters.push(c);
            }
            let mut body = uint_el(ebml::TIMESTAMP, t0.max(0) as u64, w);
            if o.voids {
                body.extend(el(ebml::VOID, &[0; 3], w));
            }
            cur = Some((t0.max(0), body));
        }
        let (ct, body) = cur.as_mut().unwrap();
        let rel = (t0 - *ct) as i16;
        if o.decoy_video {
            body.extend(el(
                ebml::SIMPLE_BLOCK,
                &block_body(1, rel, 0x80, &[0xEE; 37]),
                w,
            ));
        }
        let strip = track.header_stripping.len();
        let frames: Vec<&[u8]> = packets[i..i + n]
            .iter()
            .map(|p| &p.data[strip.min(p.data.len())..])
            .collect();
        let (flag, laced) = lace(o.lacing, &frames);
        let dp = packets[i].discard_padding_ns;
        if o.block_groups || dp != 0 {
            let mut g = el(ebml::BLOCK, &block_body(track.number, rel, flag, &laced), w);
            if dp != 0 {
                let b = dp.to_be_bytes();
                g.extend(el(ebml::DISCARD_PADDING, &b, w));
            }
            body.extend(el(ebml::BLOCK_GROUP, &g, w));
        } else {
            body.extend(el(
                ebml::SIMPLE_BLOCK,
                &block_body(track.number, rel, 0x80 | flag, &laced),
                w,
            ));
        }
        i += n;
    }
    if let Some(c) = cur.take() {
        clusters.push(c);
    }
    let cluster_bytes: Vec<Vec<u8>> = clusters
        .iter()
        .map(|(_, b)| {
            if o.unknown_sizes {
                let mut v = id_bytes(ebml::CLUSTER);
                v.extend(UNKNOWN);
                v.extend_from_slice(b);
                v
            } else {
                el(ebml::CLUSTER, b, w)
            }
        })
        .collect();

    // Layout: SeekHead, [Void], Info, Tracks, Attachments, Clusters, Cues, Tags.
    let seek_entry = |id: u32, pos: u64| {
        let mut s = el(ebml::SEEK_ID, &id_bytes(id), w);
        s.extend(uint8_el(ebml::SEEK_POSITION, pos, w));
        el(ebml::SEEK, &s, w)
    };
    let seek_ids: Vec<u32> = [
        Some(ebml::INFO),
        Some(ebml::TRACKS),
        (!attachments.is_empty()).then_some(ebml::ATTACHMENTS),
        o.cues.then_some(ebml::CUES),
        (!tags.is_empty()).then_some(ebml::TAGS),
    ]
    .into_iter()
    .flatten()
    .collect();
    let seek_len = if o.seek_head {
        let body: Vec<u8> = seek_ids.iter().flat_map(|&id| seek_entry(id, 0)).collect();
        el(ebml::SEEK_HEAD, &body, w).len()
    } else {
        0
    };
    let void = if o.voids {
        el(ebml::VOID, &[0; 20], w)
    } else {
        Vec::new()
    };
    let info_at = (seek_len + void.len()) as u64;
    let tracks_at = info_at + info.len() as u64;
    let attach_at = tracks_at + tracks.len() as u64;
    let mut pos = attach_at + attachments.len() as u64;
    let mut cluster_at = Vec::new();
    for c in &cluster_bytes {
        cluster_at.push(pos);
        pos += c.len() as u64;
        if o.voids {
            pos += void.len() as u64;
        }
    }
    let cues = if o.cues {
        let mut v = Vec::new();
        for ((t, _), at) in clusters.iter().zip(&cluster_at) {
            let mut tp = uint_el(ebml::CUE_TRACK, track.number, w);
            tp.extend(uint_el(ebml::CUE_CLUSTER_POSITION, *at, w));
            let mut cp = uint_el(ebml::CUE_TIME, *t as u64, w);
            cp.extend(el(ebml::CUE_TRACK_POSITIONS, &tp, w));
            v.extend(el(ebml::CUE_POINT, &cp, w));
        }
        el(ebml::CUES, &v, w)
    } else {
        Vec::new()
    };
    let cues_at = pos;
    let tags_at = cues_at + cues.len() as u64;
    let mut seg = Vec::new();
    if o.seek_head {
        let body: Vec<u8> = seek_ids
            .iter()
            .flat_map(|&id| {
                let p = match id {
                    ebml::INFO => info_at,
                    ebml::TRACKS => tracks_at,
                    ebml::ATTACHMENTS => attach_at,
                    ebml::CUES => cues_at,
                    _ => tags_at,
                };
                seek_entry(id, p)
            })
            .collect();
        seg.extend(el(ebml::SEEK_HEAD, &body, w));
    }
    seg.extend(&void);
    seg.extend(info);
    seg.extend(tracks);
    seg.extend(attachments);
    for c in cluster_bytes {
        seg.extend(c);
        if o.voids {
            seg.extend(&void);
        }
    }
    seg.extend(cues);
    seg.extend(tags);
    if o.unknown_sizes {
        file.extend(id_bytes(ebml::SEGMENT));
        file.extend(UNKNOWN);
        file.extend(seg);
    } else {
        file.extend(el(ebml::SEGMENT, &seg, w));
    }
    file
}
