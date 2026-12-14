// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! What part of an outside controller's play request can play (port of `PlayableRequest.kt`).

/// What a controller's request comes to: `items` in the order asked, starting on row `start_index`
/// of them at `start_position_ms`. `None` for the row leaves the choice to the player; `None` for
/// the position starts the track from its beginning.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlayableRequest<T> {
    pub items: Vec<T>,
    pub start_index: Option<i32>,
    pub start_position_ms: Option<i64>,
}

/// The part of a controller's request that can play. `rows` are the items it asked for, in order,
/// each resolved to something playable, or `None` where nothing in the library matched.
///
/// Rows that cannot play are left out, and the start follows the row the request named,
/// `start_index` (`None` leaves it to the player). When that row cannot play, the next row that can
/// takes its place, or the last one before it when none follows, from the track's beginning: the
/// requested position was a point in another track. A start past the end of the request lands on
/// its last row the same way (a player rejecting a row past the end midway through replacing its
/// queue is left stuck).
///
/// `None` when the request asked for rows and none of them can play: installed as asked, that
/// empty list would stop playback and wipe the queue that was playing. A request for no rows at
/// all passes as it came, as does one that can play in full.
pub fn playable_request<T: Clone>(
    rows: &[Option<T>],
    start_index: Option<i32>,
    start_position_ms: Option<i64>,
) -> Option<PlayableRequest<T>> {
    let items: Vec<T> = rows.iter().flatten().cloned().collect();
    if items.is_empty() && !rows.is_empty() {
        return None;
    }
    let start = match start_index {
        Some(start) if !items.is_empty() => start,
        _ => {
            return Some(PlayableRequest {
                items,
                start_index,
                start_position_ms,
            })
        }
    };
    let end = (start as i64).clamp(0, rows.len() as i64) as usize;
    let playable_before = rows[..end].iter().filter(|row| row.is_some()).count() as i32;
    let last_index = items.len() as i32 - 1;
    let start_row_plays = start >= 0 && rows.get(start as usize).is_some_and(Option::is_some);
    Some(PlayableRequest {
        items,
        start_index: Some(playable_before.min(last_index)),
        start_position_ms: if start_row_plays {
            start_position_ms
        } else {
            None
        },
    })
}

/// One row of a controller's request as it arrived. A row that `carries_audio` is complete and
/// plays as it came. Any other names a library track by `media_id`, empty for none, or searches
/// for the words of `search_query`, `None` when it does not search.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestedRow {
    pub media_id: String,
    pub search_query: Option<String>,
    /// Kotlin's default is `false`.
    pub carries_audio: bool,
}

/// Whether a controller's request leaves the music to the app: it asks for rows, and every one of
/// them is a search with no words that names no track. A voice assistant sends "play music on
/// LatentJam" that way, meaning "play anything". Read as a search, no words find nothing, and the
/// request would be refused like one that cannot play.
pub fn asks_for_anything(rows: &[RequestedRow]) -> bool {
    !rows.is_empty()
        && rows.iter().all(|row| {
            !row.carries_audio
                && is_blank(&row.media_id)
                && row.search_query.as_deref().is_some_and(is_blank)
        })
}

/// Kotlin's `CharSequence.isBlank()` on the JVM: every char is `Char.isWhitespace()`, which is
/// `Character.isWhitespace(c) || Character.isSpaceChar(c)`. That differs from Rust's
/// `char::is_whitespace` in U+001C..U+001F (blank in Kotlin) and U+0085 (not blank in Kotlin).
fn is_blank(s: &str) -> bool {
    s.chars().all(|c| {
        matches!(
            c,
            '\t' | '\n'
                | '\u{000B}'
                | '\u{000C}'
                | '\r'
                | '\u{001C}'..='\u{001F}'
                | ' '
                | '\u{00A0}'
                | '\u{1680}'
                | '\u{2000}'..='\u{200A}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202F}'
                | '\u{205F}'
                | '\u{3000}'
        )
    })
}

#[cfg(test)]
mod tests;
