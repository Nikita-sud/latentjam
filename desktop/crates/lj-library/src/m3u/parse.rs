// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: app/PlaylistM3u.kt (parseM3u, parseM3uName, the private id hint).

//! Extended or plain M3U text into entries. The format has no guarantees, only conventions: a
//! locator per line, optionally announced by `#EXTINF:<seconds>,<Artist - Title>`, and other
//! `#` lines that are comments to whoever does not know them.

use crate::kt;
use crate::track::TrackId;

/// Keeps an untrusted M3U from expanding into an unbounded in-memory entry list. A file with more
/// rows fails as a whole rather than coming back as a plausible-looking truncated list.
pub const MAX_M3U_ENTRIES: usize = 100_000;

/// The longest locator line read as one: past it no file system has a path (Windows' long paths
/// stop at 32,767 UTF-16 units, Linux and macOS at 4,096 bytes), so the line is reported as too
/// long instead of being copied into an entry and compared with every library path.
pub const MAX_LOCATOR_BYTES: usize = 32 * 1024;

/// How much of a line an entry keeps when the line itself is unusable: enough to show it.
const SHOWN_PREFIX_CHARS: usize = 200;

/// The longest EXTINF label, `#EXTALB` or `#EXTART` value kept; a longer one is cut there.
const MAX_LABEL_BYTES: usize = 4 * 1024;

/// A private comment paired with a real path when that row has no title to match on import.
/// Standards-compliant players ignore it; LatentJam recovers the exact id on the same machine.
pub(crate) const PRIVATE_ID_HINT_PREFIX: &str = "#LATENTJAM-TRACK-ID:";

/// Why a locator line cannot name a file at all.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LineFlaw {
    /// Longer than [`MAX_LOCATOR_BYTES`].
    TooLong,
    /// Holds a NUL or another control character no path can: binary data, most likely.
    ControlCharacters,
}

/// One locator line of a playlist with whatever the lines before it said about it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct M3uEntry {
    /// The 1-based line number of the locator in the text.
    pub line: usize,
    /// The locator, trimmed; cut to its first characters when [`flaw`](Self::flaw) is set.
    pub locator: String,
    /// What makes the locator unusable, if anything.
    pub flaw: Option<LineFlaw>,
    /// The EXTINF label's artist: the part before its first ` - `.
    pub artist: Option<String>,
    /// The EXTINF label's title: the part after its first ` - `, or the whole label.
    pub title: Option<String>,
    /// The EXTINF duration in whole seconds, when positive (`-1` means unknown).
    pub duration_seconds: Option<i64>,
    /// `#EXTALB:` before this row.
    pub album_hint: Option<String>,
    /// `#EXTART:` before this row (often the album artist, so never used to rule a track out).
    pub artist_hint: Option<String>,
    /// `#LATENTJAM-TRACK-ID:` before this row: the id of the track on the machine that wrote it.
    pub private_id: Option<TrackId>,
}

/// A parsed playlist.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ParsedM3u {
    /// The first `#PLAYLIST:` line's name, trimmed; `None` when blank or absent.
    pub name: Option<String>,
    /// The entries in file order; empty when [`too_many_entries`](Self::too_many_entries).
    pub entries: Vec<M3uEntry>,
    /// The file has more than [`MAX_M3U_ENTRIES`] rows and was not read.
    pub too_many_entries: bool,
}

/// What the `#` lines before a locator said about it.
#[derive(Default)]
struct Pending {
    artist: Option<String>,
    title: Option<String>,
    duration_seconds: Option<i64>,
    album: Option<String>,
    artist_hint: Option<String>,
    private_id: Option<TrackId>,
}

