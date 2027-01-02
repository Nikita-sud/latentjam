// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
// Android subset modified by LatentJam. See desktop-codecs/README.md.

//! An AAC track read from its container (MP4 through `lj-mp4`, or ADTS): packets in order, the
//! phone's handling of the first packets and of damaged ones, gapless trimming and exact
//! seeking.
//!
//! What the phone does, and this reader with it (core/playback DecodedPcm.kt and AacPcm.kt):
//! * The first packets are a trial: damaged ones before the first good one give no sound and
//!   are passed over (the first good packet also settles the sample rate and channels of a
//!   stream whose configuration names no SBR); when four in a row are damaged the stream is
//!   not one this decoder reads, and [`AacReader`] refuses it (the phone hands it to the
//!   platform's decoder).
//! * After the first good packet a damaged packet is a frame of silence, so the track keeps its
//!   length.
//! * An empty packet gives no sound; a packet longer than 16384 bytes is an error.
//! * Gapless: the container's encoder delay and padding are dropped, counted in the track's
//!   timescale and scaled to the decoder's output rate. What plays is the track's stated length
//!   (the sum of its packet durations) less both trims. Without gapless information every
//!   decoded sample is played.
//!
//! Where the desktop differs from the phone, on purpose:
//! * For an SBR stream with gapless information, [`SBR_DELAY`] (962 output samples, the
//!   decoder's own filterbank delay) is added to the start trim; the phone adds none.
//! * A seek decodes and drops warm-up packets before the target ([`LC_WARMUP`], or for SBR
//!   [`SBR_WARMUP`] and further back to the last SBR header), so it lands on the exact sample
//!   with settled filters; the phone resets the decoder and starts at the target packet.
//! * Noise substitution draws from one generator that runs through the stream (as on the
//!   phone): after a seek, noise bands hold other noise of the same level than a straight
//!   decode, and so does the SBR noise floor. Everything else is the same as a straight decode,
//!   bit for bit, for AAC-LC.
//! * HE-AAC v2 (parametric stereo) needs a second header, which comes apart from the SBR one. How
//!   far a seek goes for it is the opener's choice ([`SeekWarmup`]). `Full`, which playback asks
//!   for, goes back to that header too, [`HEADER_REACH`] packets at most: past that the output
//!   is mono until the next one. `Frozen`, the default and what the analysis has, does not look
//!   for it: a fresh reader is mono until the stream's next one (up to about a second with
//!   Apple's encoder), and a reader that has played goes on from the parameters of the place it
//!   left. Without parametric stereo the two are the same.

use std::io::{Read, Seek};

use lj_core::{ChannelLayout, Decoder, Error, PcmFormat, Result, SeekWarmup};
use lj_mp4::{Mp4Demuxer, ReadAhead};

use crate::adts::{AdtsFrame, AdtsIndex};
use crate::core::{FrameDecoder, FrameError, MAX_OUTPUT};

/// No access unit is larger: 6,144 bits a channel by the standard, 8,191 bytes by the ADTS
/// length field (the phone's `AacPacketDecoder.MAX_PACKET_BYTES`).
pub const MAX_PACKET_BYTES: usize = 16384;

/// Undecodable packets at the start of a stream after which it is refused (the phone's
/// `TRIAL_PACKETS`).
pub const TRIAL_PACKETS: usize = 4;

/// Packets decoded and dropped before the target packet of a seek, for an AAC-LC stream: one
/// is enough for the overlap-add and the window shape (both depend on the previous frame
/// only); two leave a margin.
pub const LC_WARMUP: usize = 2;

/// The same for a stream with SBR, before the doubling search for an SBR header that
/// [`AacReader::seek_frame`] adds: after a reset the high band waits for the stream's next
/// header (Apple's encoder sends one every 1 to about 40 frames), and its smoothing and
/// parametric stereo state need a few frames to settle.
pub const SBR_WARMUP: usize = 8;

/// Packets a [`SeekWarmup::Full`] seek goes back at most for a parametric stereo header (in
/// Matroska for the SBR header too). Apple's encoder sends one every 21 to 23 packets, a second;
/// 128 packets are 6 s at 44.1 kHz. The bound is for a stream that has one at its start only,
/// where every seek searches in vain: the doublings up to it decode 248 packets, 35 ms on an Apple
/// M-series machine, no longer than the slowest seeks that find one. Twice the reach would double
/// that.
pub const HEADER_REACH: usize = 128;

