// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The codec side: one adapter per Matroska CodecID (RFC 9559's codec mapping and the CELLAR
//! codec specifications), each over a decoder the app already has, all speaking
//! [`PacketCodec`].

use lj_codec_aac::reader::{LC_WARMUP, SBR_WARMUP, TRIAL_PACKETS};
use lj_codec_aac::MAX_OUTPUT;
use lj_codec_opus::multistream::MultistreamDecoder;
use lj_codec_opus::OpusHead;
use lj_codecs::pcm::Encoding;
use lj_core::{ChannelLayout, Error, Result};
use lj_mkv::TrackInfo;

/// What the engine needs from a codec.
pub(crate) trait PacketCodec: Send {
    fn rate(&self) -> u32;
    fn channels(&self) -> usize;
    /// Where the output channels play, in the canonical order the decode gives them: the
    /// conventional layout for the count unless the codec's own configuration says otherwise.
    fn layout(&self) -> ChannelLayout {
        ChannelLayout::default_for(self.channels() as u16)
    }
    /// Decodes one frame (packet) and replaces `out` with its samples, interleaved in the
    /// conventional channel order. Returns the sample frames in `out`. A damaged packet gives
    /// silence of its length where the codec knows the length, and nothing otherwise.
    fn decode(&mut self, pkt: &[u8], out: &mut Vec<f32>) -> usize;
    /// Forgets all state carried from packet to packet (after a seek).
    fn reset(&mut self);
    /// Every packet's start, counted from the first packet, is a multiple of this: block
    /// timestamps (rounded to the TimestampScale) are snapped to it. 0 = learn it from the
    /// first packet ([`PacketCodec::frames_of`]).
    fn grid(&self) -> u64;
    /// Packets to decode and drop after a reset before the output is the stream's own.
    fn warmup(&self) -> usize;
    /// Whether what was decoded since the last reset lacks a header the next packet needs to
    /// sound right (HE-AAC: the high band's, the stereo image's).
    fn waiting_for_header(&self) -> bool {
        false
    }
    /// The longest packet in samples, for the seek margin.
    fn max_packet(&self) -> u64;
    /// The length of a packet in samples without decoding it, when the codec can tell.
    fn frames_of(&self, _pkt: &[u8]) -> Option<u64> {
        None
    }
    /// The samples [`decode`](PacketCodec::decode) gives for `pkt`, told without decoding it
    /// (the packet's own header, the codec's fixed frame), `None` when the codec cannot tell.
    /// `state` carries what a length depends on from the packet before; it starts at 0, as
    /// after a reset.
    fn scan_len(&self, pkt: &[u8], _state: &mut u64) -> Option<u64> {
        self.frames_of(pkt)
    }
    /// The position of the packet just decoded, when the packet itself says it (FLAC frame
    /// headers), counted from the track's first packet. Negative when the numbers started
    /// again lower.
    fn exact_position(&self) -> Option<i64> {
        None
    }
}

fn unsupported(what: impl Into<String>) -> Error {
    Error::Unsupported(format!("Matroska: {}", what.into()))
}

fn rate_of(t: &TrackInfo) -> Result<u32> {
    let r = t.sampling_frequency;
    if !(r.is_finite() && (1.0..=1_536_000.0).contains(&r)) {
        return Err(unsupported(format!("sampling frequency {r}")));
    }
    Ok(r.round() as u32)
}

fn channels_of(t: &TrackInfo) -> Result<usize> {
    match t.channels {
        1..=8 => Ok(t.channels as usize),
        n => Err(unsupported(format!("{n} channels"))),
    }
}

/// Builds the codec for the track. `first` gives the track's first packets, for codecs that
/// must see audio to know their output format (AAC with implicit SBR).
pub(crate) fn codec_for(t: &TrackInfo, first: &[Vec<u8>]) -> Result<Box<dyn PacketCodec>> {
    let id = t.codec_id.as_str();
    match id {
        "A_OPUS" => Ok(Box::new(Opus::new(t)?)),
        "A_VORBIS" => Ok(Box::new(Vorbis::new(t)?)),
        "A_FLAC" => Ok(Box::new(Flac::new(t, first)?)),
        "A_ALAC" => Ok(Box::new(Alac::new(t)?)),
        "A_MPEG/L3" | "A_MPEG/L2" | "A_MPEG/L1" => Ok(Box::new(Mpeg::new(t)?)),
        "A_PCM/INT/LIT" | "A_PCM/INT/BIG" | "A_PCM/FLOAT/IEEE" => Ok(Box::new(Pcm::new(t)?)),
        _ if id == "A_AAC" || id.starts_with("A_AAC/") => Ok(Box::new(Aac::new(t, first)?)),
        _ => Err(unsupported(format!("codec {id} is not decoded"))),
    }
}