/// Parses extended or plain M3U text. Lines end in LF, CRLF or a lone CR; each is trimmed, blank
/// ones are skipped, and `#` lines this reader does not know are comments. Byte order marks at
/// the head of the text are dropped: behind one, `#EXTM3U` would read as a locator.
pub fn parse_m3u(text: &str) -> ParsedM3u {
    let text = text.trim_start_matches('\u{FEFF}');
    let mut parsed = ParsedM3u::default();
    let mut name_seen = false;
    let mut pending = Pending::default();
    for (index, raw) in lines(text).enumerate() {
        let line = kt::trim(raw);
        if line.is_empty() {
            continue;
        }
        if let Some(body) = directive(line, "#EXTINF:") {
            let (seconds, label) = extinf(body);
            pending.duration_seconds = seconds;
            // "Artist - Title" is convention, not contract; a label without the separator is a
            // title with no artist.
            match label.find(" - ").filter(|&at| at > 0) {
                Some(at) => {
                    pending.artist = non_empty(kt::trim(&label[..at]));
                    pending.title = non_empty(kt::trim(&label[at + 3..]));
                }
                None => {
                    pending.artist = None;
                    pending.title = non_empty(label);
                }
            }
        } else if let Some(body) = directive(line, PRIVATE_ID_HINT_PREFIX) {
            // A malformed later hint clears an earlier one instead of lending stale identity to
            // the next locator row.
            pending.private_id = kt::decode_hex(body).map(TrackId);
        } else if let Some(body) = directive(line, "#PLAYLIST:") {
            if !name_seen {
                name_seen = true;
                parsed.name = non_empty(kt::trim(body));
            }
        } else if let Some(body) = directive(line, "#EXTALB:") {
            pending.album = non_empty(kt::trim(body));
        } else if let Some(body) = directive(line, "#EXTART:") {
            pending.artist_hint = non_empty(kt::trim(body));
        } else if line.starts_with('#') {
            // A comment, or a directive of another player's.
        } else {
            if parsed.entries.len() == MAX_M3U_ENTRIES {
                return ParsedM3u {
                    name: parsed.name,
                    entries: Vec::new(),
                    too_many_entries: true,
                };
            }
            let flaw = if line.len() > MAX_LOCATOR_BYTES {
                Some(LineFlaw::TooLong)
            } else if line.chars().any(is_control) {
                Some(LineFlaw::ControlCharacters)
            } else {
                None
            };
            let locator = match flaw {
                None => line.to_string(),
                Some(_) => shown_prefix(line),
            };
            let taken = std::mem::take(&mut pending);
            parsed.entries.push(M3uEntry {
                line: index + 1,
                locator,
                flaw,
                artist: taken.artist,
                title: taken.title,
                duration_seconds: taken.duration_seconds,
                album_hint: taken.album,
                artist_hint: taken.artist_hint,
                private_id: taken.private_id,
            });
        }
    }
    parsed
}

/// The lines of `text` as Kotlin's `lineSequence()` splits them: at LF, CRLF and a lone CR.
fn lines(text: &str) -> impl Iterator<Item = &str> {
    let mut rest = Some(text);
    std::iter::from_fn(move || {
        let current = rest?;
        match current.find(['\n', '\r']) {
            Some(at) => {
                let after = if current[at..].starts_with("\r\n") {
                    at + 2
                } else {
                    at + 1
                };
                rest = Some(&current[after..]);
                Some(&current[..at])
            }
            None => {
                rest = None;
                Some(current)
            }
        }
    })
}

/// The rest of `line` after `prefix`, compared ignoring ASCII case, as the phone's
/// `startsWith(prefix, ignoreCase = true)` does for these ASCII directives.
fn directive<'a>(line: &'a str, prefix: &str) -> Option<&'a str> {
    let head = line.as_bytes().get(..prefix.len())?;
    // An ASCII prefix that matches ends on a character boundary.
    head.eq_ignore_ascii_case(prefix.as_bytes())
        .then(|| &line[prefix.len()..])
}

/// The duration and the label of an EXTINF body (`306,Artist - Title`).
///
/// The duration is the first word before the first comma outside double quotes, so extended
/// attributes (`-1 tvg-name="a, b",Title`) leave the label alone. Whole seconds are kept; a
/// fractional duration (`306.5`, as HLS writes) counts its whole seconds; zero, negative or
/// unreadable means unknown.
fn extinf(body: &str) -> (Option<i64>, &str) {
    let mut quoted = false;
    let comma = body.char_indices().find_map(|(at, c)| match c {
        '"' => {
            quoted = !quoted;
            None
        }
        ',' if !quoted => Some(at),
        _ => None,
    });
    let (head, label) = match comma {
        Some(at) => (&body[..at], kt::trim(&body[at + 1..])),
        None => (body, ""),
    };
    let label = cut(label, MAX_LABEL_BYTES);
    let word = kt::trim(head).split_whitespace().next().unwrap_or("");
    (duration_seconds(word), label)
}

/// `306`, `+306` or `306.5` as whole seconds, when positive.
fn duration_seconds(word: &str) -> Option<i64> {
    let unsigned = word.strip_prefix('+').unwrap_or(word);
    let (whole, fraction) = match unsigned.split_once('.') {
        Some((whole, fraction)) => (whole, Some(fraction)),
        None => (unsigned, None),
    };
    if whole.is_empty()
        || !whole.bytes().all(|b| b.is_ascii_digit())
        || fraction.is_some_and(|f| f.is_empty() || !f.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    whole.parse::<i64>().ok().filter(|&seconds| seconds > 0)
}

/// Control characters no path can hold: C0 (tab aside), DEL and C1.
fn is_control(c: char) -> bool {
    c != '\t' && c.is_control()
}

/// The first characters of an unusable line, for a report.
fn shown_prefix(line: &str) -> String {
    line.chars()
        .take(SHOWN_PREFIX_CHARS)
        .map(|c| if is_control(c) { '\u{FFFD}' } else { c })
        .collect()
}

/// `s` cut to at most `max` bytes on a character boundary.
fn cut(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

fn non_empty(s: &str) -> Option<String> {
    (!s.is_empty()).then(|| cut(s, MAX_LABEL_BYTES).to_string())
}
