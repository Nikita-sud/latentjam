// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: Mp4AlbumProbe.kt
//
// Kotlin throws a private `Malformed` exception through the walk; here it is `Err(Malformed)`.

use crate::kt;
use crate::tag_facts::EmbeddedTagFacts;
use crate::tag_io::Source;

/// Boxes looked at per level; a real file has a handful, a corrupt one must not loop.
const MAX_BOXES: usize = 4_096;
const MAX_ALBUM_BYTES: i64 = 4 * 1024;
const DATA_UTF16: i64 = 2;
/// A day: longer is a broken header, not a track.
const MAX_DURATION_MS: i64 = 24 * 60 * 60 * 1000;
const ALBUM: &[u8; 4] = b"\xA9alb";

/// A box that runs past its parent or the file: the structure cannot be followed.
struct Malformed;

struct Box {
    body: i64,
    end: i64,
}

/// Facts with only the album (and, when the movie header gives it, the length) set; `None` when
/// the source is not MP4 or its boxes cannot be followed.
pub fn read(source: &dyn Source) -> Option<EmbeddedTagFacts> {
    match album(source) {
        Err(Malformed) => None,
        Ok(None) => None,
        Ok(Some(facts)) => {
            // A movie header that cannot be followed costs the length only.
            let length = duration_ms(source).unwrap_or(None);
            Some(match length {
                None => facts,
                Some(ms) => EmbeddedTagFacts {
                    duration_ms: Some(ms),
                    ..facts
                },
            })
        }
    }
}

/// The movie's length from `moov/mvhd`, or `None` when the header gives none.
fn duration_ms(source: &dyn Source) -> Result<Option<i64>, Malformed> {
    let Some(moov) = child(source, 0, source.length(), b"moov")? else {
        return Ok(None);
    };
    let Some(mvhd) = child(source, moov.body, moov.end, b"mvhd")? else {
        return Ok(None);
    };
    let version = *source
        .read(mvhd.body, 1)
        .ok_or(Malformed)?
        .first()
        .ok_or(Malformed)?;
    let (timescale, duration) = if version == 1 {
        if mvhd.end - mvhd.body < 32 {
            return Err(Malformed);
        }
        let fields = source.read(mvhd.body + 20, 12).ok_or(Malformed)?;
        (
            u32_at(&fields, 0)?,
            (u32_at(&fields, 4)? << 32) | u32_at(&fields, 8)?,
        )
    } else {
        if mvhd.end - mvhd.body < 20 {
            return Err(Malformed);
        }
        let fields = source.read(mvhd.body + 12, 8).ok_or(Malformed)?;
        let d = u32_at(&fields, 4)?;
        (u32_at(&fields, 0)?, if d == 0xFFFF_FFFF { -1 } else { d })
    };
    if timescale <= 0 || duration <= 0 {
        return Ok(None);
    }
    // Seconds first: duration times a thousand overflows for a long file with a fine timescale.
    // Kotlin's Long arithmetic wraps where a huge duration still overflows; so does this.
    let ms = (duration / timescale)
        .wrapping_mul(1000)
        .wrapping_add(duration % timescale * 1000 / timescale);
    Ok((1..=MAX_DURATION_MS).contains(&ms).then_some(ms))
}