// --- Opus ---------------------------------------------------------------------------------

struct Opus {
    head: OpusHead,
    dec: MultistreamDecoder,
    order: Vec<usize>,
    buf: Vec<f32>,
}

/// Opus output never exceeds 120 ms at 48 kHz.
const OPUS_MAX: usize = 5760;

impl Opus {
    fn new(t: &TrackInfo) -> Result<Self> {
        let head = if t.codec_private.is_empty() {
            // RFC 9559 requires the OpusHead, but a mono or stereo stream is fully described
            // without it.
            let ch = channels_of(t)?;
            if ch > 2 {
                return Err(unsupported(
                    "Opus with more than 2 channels and no OpusHead",
                ));
            }
            OpusHead {
                version: 1,
                channels: ch,
                pre_skip: 0,
                input_rate: 48000,
                output_gain: 0,
                family: 0,
                streams: 1,
                coupled: ch - 1,
                mapping: (0..ch as u8).collect(),
            }
        } else {
            lj_codec_opus::parse_head(&t.codec_private)?
        };
        Ok(Opus {
            dec: lj_codec_opus::decoder_for_head(&head)?,
            order: lj_codec_opus::output_channel_order(head.family, head.channels),
            buf: vec![0.0; OPUS_MAX * head.channels],
            head,
        })
    }
}

fn reorder(src: &[f32], ch: usize, order: &[usize], out: &mut Vec<f32>) {
    out.clear();
    if order.iter().enumerate().all(|(i, &o)| i == o) {
        out.extend_from_slice(src);
    } else {
        out.reserve(src.len());
        for f in src.chunks_exact(ch) {
            out.extend(order.iter().map(|&c| f[c]));
        }
    }
}

impl PacketCodec for Opus {
    fn rate(&self) -> u32 {
        48000
    }
    fn channels(&self) -> usize {
        self.head.channels
    }
    /// As the Ogg path: families 0 and 1 have the conventional layouts, 255 names no speakers.
    fn layout(&self) -> ChannelLayout {
        let channels = self.head.channels as u16;
        if self.head.family <= 1 {
            ChannelLayout::default_for(channels)
        } else {
            ChannelLayout {
                channels,
                mask: 0,
                matrix_mixdown: None,
            }
        }
    }
    fn decode(&mut self, pkt: &[u8], out: &mut Vec<f32>) -> usize {
        let ch = self.head.channels;
        let len = lj_codec_opus::packet::packet_samples(pkt, 48000);
        let mut n = if len > 0 {
            self.dec
                .decode_float(Some(pkt), &mut self.buf, OPUS_MAX as i32, false, false)
        } else {
            -1
        };
        if n < 0 {
            // Damaged: conceal the packet's length when its TOC gives one.
            let want = len.clamp(0, OPUS_MAX as i32);
            n = if want > 0 {
                self.dec
                    .decode_float(None, &mut self.buf, want, false, false)
            } else {
                0
            };
            if n < 0 {
                self.buf[..want as usize * ch].fill(0.0);
                n = want;
            }
        }
        let n = n.max(0) as usize;
        reorder(&self.buf[..n * ch], ch, &self.order, out);
        n
    }
    fn reset(&mut self) {
        self.dec.reset();
    }
    fn grid(&self) -> u64 {
        120
    }
    fn warmup(&self) -> usize {
        0
    }
    fn max_packet(&self) -> u64 {
        OPUS_MAX as u64
    }
    fn frames_of(&self, pkt: &[u8]) -> Option<u64> {
        let n = lj_codec_opus::packet::packet_samples(pkt, 48000);
        (n > 0).then_some(n as u64)
    }
    /// The TOC's length; nothing for a packet without one, as [`decode`](PacketCodec::decode).
    fn scan_len(&self, pkt: &[u8], _state: &mut u64) -> Option<u64> {
        let n = lj_codec_opus::packet::packet_samples(pkt, 48000);
        Some(n.clamp(0, OPUS_MAX as i32) as u64)
    }
}

// --- Vorbis -------------------------------------------------------------------------------

struct Vorbis {
    dec: lj_codec_vorbis::PacketDecoder,
}

