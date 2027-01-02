// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Audio sample entries (`stsd`): the ISO `AudioSampleEntry`, QuickTime sound descriptions
//! versions 0, 1 and 2, and the codec configuration boxes this crate understands: the ALAC magic
//! cookie (`alac`, also inside a QuickTime `wave` atom), the MPEG-4 elementary stream
//! descriptor (`esds`, ISO/IEC 14496-1 descriptors) and the FLAC specific box (`dfLa`, from
//! "Encapsulation of FLAC in ISO Base Media File Format").

use lj_core::Result;

use crate::boxes::{children, corrupt, find, Bytes};

/// The channel layout atom (`chan`, Core Audio's `AudioChannelLayout` header).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChannelLayout {
    /// `mChannelLayoutTag`: `(n << 16) | channels` for the predefined layouts.
    pub tag: u32,
    /// `mChannelBitmap`, used when `tag` is `kAudioChannelLayoutTag_UseChannelBitmap` (1 << 16).
    pub bitmap: u32,
    /// `mNumberChannelDescriptions` (the descriptions themselves are not kept).
    pub descriptions: u32,
}

/// The MPEG-4 decoder configuration from an `esds` box.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EsDescriptor {
    pub es_id: u16,
    /// `objectTypeIndication`: 0x40 is MPEG-4 audio (AAC and friends), 0x66..0x68 MPEG-2 AAC,
    /// 0x69 / 0x6B MPEG-1/2 audio (MP3).
    pub object_type: u8,
    /// `streamType` (5 is audio).
    pub stream_type: u8,
    pub buffer_size: u32,
    pub max_bitrate: u32,
    pub avg_bitrate: u32,
    /// The `DecoderSpecificInfo` bytes: for MPEG-4 audio the AudioSpecificConfig.
    pub decoder_specific: Vec<u8>,
}

/// Codec configuration found in the sample entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CodecConfig {
    /// The ALAC magic cookie as Apple's decoder takes it: the 24-byte `ALACSpecificConfig`
    /// followed by whatever else the `alac` box held (usually nothing, sometimes a `chan` atom).
    Alac(Vec<u8>),
    /// `mp4a` (or another entry) with an `esds` box.
    Esds(EsDescriptor),
    /// `fLaC` with a `dfLa` box: the FLAC metadata blocks (STREAMINFO first, each with its
    /// 4-byte block header), without the box's version and flags.
    Flac(Vec<u8>),
    /// No configuration this crate knows.
    None,
}

/// The first sample entry of the audio track.
#[derive(Clone, Debug, PartialEq)]
pub struct AudioSampleEntry {
    /// The entry's type: `alac`, `mp4a`, `enca`, `lpcm`, ...
    pub fourcc: [u8; 4],
    /// The original format named by a `frma` atom (in `sinf` for protected entries, in `wave`
    /// for QuickTime sound descriptions), if there is one.
    pub original_format: Option<[u8; 4]>,
    /// Sound description version (0; QuickTime 1 or 2).
    pub version: u16,
    pub channels: u32,
    pub sample_size: u32,
    /// Sample rate from the 16.16 field, or from the 64-bit float of a version 2 description.
    /// Rates above 65535 Hz do not fit the 16.16 field; codecs carry their own (the ALAC cookie
    /// does).
    pub sample_rate: f64,
    pub config: CodecConfig,
    pub channel_layout: Option<ChannelLayout>,
}

impl AudioSampleEntry {
    /// The codec: the original format for protected or wrapped entries, else the entry type.
    pub fn codec(&self) -> [u8; 4] {
        match (&self.fourcc, self.original_format) {
            (b"enca", Some(f)) => f,
            _ => self.fourcc,
        }
    }

    /// The ALAC magic cookie, if this is an ALAC entry with one.
    pub fn alac_cookie(&self) -> Option<&[u8]> {
        match &self.config {
            CodecConfig::Alac(c) if self.codec() == *b"alac" => Some(c),
            _ => None,
        }
    }

    /// The FLAC metadata blocks, if this is a `fLaC` entry with a `dfLa` box.
    pub fn flac_metadata(&self) -> Option<&[u8]> {
        match &self.config {
            CodecConfig::Flac(m) if self.codec() == *b"fLaC" => Some(m),
            _ => None,
        }
    }

    /// The `esds` configuration, if there is one.
    pub fn esds(&self) -> Option<&EsDescriptor> {
        match &self.config {
            CodecConfig::Esds(e) => Some(e),
            _ => None,
        }
    }
}