/// The delay of this decoder's SBR filterbanks (QMF analysis and synthesis), in output
/// samples: 481 at the core rate, doubled. Container gapless data counts the encoder's priming
/// at the core (the decoder's own delay is not in it): measured on Apple HE-AAC and HE-AAC v2
/// files at 32, 44.1 and 48 kHz, the output lines up with the encoder's input only with this
/// added to the start trim. The phone does not add it (its HE-AAC output starts 962 samples
/// late and loses the last 962).
pub const SBR_DELAY: u64 = 962;

/// A block of output: interleaved frames starting at an exact sample position.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Frames {
    /// Position of the first frame, counted from the first sample that is played (after the
    /// gapless start trim).
    pub start: u64,
    pub frames: usize,
}

/// Where packets come from.
pub(crate) enum Container<R> {
    Mp4(Box<Mp4Demuxer<R>>),
    Adts { r: ReadAhead<R>, index: AdtsIndex },
}

/// The container a track came from, for callers that want to know.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContainerKind {
    Mp4,
    Adts,
}

impl<R: Read + Seek> Container<R> {
    fn packet_count(&self) -> usize {
        match self {
            Container::Mp4(d) => d.packet_count(),
            Container::Adts { index, .. } => index.frames.len(),
        }
    }

    fn in_file(&self, i: usize) -> bool {
        match self {
            Container::Mp4(d) => d.packet_in_file(i),
            Container::Adts { .. } => true,
        }
    }

    fn size(&self, i: usize) -> usize {
        match self {
            Container::Mp4(d) => d.packet(i).map_or(0, |p| p.size as usize),
            Container::Adts { index, .. } => index.frames[i].length as usize,
        }
    }

    /// Raw data blocks packet `i` holds.
    fn blocks(&self, i: usize) -> usize {
        match self {
            Container::Mp4(_) => 1,
            Container::Adts { index, .. } => index.frames[i].blocks as usize,
        }
    }

    fn read_packet(&mut self, i: usize, buf: &mut Vec<u8>) -> Result<()> {
        match self {
            Container::Mp4(d) => d.read_packet(i, buf).map(|_| ()),
            Container::Adts { r, index } => {
                let f = index.frames[i];
                buf.resize(f.length as usize, 0);
                if r.read_at(f.offset, buf)? != buf.len() {
                    return Err(Error::Decode(
                        "lj-codec-aac: file ended inside an ADTS frame".into(),
                    ));
                }
                Ok(())
            }
        }
    }
}

/// Decodes packet `data` (an MP4 access unit, or a whole ADTS frame described by `adts`).
/// Returns whether the first access unit was sound, and the sound: interleaved, `blocks *
/// frame_samples * channels` values, in `pcm` as the decoder wrote them or, for a frame of
/// several access units, put together in `out`.
fn decode_packet<'a>(
    dec: &mut FrameDecoder,
    data: &[u8],
    adts: Option<AdtsFrame>,
    out: &'a mut Vec<f32>,
    pcm: &'a mut [f32],
) -> (bool, &'a [f32]) {
    let single = match adts {
        None => Some(data),
        Some(f) if f.blocks == 1 => data.get(f.header as usize..),
        Some(_) => None,
    };
    if let Some(unit) = single {
        let ok = dec.decode(unit, pcm).is_ok();
        return (ok, &pcm[..dec.frame_samples() * dec.channels()]);
    }
    out.clear();
    let Some(f) = adts else {
        return (false, out);
    };
    let mut at = f.header as usize;
    let mut first_ok = false;
    let mut broken = false;
    for b in 0..f.blocks as usize {
        let n = dec.frame_samples() * dec.channels();
        if broken || at > data.len() {
            out.extend(std::iter::repeat_n(0.0f32, n));
            continue;
        }
        let ok = match dec.decode(&data[at..], pcm) {
            Ok(_) => true,
            Err(FrameError::Damaged) => false,
            Err(FrameError::NotConfigured) => false,
        };
        out.extend_from_slice(&pcm[..dec.frame_samples() * dec.channels()]);
        if b == 0 {
            first_ok = ok;
        }
        if !ok {
            // Where the next block starts is unknown: the rest of the frame is silence.
            broken = true;
            continue;
        }
        at += dec.consumed_bits().div_ceil(8);
        if f.protected {
            at += 2;
        }
    }
    (first_ok, out)
}