/// Splits Xiph-laced CodecPrivate (RFC 9559, "A_VORBIS"): a count byte (packets - 1), the
/// sizes of all but the last packet in Xiph lacing, then the packets.
pub(crate) fn xiph_split(p: &[u8]) -> Option<Vec<&[u8]>> {
    let (&count, mut rest) = p.split_first()?;
    let mut sizes = Vec::new();
    for _ in 0..count {
        let mut s = 0usize;
        loop {
            let (&b, r) = rest.split_first()?;
            rest = r;
            s = s.checked_add(b as usize)?;
            if b != 255 {
                break;
            }
        }
        sizes.push(s);
    }
    let mut out = Vec::new();
    for s in sizes {
        if s > rest.len() {
            return None;
        }
        let (a, b) = rest.split_at(s);
        out.push(a);
        rest = b;
    }
    out.push(rest);
    Some(out)
}

impl Vorbis {
    fn new(t: &TrackInfo) -> Result<Self> {
        let parts = xiph_split(&t.codec_private)
            .filter(|p| p.len() == 3)
            .ok_or_else(|| unsupported("Vorbis CodecPrivate is not three Xiph-laced headers"))?;
        Ok(Vorbis {
            dec: lj_codec_vorbis::PacketDecoder::new(parts[0], parts[2])?,
        })
    }
}

impl PacketCodec for Vorbis {
    fn rate(&self) -> u32 {
        self.dec.info().sample_rate
    }
    fn channels(&self) -> usize {
        self.dec.info().channels as usize
    }
    fn decode(&mut self, pkt: &[u8], out: &mut Vec<f32>) -> usize {
        self.dec.decode(pkt, out)
    }
    fn reset(&mut self) {
        self.dec.reset();
    }
    fn grid(&self) -> u64 {
        (self.dec.info().blocksize[0] / 4).max(1) as u64
    }
    fn warmup(&self) -> usize {
        1
    }
    fn max_packet(&self) -> u64 {
        self.dec.info().blocksize[1] as u64 / 2
    }
    /// A quarter of the previous block and a quarter of this one (Vorbis I, 4.3.8): `state` is
    /// the previous block size, 0 when there is none. Packets decoding ignores give nothing.
    fn scan_len(&self, pkt: &[u8], state: &mut u64) -> Option<u64> {
        let Some(bs) = self.dec.packet_blocksize(pkt) else {
            return Some(0);
        };
        let n = if *state == 0 {
            0
        } else {
            *state / 4 + bs as u64 / 4
        };
        *state = bs as u64;
        Some(n)
    }
}

// --- FLAC ---------------------------------------------------------------------------------

struct Flac {
    dec: lj_codecs::flac::FrameDecoder,
    ints: Vec<i32>,
    scale: f32,
    /// The first packet's sample number: not 0 in a file cut out of a longer one without
    /// encoding again.
    base: i64,
    last: Option<i64>,
}

impl Flac {
    fn new(t: &TrackInfo, first: &[Vec<u8>]) -> Result<Self> {
        let mut dec = lj_codecs::flac::FrameDecoder::from_metadata(&t.codec_private)?;
        let bits = dec.info().bits_per_sample;
        let mut ints = Vec::new();
        // Only the first packet can say it: a later one's number has the packets before in it.
        let base = first
            .first()
            .and_then(|p| dec.decode(p, &mut ints).ok())
            .map_or(0, |f| f.first_sample as i64);
        Ok(Flac {
            dec,
            ints,
            base,
            scale: 1.0 / (1u64 << (bits.clamp(4, 32) - 1)) as f32,
            last: None,
        })
    }
}

impl PacketCodec for Flac {
    fn rate(&self) -> u32 {
        self.dec.info().sample_rate
    }
    fn channels(&self) -> usize {
        self.dec.info().channels as usize
    }
    fn decode(&mut self, pkt: &[u8], out: &mut Vec<f32>) -> usize {
        out.clear();
        match self.dec.decode(pkt, &mut self.ints) {
            Ok(f) => {
                self.last = Some(f.first_sample as i64 - self.base);
                let s = self.scale;
                out.extend(self.ints.iter().map(|&v| v as f32 * s));
                f.frames
            }
            Err(_) => {
                // A damaged frame's header may still give its length.
                self.last = None;
                0
            }
        }
    }
    fn reset(&mut self) {
        self.last = None;
    }
    fn grid(&self) -> u64 {
        1
    }
    fn warmup(&self) -> usize {
        0
    }
    fn max_packet(&self) -> u64 {
        self.dec.info().max_block.max(1) as u64
    }
    fn exact_position(&self) -> Option<i64> {
        self.last
    }
}