/// True when every byte of `data` belongs to a well-formed child box.
fn clean_children(data: &[u8]) -> bool {
    let mut used = 0usize;
    for b in children(data) {
        match b {
            Ok(b) => used += b.body.len() + 8,
            Err(_) => return false,
        }
    }
    // Trailing bytes under 8 (a 32-bit terminator) are tolerated by `children`.
    used <= data.len()
}

/// Parses the body of `stsd`; `stsd_version` 1 means ISO's AudioSampleEntryV1 layout.
pub(crate) fn parse_stsd(body: &[u8]) -> Result<(AudioSampleEntry, u32)> {
    let mut b = Bytes::new(body);
    let (stsd_version, _) = b.full_header()?;
    let count = b.u32()?;
    if count == 0 {
        return Err(corrupt("stsd has no sample entry"));
    }
    let first = children(b.rest())
        .next()
        .ok_or_else(|| corrupt("stsd has no sample entry"))??;
    Ok((
        parse_audio_entry(first.kind, first.body, stsd_version)?,
        count,
    ))
}

/// Parses one audio sample entry body (after the box header).
pub(crate) fn parse_audio_entry(
    fourcc: [u8; 4],
    body: &[u8],
    stsd_version: u8,
) -> Result<AudioSampleEntry> {
    let mut b = Bytes::new(body);
    b.skip(6)?; // reserved
    let _data_ref = b.u16()?;
    let version = b.u16()?;
    let _revision = b.u16()?;
    let _vendor = b.u32()?;
    let mut channels = b.u16()? as u32;
    let mut sample_size = b.u16()? as u32;
    let _compression_id = b.u16()?;
    let _packet_size = b.u16()?;
    let rate_fixed = b.u32()?;
    let mut sample_rate = (rate_fixed >> 16) as f64 + (rate_fixed & 0xFFFF) as f64 / 65536.0;
    let base = b.pos(); // 28

    // Where the child boxes start depends on the description version; a stsd of version 1 is
    // ISO's AudioSampleEntryV1 (no extra fields). Take the first layout whose rest parses as
    // boxes.
    let mut candidates: Vec<usize> = Vec::with_capacity(2);
    if stsd_version == 0 {
        match version {
            1 => candidates.push(base + 16),
            2 => candidates.push(base + 36),
            _ => {}
        }
    }
    candidates.push(base);
    let mut ext_start = None;
    for c in candidates {
        if c <= body.len() && clean_children(&body[c..]) {
            ext_start = Some(c);
            break;
        }
    }
    let ext_start = ext_start.unwrap_or(body.len().min(base));
    if stsd_version == 0 && version == 2 && ext_start == base + 36 {
        let mut v2 = Bytes::new(&body[base..]);
        let _size_of_struct = v2.u32()?;
        sample_rate = f64::from_bits(v2.u64()?);
        channels = v2.u32()?;
        let _always = v2.u32()?;
        sample_size = v2.u32()?;
    }
    if !sample_rate.is_finite() || sample_rate < 0.0 {
        sample_rate = 0.0;
    }
    let ext = &body[ext_start..];

    let mut entry = AudioSampleEntry {
        fourcc,
        original_format: None,
        version,
        channels,
        sample_size,
        sample_rate,
        config: CodecConfig::None,
        channel_layout: None,
    };
    scan_extensions(ext, &mut entry, 0)?;
    Ok(entry)
}

/// Looks through the extension boxes of a sample entry (and a `wave` atom inside it).
fn scan_extensions(ext: &[u8], entry: &mut AudioSampleEntry, depth: u32) -> Result<()> {
    for child in children(ext) {
        let Ok(child) = child else {
            break;
        };
        match &child.kind {
            b"alac" => {
                if let Some(cookie) = alac_cookie(child.body) {
                    if entry.channel_layout.is_none() {
                        entry.channel_layout = find(&cookie[24..], b"chan").and_then(parse_chan);
                    }
                    if !matches!(entry.config, CodecConfig::Alac(_)) {
                        entry.config = CodecConfig::Alac(cookie);
                    }
                }
            }
            b"esds" => {
                if matches!(entry.config, CodecConfig::None) {
                    entry.config = CodecConfig::Esds(parse_esds(child.body)?);
                }
            }
            // A full box (version 0, flags 0) around the metadata blocks; STREAMINFO (type 0,
            // 34 bytes) must come first.
            b"dfLa" => {
                let b = child.body;
                if matches!(entry.config, CodecConfig::None)
                    && b.len() >= 4 + 4 + 34
                    && b[0] == 0
                    && b[4] & 0x7F == 0
                {
                    entry.config = CodecConfig::Flac(b[4..].to_vec());
                }
            }
            b"chan" => {
                if entry.channel_layout.is_none() {
                    entry.channel_layout = parse_chan(child.body);
                }
            }
            b"frma" => {
                if child.body.len() >= 4 && entry.original_format.is_none() {
                    entry.original_format =
                        Some([child.body[0], child.body[1], child.body[2], child.body[3]]);
                }
            }
            b"wave" | b"sinf" if depth < 2 => scan_extensions(child.body, entry, depth + 1)?,
            // The QuickTime `wave` atom repeats the format as an atom holding 4 zero bytes (or
            // the old codec header); `esds` follows it as a sibling.
            _ => {}
        }
    }
    Ok(())
}