/// Reads an AAC track packet by packet.
pub struct AacReader<R> {
    src: Container<R>,
    kind: ContainerKind,
    asc: Vec<u8>,
    dec: FrameDecoder,
    rate: u32,
    channels: usize,
    layout: ChannelLayout,
    frame_samples: usize,
    /// The first packet that decodes: the ones before it give no sound.
    lead: usize,
    /// Leading packets that lie wholly in the file.
    usable: usize,
    /// `starts[i]`: access units (frames of `frame_samples`) before packet `i` in the output;
    /// `usable + 1` entries.
    starts: Vec<u32>,
    /// Frames dropped at the start (gapless), in output frames.
    start_trim: u64,
    /// Frames played (after both trims).
    total: u64,
    /// SBR found by the trial (or named by the configuration).
    doubled: bool,
    /// The container's trims as stored (track timescale; 0 for ADTS).
    trims: (u64, u64),
    timescale: u32,
    next: usize,
    /// Raw output position below which decoded samples are dropped (after a seek).
    skip_to: u64,
    warmup: usize,
    seek_warmup: SeekWarmup,
    damaged: u64,
    pkt: Vec<u8>,
    /// The sound of a frame of several access units.
    block: Vec<f32>,
    pcm: Vec<f32>,
    /// What the packets of a seek start from, by packet: see `he_seek_tests`.
    #[cfg(test)]
    carried: Option<he_seek_tests::Straight>,
}

impl<R: Read + Seek> AacReader<R> {
    fn from_container(
        mut src: Container<R>,
        kind: ContainerKind,
        asc: Vec<u8>,
        timescale: u32,
        trims: (u64, u64),
        track_total: u64,
    ) -> Result<Self> {
        let mut dec = FrameDecoder::new();
        if !dec.configure(&asc) {
            let why = crate::config::refusal(&asc)
                .unwrap_or_else(|| "the decoder does not take this configuration".into());
            return Err(Error::Unsupported(format!("lj-codec-aac: {why}")));
        }
        let count = src.packet_count();
        let usable = (0..count).take_while(|&i| src.in_file(i)).count();
        // The trial: a fresh decoder over the first packets, as the phone runs them.
        let mut pkt = Vec::new();
        let mut block = Vec::new();
        let mut pcm = vec![0.0f32; MAX_OUTPUT];
        let mut lead = None;
        let mut damaged = 0;
        for i in 0..usable {
            if src.size(i) == 0 {
                continue;
            }
            if src.size(i) > MAX_PACKET_BYTES * src.blocks(i) {
                return Err(Error::Decode(format!(
                    "lj-codec-aac: packet {i} of {} bytes is larger than an AAC frame can be",
                    src.size(i)
                )));
            }
            src.read_packet(i, &mut pkt)?;
            let adts = adts_frame(&src, i);
            if decode_packet(&mut dec, &pkt, adts, &mut block, &mut pcm).0 {
                lead = Some(i);
                break;
            }
            damaged += 1;
            if damaged >= TRIAL_PACKETS {
                return Err(Error::Unsupported(format!(
                    "lj-codec-aac: the first {TRIAL_PACKETS} packets do not decode: a stream this decoder does not read"
                )));
            }
        }
        let lead = match lead {
            Some(l) => l,
            // No packet at all (or only empty or damaged ones, fewer than the trial): a track
            // without sound, in the format the configuration names.
            None => usable,
        };
        let rate = dec.sample_rate();
        let channels = dec.channels();
        let frame_samples = dec.frame_samples();
        let mut starts = Vec::with_capacity(usable + 1);
        let mut n = 0u32;
        for i in 0..usable {
            starts.push(n);
            if i >= lead && src.size(i) > 0 {
                n = n.saturating_add(src.blocks(i) as u32);
            }
        }
        starts.push(n);
        let full = n as u64 * frame_samples as u64;
        let scale = |t: u64| -> u64 {
            if timescale == 0 || timescale == rate {
                t
            } else {
                u64::try_from(t as u128 * rate as u128 / timescale as u128).unwrap_or(u64::MAX)
            }
        };
        // The trims count against the track's length as its sample table states it (the sum
        // of the packet durations, `track_total`), which `lj-mp4` measured them on: what is
        // played is that length less both trims. (An encoder may state the last packet shorter
        // than the 1024 samples it decodes to, so the decoded length can be longer.) Without
        // gapless information every decoded sample is played, as the phone does.
        let sbr_delay = if trims != (0, 0) && dec.doubled_rate() {
            SBR_DELAY
        } else {
            0
        };
        let start_trim = (scale(trims.0) + sbr_delay).min(full);
        let total = if trims == (0, 0) {
            full - start_trim
        } else {
            scale(track_total.saturating_sub(trims.0).saturating_sub(trims.1))
                .min(full - start_trim)
        };
        let warmup = if dec.doubled_rate() {
            SBR_WARMUP
        } else {
            LC_WARMUP
        };
        // The decoder that plays: fresh, from the first packet, as the phone's.
        let mut play = FrameDecoder::new();
        play.configure(&asc);
        // A programme the trial learnt from an in-band program config element.
        play.adopt_program(&dec);
        let layout = dec.channel_layout();
        if channels == 0 {
            return Err(Error::Unsupported(
                "lj-codec-aac: channel configuration 0 without a program config element".into(),
            ));
        }
        Ok(AacReader {
            src,
            kind,
            asc,
            dec: play,
            rate,
            channels,
            layout,
            frame_samples,
            lead,
            usable,
            starts,
            start_trim,
            total,
            doubled: dec.doubled_rate(),
            trims,
            timescale,
            next: 0,
            skip_to: 0,
            warmup,
            seek_warmup: SeekWarmup::default(),
            damaged: 0,
            pkt,
            block,
            pcm,
            #[cfg(test)]
            carried: None,
        })
    }

