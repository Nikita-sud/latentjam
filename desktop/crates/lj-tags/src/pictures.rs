// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: Pictures.kt (ImageInfo, ImageProbe, FlacPicture, CoverTarget)

use crate::kt;
use crate::tag_model::CoverEdit;

/// What a picture's header says about it. `bits_per_pixel` is FLAC's "colour depth".
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageInfo {
    pub mime: String,
    pub width: i32,
    pub height: i32,
    pub bits_per_pixel: i32,
}

/// Reads just enough of a JPEG or PNG header to name and size it.
pub struct ImageProbe;

impl ImageProbe {
    pub const JPEG: &'static str = "image/jpeg";
    pub const PNG: &'static str = "image/png";

    const PNG_SIGNATURE: [u8; 8] = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];

    /// The format and dimensions of a JPEG or PNG, or `None` for anything else or a damaged header.
    pub fn probe(bytes: &[u8]) -> Option<ImageInfo> {
        ImageProbe::png(bytes).or_else(|| ImageProbe::jpeg(bytes))
    }

    fn png(b: &[u8]) -> Option<ImageInfo> {
        if b.len() < 26 {
            return None;
        }
        if b.get(..8)? != ImageProbe::PNG_SIGNATURE {
            return None;
        }
        if kt::decode_utf8(b.get(12..16)?) != "IHDR" {
            return None;
        }
        let width = be32(b, 16)?;
        let height = be32(b, 20)?;
        let bit_depth = i32::from(*b.get(24)?);
        let channels = match *b.get(25)? {
            0 => 1,
            2 => 3,
            3 => 1,
            4 => 2,
            6 => 4,
            _ => return None,
        };
        if width <= 0 || height <= 0 {
            return None;
        }
        Some(ImageInfo {
            mime: ImageProbe::PNG.to_string(),
            width,
            height,
            bits_per_pixel: bit_depth * channels,
        })
    }

    fn jpeg(b: &[u8]) -> Option<ImageInfo> {
        if b.len() < 4 || b.first() != Some(&0xFF) || b.get(1) != Some(&0xD8) {
            return None;
        }
        let mut i = 2usize;
        while i + 4 <= b.len() {
            if *b.get(i)? != 0xFF {
                return None;
            }
            let marker = *b.get(i + 1)?;
            if marker == 0xFF {
                i += 1;
                continue;
            }
            if marker == 0x01 || (0xD0..=0xD9).contains(&marker) {
                i += 2;
                continue;
            }
            let length = be16(b, i + 2)?;
            if length < 2 {
                return None;
            }
            let is_frame_header = (0xC0..=0xCF).contains(&marker)
                && marker != 0xC4
                && marker != 0xC8
                && marker != 0xCC;
            if is_frame_header {
                if i + 10 > b.len() {
                    return None;
                }
                let precision = i32::from(*b.get(i + 4)?);
                let height = be16(b, i + 5)?;
                let width = be16(b, i + 7)?;
                let components = i32::from(*b.get(i + 9)?);
                if width <= 0 || height <= 0 {
                    return None;
                }
                return Some(ImageInfo {
                    mime: ImageProbe::JPEG.to_string(),
                    width,
                    height,
                    bits_per_pixel: precision * components,
                });
            }
            i += 2 + length as usize;
        }
        None
    }
}

fn be16(b: &[u8], at: usize) -> Option<i32> {
    let x = b.get(at..at + 2)?;
    Some((i32::from(x[0]) << 8) | i32::from(x[1]))
}

fn be32(b: &[u8], at: usize) -> Option<i32> {
    let x = b.get(at..at + 4)?;
    Some(i32::from_be_bytes([x[0], x[1], x[2], x[3]]))
}

/// The FLAC `METADATA_BLOCK_PICTURE` structure: a FLAC PICTURE block's body, and (base64-encoded)
/// the Ogg `METADATA_BLOCK_PICTURE` comment. All integers big-endian.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FlacPicture {
    pub kind: i32,
    pub mime: String,
    pub description: String,
    pub width: i32,
    pub height: i32,
    pub depth: i32,
    pub colors: i32,
    pub data: Vec<u8>,
}

