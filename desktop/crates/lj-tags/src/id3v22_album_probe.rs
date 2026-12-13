// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: Id3v22AlbumProbe.kt

use crate::id3_codec;
use crate::id3_text;
use crate::kt;
use crate::tag_facts::EmbeddedTagFacts;
use crate::tag_io::Source;

const HEADER: i64 = id3_codec::HEADER_SIZE as i64;
const FRAME_HEADER: i64 = 6;
const VERSION_2_2: u8 = 2;

/// Frames looked at; a real tag has a few dozen, a corrupt one must not loop.
const MAX_FRAMES: usize = 4_096;
const MAX_ALBUM_BYTES: i64 = 4 * 1024;

/// Facts with only the album set (`None` album when the tag names none); `None` when there is no
/// ID3v2.2 tag or its frames cannot be followed.
pub fn read(source: &dyn Source) -> Option<EmbeddedTagFacts> {
    if source.length() < HEADER {
        return None;
    }
    let header = source.read(0, HEADER)?;
    if !id3_codec::looks_like_tag(&header) || *header.get(3)? != VERSION_2_2 {
        return None;
    }
    // Bit 7 is unsynchronisation, bit 6 the compression nobody defined; the rest must be clear.
    if *header.get(4)? == 0xFF || *header.get(5)? != 0 {
        return None;
    }
    let size = id3_codec::read_syncsafe(&header, 6)?;
    let end = HEADER + i64::from(size);
    if size <= 0 || end > source.length() {
        return None;
    }
    let mut position = HEADER;
    let mut album: Option<String> = None;
    for _ in 0..MAX_FRAMES {
        // What is left cannot hold a frame, or padding begins: the tag was walked whole.
        if end - position < FRAME_HEADER {
            return Some(EmbeddedTagFacts::album_only(album));
        }
        let frame = source.read(position, FRAME_HEADER)?;
        if *frame.first()? == 0 {
            return Some(EmbeddedTagFacts::album_only(album));
        }
        if !frame
            .get(..3)?
            .iter()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
        {
            return None;
        }
        let length = (i64::from(*frame.get(3)?) << 16)
            | (i64::from(*frame.get(4)?) << 8)
            | i64::from(*frame.get(5)?);
        let body = position + FRAME_HEADER;
        if length > end - body {
            return None;
        }
        if album.is_none() && frame.get(..3)? == b"TAL" && length > 1 {
            if length > MAX_ALBUM_BYTES {
                return None;
            }
            let text = source.read(body, length)?;
            // An encoding byte, then the text; a name that cannot be decoded is still a name.
            let decoded = id3_text::decode(*text.first()?, &text, 1, text.len())?;
            let name = kt::trim(kt::substring_before(&decoded, '\0'));
            album = (!name.is_empty()).then(|| name.to_string());
        }
        position = body + length;
    }
    None
}