    /// Opens an MP4/M4A/MOV whose audio track is AAC (`mp4a` with an MPEG-4 or MPEG-2 AAC
    /// `esds`). Returns [`crate::NOT_OUR_FORMAT`] for other codecs.
    pub fn new_mp4(d: Mp4Demuxer<R>) -> Result<Self> {
        let t = d.track();
        if t.entry.codec() != *b"mp4a" {
            return Err(Error::Unsupported(crate::NOT_OUR_FORMAT.into()));
        }
        let lj_mp4::CodecConfig::Esds(es) = &t.entry.config else {
            return Err(Error::Unsupported(crate::NOT_OUR_FORMAT.into()));
        };
        // 0x40 MPEG-4 audio, 0x66..0x68 MPEG-2 AAC Main, LC, SSR.
        if !matches!(es.object_type, 0x40 | 0x66..=0x68) {
            return Err(Error::Unsupported(crate::NOT_OUR_FORMAT.into()));
        }
        let asc = es.decoder_specific.clone();
        if asc.is_empty() {
            return Err(Error::Unsupported(
                "lj-codec-aac: AAC track without an AudioSpecificConfig".into(),
            ));
        }
        let ts = t.timescale;
        let trims = t.gapless.map_or((0, 0), |g| (g.start_trim, g.end_trim));
        let track_total = d.total_duration();
        Self::from_container(
            Container::Mp4(Box::new(d)),
            ContainerKind::Mp4,
            asc,
            ts,
            trims,
            track_total,
        )
    }

    /// Opens an ADTS stream whose frames `index` lists.
    pub fn new_adts(r: R, index: AdtsIndex) -> Result<Self> {
        let asc = index.first.audio_specific_config().to_vec();
        Self::from_container(
            Container::Adts {
                r: ReadAhead::new(r),
                index,
            },
            ContainerKind::Adts,
            asc,
            0,
            (0, 0),
            0,
        )
    }

    pub fn container(&self) -> ContainerKind {
        self.kind
    }

    /// The AudioSpecificConfig the decoder was configured with (for ADTS: the one the first
    /// header stands for).
    pub fn audio_specific_config(&self) -> &[u8] {
        &self.asc
    }

    pub fn sample_rate(&self) -> u32 {
        self.rate
    }

    pub fn channels(&self) -> usize {
        self.channels
    }

    /// Where the channels play (the output is in the canonical order of `lj_core`'s
    /// `channel_layout`), with the matrix downmix a program config element asks for.
    pub fn channel_layout(&self) -> ChannelLayout {
        self.layout
    }

    /// Coupling channel elements decoded so far (see [`FrameDecoder::coupling_elements`]).
    pub fn coupling_elements(&self) -> u64 {
        self.dec.coupling_elements()
    }

    /// Samples per channel of one access unit: 1024, or 2048 with SBR.
    pub fn frame_samples(&self) -> usize {
        self.frame_samples
    }

    /// Whether the output is at twice the core's rate (SBR).
    pub fn sbr(&self) -> bool {
        self.doubled
    }

    /// Whether noise substitution was used so far (see
    /// [`FrameDecoder::noise_substituted`]): noise bands after a seek then differ from a straight
    /// decode.
    pub fn noise_substituted(&self) -> bool {
        self.dec.noise_substituted()
    }