// --- ALAC ---------------------------------------------------------------------------------

struct Alac {
    dec: lj_codec_alac::FrameDecoder,
    order: Vec<usize>,
    ints: Vec<i32>,
    tmp: Vec<f32>,
    scale: f32,
}

impl Alac {
    fn new(t: &TrackInfo) -> Result<Self> {
        let cfg = lj_codec_alac::AlacConfig::parse(&t.codec_private)?;
        let scale = 1.0 / (1u64 << (cfg.bit_depth.clamp(8, 32) as u32 - 1)) as f32;
        Ok(Alac {
            order: cfg.output_order(),
            dec: lj_codec_alac::FrameDecoder::new(cfg),
            ints: Vec::new(),
            tmp: Vec::new(),
            scale,
        })
    }
}

impl PacketCodec for Alac {
    fn rate(&self) -> u32 {
        self.dec.config().sample_rate
    }
    fn channels(&self) -> usize {
        self.dec.config().num_channels as usize
    }
    fn layout(&self) -> ChannelLayout {
        self.dec.config().channel_layout()
    }
    fn decode(&mut self, pkt: &[u8], out: &mut Vec<f32>) -> usize {
        let ch = self.channels();
        let n = match self.dec.decode(pkt, &mut self.ints) {
            Ok(n) => n,
            Err(_) => {
                // A damaged packet: a full frame of silence.
                let n = self.dec.config().frame_length as usize;
                self.ints.clear();
                self.ints.resize(n * ch, 0);
                n
            }
        };
        let s = self.scale;
        self.tmp.clear();
        self.tmp.extend(self.ints.iter().map(|&v| v as f32 * s));
        reorder(&self.tmp, ch, &self.order, out);
        n
    }
    fn reset(&mut self) {}
    fn grid(&self) -> u64 {
        self.dec.config().frame_length.max(1) as u64
    }
    fn warmup(&self) -> usize {
        0
    }
    fn max_packet(&self) -> u64 {
        self.dec.config().frame_length as u64
    }
    /// The configured frame (only a stream's last frame is shorter).
    fn scan_len(&self, _pkt: &[u8], _state: &mut u64) -> Option<u64> {
        Some(self.dec.config().frame_length as u64)
    }
}

// --- MPEG audio ---------------------------------------------------------------------------

struct Mpeg {
    dec: lj_codec_mp3::FrameDecoder,
    rate: u32,
    channels: usize,
    spf: usize,
}

impl Mpeg {
    fn new(t: &TrackInfo) -> Result<Self> {
        let spf = match t.codec_id.as_str() {
            "A_MPEG/L1" => 384,
            "A_MPEG/L2" => 1152,
            // Layer III at the MPEG-2 and 2.5 rates has 576-sample frames.
            _ if rate_of(t)? < 32000 => 576,
            _ => 1152,
        };
        Ok(Mpeg {
            dec: lj_codec_mp3::FrameDecoder::new(),
            rate: rate_of(t)?,
            channels: channels_of(t)?.min(2),
            spf,
        })
    }
}

impl PacketCodec for Mpeg {
    fn rate(&self) -> u32 {
        self.rate
    }
    fn channels(&self) -> usize {
        self.channels
    }
    fn decode(&mut self, pkt: &[u8], out: &mut Vec<f32>) -> usize {
        match self.dec.decode(pkt, out) {
            Some((h, _)) if h.sample_rate == self.rate && h.channels() == self.channels => {
                h.samples_per_frame()
            }
            Some((h, _)) if h.sample_rate == self.rate => {
                // The track's channel count is the output's: mono frames in a stereo track
                // are doubled, stereo frames in a mono track averaged.
                let n = h.samples_per_frame();
                let src = std::mem::take(out);
                if self.channels == 2 {
                    out.extend(src.iter().flat_map(|&v| [v, v]));
                } else {
                    out.extend(src.as_chunks::<2>().0.iter().map(|p| (p[0] + p[1]) * 0.5));
                }
                n
            }
            _ => {
                out.clear();
                out.resize(self.spf * self.channels, 0.0);
                self.spf
            }
        }
    }
    fn reset(&mut self) {
        self.dec.reset();
    }
    fn grid(&self) -> u64 {
        self.spf as u64
    }
    fn warmup(&self) -> usize {
        // As the MP3 reader after a seek: enough frames for the bit reservoir and overlap.
        10
    }
    fn max_packet(&self) -> u64 {
        1152
    }
    fn scan_len(&self, _pkt: &[u8], _state: &mut u64) -> Option<u64> {
        Some(self.spf as u64)
    }
}