impl FlacPicture {
    pub const FRONT_COVER: i32 = 3;
    pub const OTHER: i32 = 0;

    pub fn encode(&self) -> Vec<u8> {
        let mime = self.mime.as_bytes();
        let description = self.description.as_bytes();
        let mut out = Vec::with_capacity(32 + mime.len() + description.len() + self.data.len());
        // Kotlin writes each length as an Int: the low 32 bits.
        let put32 = |out: &mut Vec<u8>, value: i32| out.extend_from_slice(&value.to_be_bytes());
        put32(&mut out, self.kind);
        put32(&mut out, mime.len() as i32);
        out.extend_from_slice(mime);
        put32(&mut out, description.len() as i32);
        out.extend_from_slice(description);
        put32(&mut out, self.width);
        put32(&mut out, self.height);
        put32(&mut out, self.depth);
        put32(&mut out, self.colors);
        put32(&mut out, self.data.len() as i32);
        out.extend_from_slice(&self.data);
        out
    }

    pub fn decode(body: &[u8]) -> Option<FlacPicture> {
        let mut p = 0usize;
        let get32 = |p: &mut usize| -> Option<i64> {
            let x = body.get(*p..*p + 4)?;
            *p += 4;
            Some(i64::from(u32::from_be_bytes([x[0], x[1], x[2], x[3]])))
        };
        let take = |p: &mut usize, length: i64| -> Option<Vec<u8>> {
            if length < 0 || length > (body.len() - *p) as i64 {
                return None;
            }
            let end = *p + length as usize;
            let out = body.get(*p..end)?.to_vec();
            *p = end;
            Some(out)
        };
        let kind = get32(&mut p)?;
        let mime_length = get32(&mut p)?;
        let mime = kt::decode_utf8(&take(&mut p, mime_length)?);
        let description_length = get32(&mut p)?;
        let description = kt::decode_utf8(&take(&mut p, description_length)?);
        let width = get32(&mut p)?;
        let height = get32(&mut p)?;
        let depth = get32(&mut p)?;
        let colors = get32(&mut p)?;
        let data_length = get32(&mut p)?;
        let data = take(&mut p, data_length)?;
        if p != body.len() {
            return None;
        }
        // Kotlin's Long.toInt(): the low 32 bits.
        Some(FlacPicture {
            kind: kind as u32 as i32,
            mime,
            description,
            width: width as u32 as i32,
            height: height as u32 as i32,
            depth: depth as u32 as i32,
            colors: colors as u32 as i32,
            data,
        })
    }

    /// A front-cover picture for `bytes`, or `None` unless they probe as a `mime` image.
    pub fn front_cover(bytes: &[u8], mime: &str) -> Option<FlacPicture> {
        let info = ImageProbe::probe(bytes).filter(|i| i.mime == mime)?;
        Some(FlacPicture {
            kind: FlacPicture::FRONT_COVER,
            mime: mime.to_string(),
            description: String::new(),
            width: info.width,
            height: info.height,
            depth: info.bits_per_pixel,
            colors: 0,
            data: bytes.to_vec(),
        })
    }
}

/// Which picture is "the cover", in every format that types its pictures.
pub struct CoverTarget;

impl CoverTarget {
    /// Index of the first front cover, else of the first "other" picture, else `None`.
    pub fn index(types: &[i32]) -> Option<usize> {
        types
            .iter()
            .position(|&t| t == FlacPicture::FRONT_COVER)
            .or_else(|| types.iter().position(|&t| t == FlacPicture::OTHER))
    }

    /// The new cover's header facts, or `None` when its bytes are not the image its mime claims.
    pub fn replacement(edit: &CoverEdit) -> Option<ImageInfo> {
        match edit {
            CoverEdit::Replace { bytes, mime } => {
                ImageProbe::probe(bytes).filter(|i| &i.mime == mime)
            }
            _ => None,
        }
    }
}