    /// Whether parametric stereo data has been seen so far.
    pub fn parametric_stereo(&self) -> bool {
        self.dec.parametric_stereo()
    }

    /// Frames this reader plays from start to end.
    pub fn total_frames(&self) -> u64 {
        self.total
    }

    /// Frames dropped at the start (gapless), at the output rate.
    pub fn start_trim(&self) -> u64 {
        self.start_trim
    }

    /// The container's start and end trims as stored, and the timescale they count in.
    pub fn gapless_trims(&self) -> ((u64, u64), u32) {
        (self.trims, self.timescale)
    }

    /// The first packet that decoded (the ones before it give no sound).
    pub fn lead_packet(&self) -> usize {
        self.lead
    }

    /// Packets in the container that lie wholly in the file.
    pub fn packet_count(&self) -> usize {
        self.usable
    }

    /// Damaged packets met since opening (each is a frame of silence).
    pub fn damaged_packets(&self) -> u64 {
        self.damaged
    }

    /// Packets decoded and dropped before the target packet of a seek.
    pub fn warmup(&self) -> usize {
        self.warmup
    }

    /// Sets [`warmup`](Self::warmup), for tests.
    pub fn set_warmup(&mut self, packets: usize) {
        self.warmup = packets;
    }

    /// Chooses how far back the seeks that follow start; see [`SeekWarmup`].
    pub fn set_seek_warmup(&mut self, warmup: SeekWarmup) {
        self.seek_warmup = warmup;
    }

    /// Reads packet `i`'s bytes as the decoder gets them: an MP4 access unit, or for ADTS the
    /// frame without its header (all of its raw data blocks).
    pub fn packet_payload(&mut self, i: usize, out: &mut Vec<u8>) -> Result<()> {
        self.src.read_packet(i, out)?;
        if let Some(f) = adts_frame(&self.src, i) {
            out.drain(..(f.header as usize).min(out.len()));
        }
        Ok(())
    }

    /// The next block as interleaved `f32`, not clipped. `Ok(None)` at the end.
    pub fn read_block(&mut self, out: &mut Vec<f32>) -> Result<Option<Frames>> {
        let end = self.start_trim + self.total;
        let ch = self.channels;
        loop {
            if self.next >= self.usable {
                return Ok(None);
            }
            let i = self.next;
            let s = self.starts[i] as u64 * self.frame_samples as u64;
            if i >= self.lead && s >= end {
                self.next = self.usable;
                return Ok(None);
            }
            self.next += 1;
            let size = self.src.size(i);
            if size == 0 {
                continue;
            }
            if size > MAX_PACKET_BYTES * self.src.blocks(i) {
                return Err(Error::Decode(format!(
                    "lj-codec-aac: packet {i} of {size} bytes is larger than an AAC frame can be"
                )));
            }
            self.src.read_packet(i, &mut self.pkt)?;
            let adts = adts_frame(&self.src, i);
            let (ok, sound) = decode_packet(
                &mut self.dec,
                &self.pkt,
                adts,
                &mut self.block,
                &mut self.pcm,
            );
            if i < self.lead {
                continue;
            }
            if !ok {
                self.damaged += 1;
            }
            let n = (sound.len() / ch) as u64;
            let lo = s.max(self.start_trim).max(self.skip_to);
            let hi = (s + n).min(end);
            if lo >= hi {
                continue;
            }
            let a = (lo - s) as usize;
            let b = (hi - s) as usize;
            out.clear();
            out.extend_from_slice(&sound[a * ch..b * ch]);
            return Ok(Some(Frames {
                start: lo - self.start_trim,
                frames: b - a,
            }));
        }
    }