// --- AAC ----------------------------------------------------------------------------------

struct Aac {
    dec: lj_codec_aac::FrameDecoder,
    asc: Vec<u8>,
    buf: Vec<f32>,
    rate: u32,
    channels: usize,
    frame: usize,
    doubled: bool,
    /// The speakers the trial decode found (an in-band PCE shows only in the audio).
    layout: Option<ChannelLayout>,
}

const AAC_RATES: [u32; 13] = [
    96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000, 7350,
];

/// An AudioSpecificConfig for the legacy CodecIDs, which carry no CodecPrivate: object type,
/// the core rate (an index, or explicit), the channel configuration; with SBR the explicit
/// hierarchical signalling (object type 5, output rate, then the core's object type).
pub(crate) fn legacy_asc(
    object_type: u32,
    rate: u32,
    channels: u32,
    sbr_rate: Option<u32>,
) -> Vec<u8> {
    let mut bits: Vec<(u32, u32)> = Vec::new();
    let rate_bits = |r: u32, v: &mut Vec<(u32, u32)>| match AAC_RATES.iter().position(|&x| x == r) {
        Some(i) => v.push((i as u32, 4)),
        None => {
            v.push((15, 4));
            v.push((r & 0xFF_FFFF, 24));
        }
    };
    if let Some(out) = sbr_rate {
        bits.push((5, 5));
        rate_bits(rate, &mut bits);
        bits.push((channels, 4));
        rate_bits(out, &mut bits);
        bits.push((object_type, 5));
    } else {
        bits.push((object_type, 5));
        rate_bits(rate, &mut bits);
        bits.push((channels, 4));
    }
    bits.push((0, 3));
    let mut out = Vec::new();
    let mut acc = 0u64;
    let mut n = 0;
    for (v, w) in bits {
        acc = acc << w | (v as u64 & ((1 << w) - 1));
        n += w;
        while n >= 8 {
            out.push((acc >> (n - 8)) as u8);
            n -= 8;
        }
    }
    if n > 0 {
        out.push((acc << (8 - n)) as u8);
    }
    out
}

impl Aac {
    fn new(t: &TrackInfo, first: &[Vec<u8>]) -> Result<Self> {
        let asc = if !t.codec_private.is_empty() {
            t.codec_private.clone()
        } else {
            let rest = t.codec_id.strip_prefix("A_AAC/").unwrap_or("");
            let mut parts = rest.split('/');
            let _mpeg = parts.next();
            let profile = parts.next().unwrap_or("LC");
            let sbr = parts.next() == Some("SBR");
            let ot = match profile {
                "MAIN" => 1,
                "LC" => 2,
                "SSR" => 3,
                "LTP" => 4,
                p => return Err(unsupported(format!("AAC profile {p}"))),
            };
            let rate = rate_of(t)?;
            let out = t
                .output_sampling_frequency
                .filter(|r| r.is_finite() && *r >= 1.0 && *r <= 192_000.0)
                .map(|r| r.round() as u32)
                .unwrap_or(rate * 2);
            legacy_asc(ot, rate, channels_of(t)? as u32, sbr.then_some(out))
        };
        let mut dec = lj_codec_aac::FrameDecoder::new();
        if !dec.configure(&asc) {
            let why = lj_codec_aac::config::refusal(&asc)
                .unwrap_or_else(|| "an AudioSpecificConfig this decoder does not take".into());
            return Err(unsupported(format!("AAC: {why}")));
        }
        // Implicit SBR shows only in the audio: decode the first packets as the MP4 path does.
        let mut buf = vec![0.0; MAX_OUTPUT];
        let mut bad = 0;
        for p in first.iter().filter(|p| !p.is_empty()) {
            if dec.decode(p, &mut buf).is_ok() {
                if dec.format_known() {
                    break;
                }
            } else {
                bad += 1;
                if bad >= TRIAL_PACKETS {
                    return Err(unsupported(
                        "AAC: the first packets do not decode: a stream this decoder does not read",
                    ));
                }
            }
        }
        let (rate, channels, frame, doubled) = (
            dec.sample_rate(),
            dec.channels(),
            dec.frame_samples(),
            dec.doubled_rate(),
        );
        let layout = dec.format_known().then(|| dec.channel_layout());
        let mut play = lj_codec_aac::FrameDecoder::new();
        play.configure(&asc);
        Ok(Aac {
            layout,
            dec: play,
            asc,
            buf,
            rate,
            channels,
            frame,
            doubled,
        })
    }
}