/// The ALAC magic cookie from an `alac` box body: a full-box header (version and flags) and the
/// 24-byte ALACSpecificConfig. Some writers leave the full-box header out; a frame length is
/// never 0, so four zero bytes in front are the header.
fn alac_cookie(body: &[u8]) -> Option<Vec<u8>> {
    let start = if body.len() >= 28 && body[..4] == [0, 0, 0, 0] {
        4
    } else {
        0
    };
    let c = &body[start..];
    if c.len() < 24 {
        return None;
    }
    Some(c.to_vec())
}

fn parse_chan(body: &[u8]) -> Option<ChannelLayout> {
    let mut b = Bytes::new(body);
    b.full_header().ok()?;
    Some(ChannelLayout {
        tag: b.u32().ok()?,
        bitmap: b.u32().ok()?,
        descriptions: b.u32().ok()?,
    })
}

/// An expandable descriptor length (ISO/IEC 14496-1 8.3.3): up to four bytes of 7 bits.
fn desc_len(b: &mut Bytes<'_>) -> Result<usize> {
    let mut n = 0usize;
    for _ in 0..4 {
        let c = b.u8()?;
        n = (n << 7) | (c & 0x7F) as usize;
        if c & 0x80 == 0 {
            return Ok(n);
        }
    }
    Ok(n)
}

/// Reads one descriptor's tag and body.
fn descriptor<'a>(b: &mut Bytes<'a>) -> Result<(u8, &'a [u8])> {
    let tag = b.u8()?;
    let len = desc_len(b)?;
    // Some writers give a length past the box; take what is there.
    let len = len.min(b.remaining());
    Ok((tag, b.take(len)?))
}

/// Parses an `esds` body: ES_Descriptor (tag 3) holding a DecoderConfigDescriptor (tag 4)
/// holding a DecoderSpecificInfo (tag 5). A bare DecoderConfigDescriptor is accepted too.
pub(crate) fn parse_esds(body: &[u8]) -> Result<EsDescriptor> {
    let mut b = Bytes::new(body);
    b.full_header()?;
    let (tag, es) = descriptor(&mut b)?;
    let mut out = EsDescriptor::default();
    let dcd: &[u8] = match tag {
        0x03 => {
            let mut e = Bytes::new(es);
            out.es_id = e.u16()?;
            let flags = e.u8()?;
            if flags & 0x80 != 0 {
                e.skip(2)?; // dependsOn_ES_ID
            }
            if flags & 0x40 != 0 {
                let n = e.u8()? as usize;
                e.skip(n)?; // URL
            }
            if flags & 0x20 != 0 {
                e.skip(2)?; // OCR_ES_Id
            }
            let mut found = None;
            while e.remaining() >= 2 {
                let (t, d) = descriptor(&mut e)?;
                if t == 0x04 {
                    found = Some(d);
                    break;
                }
            }
            found.ok_or_else(|| corrupt("esds without a decoder configuration"))?
        }
        0x04 => es,
        _ => return Err(corrupt("esds does not start with an ES descriptor")),
    };
    let mut d = Bytes::new(dcd);
    out.object_type = d.u8()?;
    out.stream_type = d.u8()? >> 2;
    out.buffer_size = d.u24()?;
    out.max_bitrate = d.u32()?;
    out.avg_bitrate = d.u32()?;
    while d.remaining() >= 2 {
        let (t, info) = descriptor(&mut d)?;
        if t == 0x05 {
            out.decoder_specific = info.to_vec();
            break;
        }
    }
    Ok(out)
}