    /// Moves so that the next block starts exactly at frame `frame` (clamped to the end).
    /// Returns where it landed. The decoder is reset and [`warmup`](Self::warmup) packets
    /// before the one that holds the frame are decoded and dropped. In an SBR stream the
    /// warm-up reaches back further, doubling, until it passes an SBR header (after a reset the
    /// high band waits for one), or to the first packet; with [`SeekWarmup::Full`] not where no
    /// earlier header helps, and also until it passes the parametric stereo header,
    /// [`HEADER_REACH`] packets at most.
    pub fn seek_frame(&mut self, frame: u64) -> Result<u64> {
        let target = frame.min(self.total);
        let raw = target + self.start_trim;
        self.skip_to = raw;
        if target >= self.total {
            self.next = self.usable;
            return Ok(self.total);
        }
        let unit = raw / self.frame_samples as u64;
        // The packet that holds the unit: the last one at or after `lead` whose first unit is at
        // or before it (it has sound: the next one starts after the unit).
        let lo = self.lead;
        let hi = self.usable;
        let k = (lo + self.starts[lo..hi].partition_point(|&s| (s as u64) <= unit))
            .saturating_sub(1)
            .max(lo);
        let full = self.seek_warmup == SeekWarmup::Full;
        let mut want = self.warmup;
        loop {
            let mut j = k;
            let mut back = 0;
            while j > lo && back < want {
                j -= 1;
                if self.src.size(j) > 0 {
                    back += 1;
                }
            }
            self.dec.reset();
            if full {
                self.dec.forget_headers();
            }
            for i in j..k {
                self.warm(i)?;
            }
            // `Frozen` also goes back, to the first packet, where no earlier header helps (SBR
            // data lost just before the target, or named by the configuration and absent):
            // seconds in a long file.
            let high_band = if full {
                self.dec.sbr_wants_earlier_header()
            } else {
                self.dec.sbr_waiting_for_header()
            } && want < self.usable;
            let stereo = full && self.dec.stereo_waiting_for_header() && want < HEADER_REACH;
            if j == lo || !(high_band || stereo) {
                break;
            }
            want = (want * 2).max(1);
        }
        #[cfg(test)]
        self.carry(k);
        self.next = k;
        Ok(target)
    }

    /// Decodes packet `i` and drops what it gives (seek warm-up).
    fn warm(&mut self, i: usize) -> Result<()> {
        let size = self.src.size(i);
        if size == 0 || size > MAX_PACKET_BYTES * self.src.blocks(i) {
            return Ok(());
        }
        self.src.read_packet(i, &mut self.pkt)?;
        let adts = adts_frame(&self.src, i);
        #[cfg(test)]
        self.carry(i);
        decode_packet(
            &mut self.dec,
            &self.pkt,
            adts,
            &mut self.block,
            &mut self.pcm,
        );
        Ok(())
    }
}

fn adts_frame<R>(src: &Container<R>, i: usize) -> Option<AdtsFrame> {
    match src {
        Container::Adts { index, .. } => Some(index.frames[i]),
        Container::Mp4(_) => None,
    }
}

fn ms_to_frames(ms: u64, rate: u32) -> u64 {
    u64::try_from(ms as u128 * rate as u128 / 1000).unwrap_or(u64::MAX)
}

fn frames_to_ms(f: u64, rate: u32) -> u64 {
    if rate == 0 {
        return 0;
    }
    u64::try_from((f as u128 * 1000 + rate as u128 / 2) / rate as u128).unwrap_or(u64::MAX)
}

/// `lj_core::Decoder` over [`AacReader`].
pub struct AacDecoder<R> {
    reader: AacReader<R>,
}

impl<R: Read + Seek> AacDecoder<R> {
    pub fn new(reader: AacReader<R>) -> Self {
        AacDecoder { reader }
    }

    pub fn reader(&self) -> &AacReader<R> {
        &self.reader
    }

    pub fn reader_mut(&mut self) -> &mut AacReader<R> {
        &mut self.reader
    }
}

impl<R: Read + Seek + Send> Decoder for AacDecoder<R> {
    fn format(&self) -> PcmFormat {
        PcmFormat {
            sample_rate: self.reader.sample_rate(),
            channels: self.reader.channels() as u16,
        }
    }

    fn channel_layout(&self) -> ChannelLayout {
        self.reader.channel_layout()
    }

    /// Exact: the frames that will be played, at the output sample rate.
    fn duration_ms(&self) -> Option<u64> {
        Some(frames_to_ms(
            self.reader.total_frames(),
            self.reader.sample_rate(),
        ))
    }

    fn read(&mut self, out: &mut Vec<f32>) -> Result<usize> {
        match self.reader.read_block(out)? {
            Some(f) => Ok(f.frames),
            None => {
                out.clear();
                Ok(0)
            }
        }
    }

    fn set_seek_warmup(&mut self, warmup: SeekWarmup) {
        self.reader.set_seek_warmup(warmup);
    }

    fn seek(&mut self, ms: u64) -> Result<u64> {
        let rate = self.reader.sample_rate();
        let f = self.reader.seek_frame(ms_to_frames(ms, rate))?;
        Ok(frames_to_ms(f, rate))
    }
}