fn album(source: &dyn Source) -> Result<Option<EmbeddedTagFacts>, Malformed> {
    let Some(head) = source.read(0, 8) else {
        return Ok(None);
    };
    if head.get(4..8) != Some(b"ftyp") {
        return Ok(None);
    }
    let Some(moov) = child(source, 0, source.length(), b"moov")? else {
        return Ok(None);
    };
    let udta = child(source, moov.body, moov.end, b"udta")?;
    let mut metas = Vec::new();
    if let Some(u) = &udta {
        if let Some(m) = child(source, u.body, u.end, b"meta")? {
            metas.push(m);
        }
    }
    if let Some(m) = child(source, moov.body, moov.end, b"meta")? {
        metas.push(m);
    }
    for meta in &metas {
        let start = meta_body(source, meta)?;
        let Some(ilst) = child(source, start, meta.end, b"ilst")? else {
            continue;
        };
        let Some(item) = child(source, ilst.body, ilst.end, ALBUM)? else {
            continue;
        };
        // The first `data` that holds text: a blank one before it is no album.
        let mut position = item.body;
        while let Some(data) = child(source, position, item.end, b"data")? {
            // A data box's payload starts with a type indicator and a locale, four bytes each.
            let found = text(source, data.body + 8, data.end, |bytes| {
                // The well-known type: the low 24 bits of the indicator; 1 is UTF-8, 2 UTF-16BE.
                let kind = u32_at(&source.read(data.body, 4).ok_or(Malformed)?, 0)? & 0xFF_FFFF;
                Ok(if kind == DATA_UTF16 {
                    utf16(bytes)
                } else {
                    kt::decode_utf8(bytes)
                })
            })?;
            if let Some(t) = found {
                return Ok(Some(EmbeddedTagFacts::album_only(Some(t))));
            }
            position = data.end;
        }
    }
    // 3GPP's own album box: version and flags, a language code, then the title.
    if let Some(u) = &udta {
        if let Some(albm) = child(source, u.body, u.end, b"albm")? {
            let found = text(source, albm.body + 6, albm.end, |bytes| {
                Ok(kt::decode_utf8(bytes).trim_end_matches('\0').to_string())
            })?;
            if let Some(t) = found {
                return Ok(Some(EmbeddedTagFacts::album_only(Some(t))));
            }
        }
    }
    // Well-formed, and no album anywhere the system scanner would look: the file names none.
    Ok(Some(EmbeddedTagFacts::default()))
}

/// The trimmed text from `start` to `end` (bounded), or `None` when blank.
fn text(
    source: &dyn Source,
    start: i64,
    end: i64,
    decode: impl FnOnce(&[u8]) -> Result<String, Malformed>,
) -> Result<Option<String>, Malformed> {
    let count = (end - start).clamp(0, MAX_ALBUM_BYTES);
    let bytes = source.read(start, count).ok_or(Malformed)?;
    let decoded = decode(&bytes)?;
    let t = kt::trim(&decoded);
    Ok((!t.is_empty()).then(|| t.to_string()))
}

/// The first box of `kind` directly inside `start..end`; `None` when there is none.
fn child(
    source: &dyn Source,
    start: i64,
    end: i64,
    kind: &[u8; 4],
) -> Result<Option<Box>, Malformed> {
    let mut position = start;
    for _ in 0..MAX_BOXES {
        if position == end {
            return Ok(None);
        }
        // Fewer than a header's bytes left: QuickTime ends `udta` with a four-byte zero terminator.
        if position + 8 > end {
            let rest = source.read(position, end - position).ok_or(Malformed)?;
            if rest.iter().all(|&b| b == 0) {
                return Ok(None);
            }
            return Err(Malformed);
        }
        let header = source.read(position, 8).ok_or(Malformed)?;
        let size32 = u32_at(&header, 0)?;
        let (header_size, size) = match size32 {
            0 => (8, end - position),
            1 => {
                let large = source.read(position + 8, 8).ok_or(Malformed)?;
                (16, (u32_at(&large, 0)? << 32) | u32_at(&large, 4)?)
            }
            _ => (8, size32),
        };
        if size < header_size || size > end - position {
            return Err(Malformed);
        }
        if header.get(4..8) == Some(kind.as_slice()) {
            return Ok(Some(Box {
                body: position + header_size,
                end: position + size,
            }));
        }
        position += size;
    }
    Err(Malformed)
}

/// Where a `meta` box's children start: ISO `meta` has four bytes of version and flags first.
fn meta_body(source: &dyn Source, meta: &Box) -> Result<i64, Malformed> {
    let peek = source.read(meta.body, 8).ok_or(Malformed)?;
    Ok(if peek.get(4..8) == Some(b"hdlr") {
        meta.body
    } else {
        meta.body + 4
    })
}

fn u32_at(b: &[u8], at: usize) -> Result<i64, Malformed> {
    let x = b.get(at..at + 4).ok_or(Malformed)?;
    Ok(i64::from(u32::from_be_bytes([x[0], x[1], x[2], x[3]])))
}

fn utf16(bytes: &[u8]) -> String {
    String::from_utf16_lossy(&crate::id3_text::utf16_units(bytes, true))
}