impl PacketCodec for Aac {
    fn rate(&self) -> u32 {
        self.rate
    }
    fn channels(&self) -> usize {
        self.channels
    }
    /// The programme's speakers (a PCE's layout and matrix-mixdown hint) once the decoder knows
    /// them; the conventional layout for the count otherwise.
    fn layout(&self) -> ChannelLayout {
        let l = self.layout.unwrap_or_else(|| self.dec.channel_layout());
        if l.channels as usize == self.channels {
            l
        } else {
            ChannelLayout::default_for(self.channels as u16)
        }
    }
    fn decode(&mut self, pkt: &[u8], out: &mut Vec<f32>) -> usize {
        out.clear();
        let _ = self.dec.decode(pkt, &mut self.buf);
        // The trial fixed the output format; a packet that would change it is silence.
        let n = self.frame * self.channels;
        if self.dec.frame_samples() == self.frame && self.dec.channels() == self.channels {
            out.extend_from_slice(&self.buf[..n]);
        } else {
            out.resize(n, 0.0);
        }
        self.frame
    }
    fn reset(&mut self) {
        // A fresh decoder: the MP4 path does the same after a seek.
        self.dec = lj_codec_aac::FrameDecoder::new();
        self.dec.configure(&self.asc);
    }
    fn grid(&self) -> u64 {
        self.frame as u64
    }
    fn warmup(&self) -> usize {
        if self.doubled {
            SBR_WARMUP
        } else {
            LC_WARMUP
        }
    }
    fn waiting_for_header(&self) -> bool {
        self.doubled
            && (!self.dec.format_known()
                || self.dec.sbr_waiting_for_header()
                || self.dec.stereo_waiting_for_header())
    }
    fn max_packet(&self) -> u64 {
        self.frame as u64
    }
    /// Every packet gives one frame, as [`decode`](PacketCodec::decode).
    fn scan_len(&self, _pkt: &[u8], _state: &mut u64) -> Option<u64> {
        Some(self.frame as u64)
    }
}

// --- PCM ----------------------------------------------------------------------------------

struct Pcm {
    enc: Encoding,
    rate: u32,
    channels: usize,
}

impl Pcm {
    fn new(t: &TrackInfo) -> Result<Self> {
        let bits = t.bit_depth.unwrap_or(16);
        let enc = match t.codec_id.as_str() {
            "A_PCM/FLOAT/IEEE" => match bits {
                32 => Encoding::F32 { big_endian: false },
                64 => Encoding::F64 { big_endian: false },
                b => return Err(unsupported(format!("{b}-bit float PCM"))),
            },
            id => {
                if !(1..=32).contains(&bits) {
                    return Err(unsupported(format!("{bits}-bit PCM")));
                }
                Encoding::Int {
                    bytes: bits.div_ceil(8) as u8,
                    big_endian: id == "A_PCM/INT/BIG",
                    // RFC 9559: 8-bit PCM is unsigned, wider PCM signed.
                    unsigned: bits <= 8,
                }
            }
        };
        Ok(Pcm {
            enc,
            rate: rate_of(t)?,
            channels: channels_of(t)?,
        })
    }

    fn frame_bytes(&self) -> usize {
        self.enc.bytes() * self.channels
    }
}

impl PacketCodec for Pcm {
    fn rate(&self) -> u32 {
        self.rate
    }
    fn channels(&self) -> usize {
        self.channels
    }
    fn decode(&mut self, pkt: &[u8], out: &mut Vec<f32>) -> usize {
        let n = pkt.len() / self.frame_bytes();
        lj_codecs::pcm::samples_to_f32(&pkt[..n * self.frame_bytes()], self.enc, out);
        n
    }
    fn reset(&mut self) {}
    fn grid(&self) -> u64 {
        0
    }
    fn warmup(&self) -> usize {
        0
    }
    fn max_packet(&self) -> u64 {
        0
    }
    fn frames_of(&self, pkt: &[u8]) -> Option<u64> {
        Some((pkt.len() / self.frame_bytes()) as u64)
    }
}

/// The OpusHead pre-skip when the codec is Opus (the fallback delay when a file has no
/// CodecDelay).
pub(crate) fn opus_pre_skip(t: &TrackInfo) -> u64 {
    if t.codec_id == "A_OPUS" {
        lj_codec_opus::parse_head(&t.codec_private).map_or(0, |h| h.pre_skip as u64)
    } else {
        0
    }
}
