// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: Id3v1.kt

use crate::genre_tags;
use crate::id3_model::{Id3RawFrame, Id3Version};
use crate::id3_tags;
use crate::id3_text;
use crate::kt;
use crate::text_repair::TextRepair;

/// The standard trailer: `TAG` plus 125 bytes of fixed-width fields.
pub const TRAILER_SIZE: usize = 128;

/// ID3v1.2's `TAG+` block, which extends the fields in front of the standard one.
pub const EXTENDED_SIZE: usize = 227;

/// How many stacked `TAG` blocks [`trailer_length`] will consume.
pub const MAX_STACKED_TRAILERS: usize = 4;

/// The most trailing bytes [`trailer_length`] can ever claim.
pub const MAX_TRAILER_SIZE: usize = MAX_STACKED_TRAILERS * TRAILER_SIZE + EXTENDED_SIZE;

/// How many trailing bytes of `data` are ID3v1, between 0 and [`MAX_TRAILER_SIZE`].
pub fn trailer_length(data: &[u8]) -> usize {
    let mut start = data.len() as isize;
    let mut blocks = 0;
    while blocks < MAX_STACKED_TRAILERS && starts_with(data, start - TRAILER_SIZE as isize, b"TAG")
    {
        start -= TRAILER_SIZE as isize;
        blocks += 1;
    }
    if blocks == 0 {
        return 0;
    }
    if starts_with(data, start - EXTENDED_SIZE as isize, b"TAG+") {
        start -= EXTENDED_SIZE as isize;
    }
    (data.len() as isize - start) as usize
}

/// False when the trailer at the end of `tail` cannot be carried over whole before a rewrite drops
/// it: a `TAG+` block, or more stacked `TAG` blocks than [`trailer_length`] removes.
pub fn can_migrate(tail: &[u8]) -> bool {
    let length = trailer_length(tail);
    if length == 0 {
        return true;
    }
    let start = tail.len() as isize - length as isize;
    !starts_with(tail, start, b"TAG+") && !starts_with(tail, start - TRAILER_SIZE as isize, b"TAG")
}

/// `frames` plus a frame for every field of the active (last) `TAG` block that `frames` lack;
/// `None` when [`can_migrate`] is false.
pub fn migrate(
    tail: &[u8],
    version: Id3Version,
    frames: &[Id3RawFrame],
) -> Option<Vec<Id3RawFrame>> {
    if !can_migrate(tail) {
        return None;
    }
    if trailer_length(tail) == 0 {
        return Some(frames.to_vec());
    }
    let start = tail.len() - TRAILER_SIZE;
    let field = |offset: usize, size: usize| -> String {
        let from = start + offset;
        let mut end = from;
        while end < from + size && tail.get(end).is_some_and(|&b| b != 0) {
            end += 1;
        }
        kt::trim_end(&decode_field(tail, from, end, end == from + size)).to_string()
    };
    let mut result = frames.to_vec();
    let mut text = |id: &str, value: &str, aliases: &[&str]| {
        if !value.is_empty() && !frames.iter().any(|f| aliases.contains(&f.id.as_str())) {
            result.push(Id3RawFrame::new(
                id,
                id3_text::encode_text_frame_body(value, version),
            ));
        }
    };
    text("TIT2", &field(3, 30), &["TIT2"]);
    text("TPE1", &field(33, 30), &["TPE1"]);
    text("TALB", &field(63, 30), &["TALB"]);
    let year_id = if version == Id3Version::V2_3 {
        "TYER"
    } else {
        "TDRC"
    };
    text(year_id, &field(93, 4), &["TYER", "TDRC"]);
    let genre = tail.get(start + 127).copied().unwrap_or(255);
    if genre != 255 {
        let joined = genre_tags::split(Some(&format!("({genre})"))).join("; ");
        let value = if joined.is_empty() {
            format!("({genre})")
        } else {
            joined
        };
        text("TCON", &value, &["TCON"]);
    }
    let has_track =
        tail.get(start + 125) == Some(&0) && tail.get(start + 126).is_some_and(|&b| b != 0);
    if has_track {
        let track = tail.get(start + 126).copied().unwrap_or(0);
        text("TRCK", &track.to_string(), &["TRCK"]);
    }
    let comment_width = if has_track { 28 } else { 30 };
    let comment = field(97, comment_width);
    // Only a comment that reaches the field's width can have been cut from a v2 one.
    let cut = reaches_width(tail, start + 97, comment_width);
    let already_held = !comment.is_empty()
        && id3_tags::comment_texts(version, frames).iter().any(|held| {
            let held = held.trim_end_matches([' ', '\0']);
            held == comment || (cut && held.starts_with(comment.as_str()))
        });
    if !comment.is_empty() && !already_held {
        let description = if frames.iter().any(|f| f.id == "COMM") {
            "ID3v1"
        } else {
            ""
        };
        result.push(id3_tags::comment_frame(
            version,
            "und",
            description,
            &comment,
        ));
    }
    Some(result)
}

/// True when the field `bytes[from, from + width)` holds text up to its last byte or the one
/// before it.
fn reaches_width(bytes: &[u8], from: usize, width: usize) -> bool {
    let mut end = from;
    while end < from + width && bytes.get(end).is_some_and(|&b| b != 0) {
        end += 1;
    }
    while end > from && bytes.get(end - 1) == Some(&b' ') {
        end -= 1;
    }
    end - from + 1 >= width
}

/// One fixed-width field, its NUL padding already cut off: strict UTF-8 when its high bytes form
/// it, else Latin-1; a field filled to its width may end inside a cut UTF-8 letter.
fn decode_field(bytes: &[u8], from: usize, to: usize, filled: bool) -> String {
    let whole = id3_text::decode(id3_text::ISO_8859_1, bytes, from, to).unwrap_or_default();
    if !filled {
        return whole;
    }
    let cut = incomplete_utf8_tail(bytes, from, to);
    if cut == to || !(from..cut).any(|i| bytes.get(i).is_some_and(|&b| b >= 0x80)) {
        return whole;
    }
    TextRepair::decode_utf8_strict_range(bytes, from, cut).unwrap_or(whole)
}

/// Where a UTF-8 sequence that `bytes[from, to)` ends in the middle of begins, or `to`.
fn incomplete_utf8_tail(bytes: &[u8], from: usize, to: usize) -> usize {
    let mut lead = to as isize - 1;
    let from_i = from as isize;
    while lead >= from_i
        && lead > to as isize - 4
        && bytes.get(lead as usize).is_some_and(|&b| b & 0xC0 == 0x80)
    {
        lead -= 1;
    }
    if lead < from_i {
        return to;
    }
    let b = bytes.get(lead as usize).copied().unwrap_or(0);
    let length: isize = match b {
        0xC2..=0xDF => 2,
        0xE0..=0xEF => 3,
        0xF0..=0xF4 => 4,
        _ => return to,
    };
    if to as isize - lead < length {
        lead as usize
    } else {
        to
    }
}

fn starts_with(data: &[u8], at: isize, text: &[u8]) -> bool {
    if at < 0 {
        return false;
    }
    let at = at as usize;
    data.get(at..at + text.len()) == Some(text)
}
