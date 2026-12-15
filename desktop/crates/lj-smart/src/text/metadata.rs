// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `chain/MetadataRerank.kt` (core/smart): the metadata multipliers around 1.0 the chain
//! applies in log space, `TrackMeta` (the metadata the chain reasons about, resolved once per
//! track) and `songVersionKey`; with `HabitSlots.artistKey` (HabitSlots.kt), which it defaults
//! to.
//!
//! The Kotlin's regular expressions (`BRACKETED`, `BRACKET_GROUP`, `KEEP_BRACKET`,
//! `VERSION_SUFFIX`, `WHITESPACE`) are matched by hand-written code; each function quotes its
//! pattern. The shared-set caches of `TrackMeta`'s companion only save memory and are not ported.

use super::genres;
use crate::kt::strings::{
    char_at_is, find_all, is_letter_or_number, is_python_space, is_regex_space, lowercase,
    run_length, slice, starts_with_at, trim, unit_before_is, word_boundary,
};
use crate::types::TrackDescriptor;

/// `SAME_GENRE_BONUS`.
pub const SAME_GENRE_BONUS: f32 = 1.20;
/// `SAME_ARTIST_BONUS`.
pub const SAME_ARTIST_BONUS: f32 = 1.12;
/// `CROSS_GENRE_MALUS`.
pub const CROSS_GENRE_MALUS: f32 = 0.90;
/// `CROSS_LANGUAGE_PENALTY`.
pub const CROSS_LANGUAGE_PENALTY: f32 = 0.75;
/// `SAME_ALBUM_PENALTY`.
pub const SAME_ALBUM_PENALTY: f32 = 0.15;
/// `ERA_DECADE_PENALTY`.
pub const ERA_DECADE_PENALTY: f32 = 0.04;
/// `SEED_CROSS_GENRE_PENALTY`: the soft seed-intent penalty of an early cross-family candidate.
pub const SEED_CROSS_GENRE_PENALTY: f32 = 0.80;
/// `SEED_GENRE_MIN_POOL_SUPPORT`.
pub const SEED_GENRE_MIN_POOL_SUPPORT: i32 = 6;
/// `SEED_GENRE_PREFIX_TARGET`.
pub const SEED_GENRE_PREFIX_TARGET: i32 = 4;

/// The pack's language for instrumental artists (`INSTRUMENTAL`).
const INSTRUMENTAL: &str = "instrumental";

/// `MetadataRerank.detectLanguage`: Cyrillic → `ru`, kana or CJK → `ja`, else `en`, from the
/// first such unit of title + artist.
pub fn detect_language(title: Option<&str>, artist: Option<&str>) -> &'static str {
    for c in title
        .unwrap_or("")
        .chars()
        .chain(artist.unwrap_or("").chars())
    {
        let code = c as u32;
        if (0x0400..=0x04FF).contains(&code) {
            return "ru";
        }
        if (0x3040..=0x30FF).contains(&code) || (0x4E00..=0x9FFF).contains(&code) {
            return "ja";
        }
    }
    "en"
}

/// `MetadataRerank.normalizeGenre` ([`genres::normalize`]).
pub fn normalize_genre(genre: Option<&str>) -> Option<String> {
    genres::normalize(genre)
}

/// `MetadataRerank.isHubGenre` ([`genres::is_hub`]).
pub fn is_hub_genre(genre: Option<&str>) -> bool {
    genres::is_hub(genre)
}

/// `Regex("\\s+")` replaced by one space (`WHITESPACE`, ASCII `\s`).
fn collapse_whitespace(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_run = false;
    for c in s.chars() {
        if is_regex_space(c) {
            if !in_run {
                out.push(' ');
                in_run = true;
            }
        } else {
            out.push(c);
            in_run = false;
        }
    }
    out
}

/// A bracket group at `start` with `space` around it: the end of the match and the group's range.
/// `BRACKETED` is `\s*[\(\[][^()\[\]]*[\)\]]\s*` (`\s` ASCII); `BRACKET_GROUP` is
/// `PY_SPACE*[\(\[]([^()\[\]]*)[\)\]]PY_SPACE*`.
fn bracket_at(
    chars: &[char],
    start: usize,
    space: fn(char) -> bool,
) -> Option<(usize, usize, usize)> {
    let open = start + run_length(chars, start, space);
    if !matches!(chars.get(open), Some('(' | '[')) {
        return None;
    }
    let g0 = open + 1;
    let g1 = g0 + run_length(chars, g0, |c| !matches!(c, '(' | ')' | '[' | ']'));
    if !matches!(chars.get(g1), Some(')' | ']')) {
        return None;
    }
    let end = g1 + 1 + run_length(chars, g1 + 1, space);
    Some((end, g0, g1))
}

/// The part words of `KEEP_BRACKET`'s first branch, optional dots greedy first.
const PART_WORDS: [&str; 13] = [
    "pt.", "pt", "part", "vol.", "vol", "volume", "chapter", "chap.", "chap", "act", "movement",
    "mvt.", "mvt",
];

/// The piece words of `KEEP_BRACKET`'s second branch.
const PIECE_WORDS: [&str; 7] = [
    "intro",
    "interlude",
    "outro",
    "reprise",
    "prelude",
    "overture",
    "skit",
];

/// `KEEP_BRACKET.containsMatchIn(group)`:
/// `(?<!W)(?:pt\.?|part|vol\.?|volume|chapter|chap\.?|act|movement|mvt\.?)PY_SPACE*(?:[0-9]+|[ivxlc]+)(?!W)|(?<!W)(?:intro|interlude|outro|reprise|prelude|overture|skit)(?!W)`,
/// W = `[\p{L}\p{N}_]`.
fn keep_bracket(group: &str) -> bool {
    let chars: Vec<char> = group.chars().collect();
    let word = |c: char| is_letter_or_number(c, true);
    (0..=chars.len()).any(|p| {
        if unit_before_is(&chars, p, word) {
            return false;
        }
        let parts = PART_WORDS.iter().any(|w| {
            if !starts_with_at(&chars, p, w, false) {
                return false;
            }
            let q = p + w.len();
            let n = q + run_length(&chars, q, is_python_space);
            let digits = run_length(&chars, n, |c| c.is_ascii_digit());
            let roman = run_length(&chars, n, |c| matches!(c, 'i' | 'v' | 'x' | 'l' | 'c'));
            (digits > 0 && !char_at_is(&chars, n + digits, word))
                || (roman > 0 && !char_at_is(&chars, n + roman, word))
        });
        parts
            || PIECE_WORDS.iter().any(|w| {
                starts_with_at(&chars, p, w, false) && !char_at_is(&chars, p + w.len(), word)
            })
    })
}

/// The version words of `VERSION_SUFFIX`.
const VERSION_WORDS: [&str; 32] = [
    "remix",
    "mix",
    "edit",
    "version",
    "remaster",
    "remastered",
    "live",
    "acoustic",
    "radio",
    "single",
    "recording",
    "demo",
    "mono",
    "stereo",
    "extended",
    "instrumental",
    "rework",
    "vip",
    "dub",
    "bootleg",
    "mashup",
    "unplugged",
    "session",
    "bonus",
    "deluxe",
    "anniversary",
    "explicit",
    "clean",
    "feat",
    "ft",
    "vs",
    "from",
];

fn is_dash(c: char) -> bool {
    matches!(c, '-' | '\u{2013}' | '\u{2014}')
}

/// Where `VERSION_SUFFIX` starts in `chars`, if it matches:
/// `\s+[-–—]\s+[^-–—]*\b(remix|mix|…|from)\b[^-–—]*$` (`\s` and `\b` ASCII). Only the last dash
/// can begin the suffix (no dash may follow it), with spaces on both sides and a version word
/// after it; the match starts at the first space before the dash.
fn version_suffix_start(chars: &[char]) -> Option<usize> {
    let e = chars.iter().rposition(|&c| is_dash(c))?;
    if e == 0
        || !is_regex_space(chars[e - 1])
        || !chars.get(e + 1).is_some_and(|&c| is_regex_space(c))
    {
        return None;
    }
    let found = (e + 2..chars.len()).any(|p| {
        word_boundary(chars, p)
            && VERSION_WORDS
                .iter()
                .any(|w| starts_with_at(chars, p, w, false) && word_boundary(chars, p + w.len()))
    });
    if !found {
        return None;
    }
    let mut start = e - 1;
    while start > 0 && is_regex_space(chars[start - 1]) {
        start -= 1;
    }
    Some(start)
}

/// `MetadataRerank.normalizeTitle`: the title lower-cased, bracketed qualifiers and trailing
/// version qualifiers stripped, for duplicate detection across releases and versions of one song.
/// `keep_parts` (the v2 version key) keeps a bracket naming a part, volume, chapter, act,
/// movement or a distinct piece.
pub fn normalize_title(title: Option<&str>, keep_parts: bool) -> String {
    let lower = lowercase(title.unwrap_or(""));
    let chars: Vec<char> = lower.chars().collect();
    let space: fn(char) -> bool = if keep_parts {
        is_python_space
    } else {
        is_regex_space
    };
    let mut unbracketed = String::with_capacity(lower.len());
    let mut last = 0;
    for (start, end) in find_all(&chars, |s| bracket_at(&chars, s, space).map(|m| m.0)) {
        unbracketed.push_str(&slice(&chars, last, start));
        if keep_parts {
            let (_, g0, g1) = bracket_at(&chars, start, space).unwrap_or((end, start, start));
            let group = slice(&chars, g0, g1);
            if keep_bracket(&group) {
                unbracketed.push(' ');
                unbracketed.push_str(&group);
                unbracketed.push(' ');
            } else {
                unbracketed.push(' ');
            }
        } else {
            unbracketed.push(' ');
        }
        last = end;
    }
    unbracketed.push_str(&slice(&chars, last, chars.len()));
    let mut normalized = trim(&collapse_whitespace(&unbracketed)).to_string();
    loop {
        let n: Vec<char> = normalized.chars().collect();
        let replaced = match version_suffix_start(&n) {
            Some(start) => slice(&n, 0, start),
            None => normalized.clone(),
        };
        let stripped = trim(&replaced).to_string();
        if stripped == normalized || stripped.is_empty() {
            return normalized;
        }
        normalized = stripped;
    }
}

/// `MetadataRerank.normalizeArtist`: the canonical artist key of spacing, caps and pairwise
/// scoring (lower case, ASCII whitespace runs to one space, trimmed).
pub fn normalize_artist(artist: Option<&str>) -> String {
    trim(&collapse_whitespace(&lowercase(artist.unwrap_or("")))).to_string()
}

/// `HabitSlots.artistKey`: [`normalize_artist`] of the first credited individual, else of the
/// display credit.
pub fn habit_artist_key(track: &TrackDescriptor) -> String {
    normalize_artist(
        track
            .artists
            .first()
            .map(String::as_str)
            .or(track.artist.as_deref()),
    )
}

/// The inputs of a `TrackMeta` (the data class's constructor parameters).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TrackMetaFields {
    /// Title tag.
    pub title: Option<String>,
    /// Display credit.
    pub artist: Option<String>,
    /// Album (the ranking album).
    pub album: Option<String>,
    /// Genre tag.
    pub genre: Option<String>,
    /// Edition year.
    pub year: Option<i32>,
    /// For duration-sanity damping only; `None` is neutral.
    pub duration_ms: Option<i64>,
    /// The first credited individual from the file's tags.
    pub primary_artist: Option<String>,
    /// First-release year; the era term prefers it.
    pub original_year: Option<i32>,
    /// The credit's artists as stable keys (ArtistSets), primary first; `None` keeps the one
    /// display-string key.
    pub artist_set: Option<Vec<String>>,
    /// The credited artists' sung languages as the pack knows them, an ordered set.
    pub artist_languages: Option<Vec<String>>,
    /// A credit with no artist still needs an identity for the title repeat test.
    pub dedup_key: Option<(String, String)>,
}

/// The metadata the chain reasons about, resolved once per track (`TrackMeta`,
/// MetadataRerank.kt). Built from its fields; [`TrackMeta::copy`] recomputes everything derived.
#[derive(Debug, Clone, PartialEq)]
pub struct TrackMeta {
    fields: TrackMetaFields,
    language: &'static str,
    languages: Vec<String>,
    normalized_title: String,
    is_hub: bool,
    genre_families: Vec<String>,
    guard_families: Vec<String>,
    artist_key: String,
    artists: Vec<String>,
    title_artist_key: Option<(String, String)>,
}

/// `sharedLanguages`: the sung pack languages sorted (instrumental left out), else the script's.
fn languages_of(artist_languages: Option<&[String]>, script: &str) -> Vec<String> {
    let mut sung: Vec<String> = artist_languages
        .unwrap_or(&[])
        .iter()
        .filter(|l| *l != INSTRUMENTAL)
        .cloned()
        .collect();
    // `sorted()`: String order is UTF-16 order; the codes are ASCII.
    sung.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
    sung.dedup();
    if sung.is_empty() {
        vec![script.to_string()]
    } else {
        sung
    }
}

impl TrackMeta {
    /// From its fields, every derived value computed as the Kotlin's initialisers do.
    pub fn new(fields: TrackMetaFields) -> TrackMeta {
        let language = detect_language(fields.title.as_deref(), fields.artist.as_deref());
        let languages = languages_of(fields.artist_languages.as_deref(), language);
        let normalized_title = normalize_title(fields.title.as_deref(), false);
        let is_hub = is_hub_genre(fields.genre.as_deref());
        let genre_families = genres::families(fields.genre.as_deref());
        let guard_families = genres::name_families(fields.genre.as_deref());
        let artist_key = match &fields.artist_set {
            Some(set) => set.first().cloned().unwrap_or_default(),
            None => normalize_artist(
                fields
                    .primary_artist
                    .as_deref()
                    .or(fields.artist.as_deref()),
            ),
        };
        let artists = match &fields.artist_set {
            Some(set) => set.clone(),
            None if artist_key.is_empty() => Vec::new(),
            None => vec![artist_key.clone()],
        };
        let title_artist_key = if !normalized_title.is_empty() && !artist_key.is_empty() {
            Some((artist_key.clone(), normalized_title.clone()))
        } else {
            fields.dedup_key.clone()
        };
        TrackMeta {
            fields,
            language,
            languages,
            normalized_title,
            is_hub,
            genre_families,
            guard_families,
            artist_key,
            artists,
            title_artist_key,
        }
    }

    /// `TrackMeta(title, artist, album, genre, year)` with every other field at its default.
    pub fn basic(
        title: Option<&str>,
        artist: Option<&str>,
        album: Option<&str>,
        genre: Option<&str>,
        year: Option<i32>,
    ) -> TrackMeta {
        TrackMeta::new(TrackMetaFields {
            title: title.map(str::to_string),
            artist: artist.map(str::to_string),
            album: album.map(str::to_string),
            genre: genre.map(str::to_string),
            year,
            ..TrackMetaFields::default()
        })
    }

    /// The data class's `copy`: these fields with `change` applied, everything derived anew.
    pub fn copy(&self, change: impl FnOnce(&mut TrackMetaFields)) -> TrackMeta {
        let mut fields = self.fields.clone();
        change(&mut fields);
        TrackMeta::new(fields)
    }

    /// The constructor parameters.
    pub fn fields(&self) -> &TrackMetaFields {
        &self.fields
    }

    /// `language`: the script language of title + credit ([`detect_language`]).
    pub fn language(&self) -> &'static str {
        self.language
    }

    /// `languages`: the pack's sung languages ("instrumental" left out), else the script
    /// language.
    pub fn languages(&self) -> &[String] {
        &self.languages
    }

    /// `sung`: whether `languages` are the pack's sung ones.
    fn sung(&self) -> bool {
        self.fields
            .artist_languages
            .as_ref()
            .is_some_and(|l| l.iter().any(|x| x != INSTRUMENTAL))
    }

    /// `sharesLanguageWith`: a shared sung language counts; when either side has no sung pack
    /// language the two compare by script.
    pub fn shares_language_with(&self, other: &TrackMeta) -> bool {
        if !self.sung() || !other.sung() {
            self.language == other.language
        } else {
            self.languages.iter().any(|l| other.languages.contains(l))
        }
    }

    /// `normalizedTitle` ([`normalize_title`], v1).
    pub fn normalized_title(&self) -> &str {
        &self.normalized_title
    }

    /// `isHub`.
    pub fn is_hub(&self) -> bool {
        self.is_hub
    }

    /// `genreFamilies` ([`genres::families`]).
    pub fn genre_families(&self) -> &[String] {
        &self.genre_families
    }

    /// `guardFamilies` ([`genres::name_families`]).
    pub fn guard_families(&self) -> &[String] {
        &self.guard_families
    }

    /// `artistKey`: the artist under the chain's spacing and cap rules; empty = no identity.
    pub fn artist_key(&self) -> &str {
        &self.artist_key
    }

    /// `artists`: every artist the cap, the run, the spacing and same-artist count this track
    /// under.
    pub fn artists(&self) -> &[String] {
        &self.artists
    }

    /// `hasArtist`.
    pub fn has_artist(&self, key: &str) -> bool {
        !key.is_empty() && self.artists.iter().any(|a| a == key)
    }

    /// `sharesArtistWith`.
    pub fn shares_artist_with(&self, other: &TrackMeta) -> bool {
        self.artists.iter().any(|a| other.artists.contains(a))
    }

    /// `titleArtistKey`: (artist key, title), else the placeholder identity.
    pub fn title_artist_key(&self) -> Option<&(String, String)> {
        self.title_artist_key.as_ref()
    }

    /// `eraYear`: the recording's year, not the edition's.
    pub fn era_year(&self) -> Option<i32> {
        self.fields.original_year.or(self.fields.year)
    }
}

/// `MetadataRerank.adjustMultiplier`: the pairwise multiplier between the chain's anchor and a
/// candidate, base 1.0 (the caller clamps and takes the logarithm).
pub fn adjust_multiplier(anchor: &TrackMeta, candidate: &TrackMeta) -> f32 {
    let mut multiplier = 1.0f32;
    if anchor
        .fields
        .album
        .as_deref()
        .is_some_and(|a| !a.is_empty())
        && anchor.fields.album == candidate.fields.album
    {
        multiplier -= SAME_ALBUM_PENALTY;
    }
    if anchor.shares_artist_with(candidate) {
        multiplier *= SAME_ARTIST_BONUS;
    }
    let anchor_genres = anchor.genre_families();
    let candidate_genres = candidate.genre_families();
    if !anchor_genres.is_empty() && !candidate_genres.is_empty() {
        multiplier *= CROSS_GENRE_MALUS
            + (SAME_GENRE_BONUS - CROSS_GENRE_MALUS)
                * genres::overlap(anchor_genres, candidate_genres);
    }
    if !anchor.shares_language_with(candidate) {
        multiplier *= CROSS_LANGUAGE_PENALTY;
    }
    if let (Some(a), Some(c)) = (anchor.era_year(), candidate.era_year()) {
        let gap = a.wrapping_sub(c).wrapping_abs();
        multiplier *= 1f32 - ERA_DECADE_PENALTY * gap as f32 / 10f32;
    }
    multiplier
}

/// `MetadataRerank.seedGenreSupport`: retrieved candidates that corroborate any of the seed's
/// genre families.
pub fn seed_genre_support<'a>(
    seed_genres: &[String],
    candidates: impl IntoIterator<Item = &'a TrackMeta>,
) -> i32 {
    if seed_genres.is_empty() {
        return 0;
    }
    candidates
        .into_iter()
        .filter(|c| c.genre_families().iter().any(|g| seed_genres.contains(g)))
        .count() as i32
}

/// `MetadataRerank.seedIntentMultiplier`: the seed-intent multiplier of one candidate; missing
/// tags stay neutral and titles are never read.
pub fn seed_intent_multiplier(
    seed_genres: &[String],
    pool_support: i32,
    seed_family_picks: i32,
    candidate: &TrackMeta,
) -> f32 {
    if seed_genres.is_empty() || pool_support < SEED_GENRE_MIN_POOL_SUPPORT {
        return 1f32;
    }
    if seed_family_picks >= SEED_GENRE_PREFIX_TARGET {
        return 1f32;
    }
    let candidate_genres = candidate.genre_families();
    if candidate_genres.is_empty() {
        return 1f32;
    }
    if candidate_genres.iter().any(|g| seed_genres.contains(g)) {
        1f32
    } else {
        SEED_CROSS_GENRE_PENALTY
    }
}

/// `songVersionKey`: the normalised song-version key, `artist key|core title`, or `id:<id>` when
/// either is empty. `artist_key` defaults (Kotlin) to [`habit_artist_key`]; `v2` keeps part
/// brackets.
pub fn song_version_key(track: &TrackDescriptor, artist_key: Option<&str>, v2: bool) -> String {
    let default_key;
    let artist_key = match artist_key {
        Some(k) => k,
        None => {
            default_key = habit_artist_key(track);
            &default_key
        }
    };
    let title = normalize_title(track.title.as_deref(), v2);
    if title.is_empty() || artist_key.is_empty() {
        format!("id:{}", track.id)
    } else {
        format!("{artist_key}|{title}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_suffix_needs_the_last_dash_and_a_bounded_word() {
        let c = |s: &str| version_suffix_start(&s.chars().collect::<Vec<_>>());
        assert_eq!(c("song - remix"), Some(4));
        assert_eq!(c("song   - live at x"), Some(4));
        assert_eq!(c("song - remixed"), None);
        assert_eq!(c("song -remix"), None);
        assert_eq!(c("song- remix"), None);
        assert_eq!(c("song - x - remix"), Some(8));
        assert_eq!(c("song - remix - x"), None);
        assert_eq!(c("song - éremix"), Some(4));
        assert_eq!(c("- remix"), None);
        assert!(!crate::kt::strings::is_ascii_word('é'));
    }

    #[test]
    fn keep_bracket_branches() {
        assert!(keep_bracket("pt. 2"));
        assert!(keep_bracket("pt 2"));
        assert!(keep_bracket("part2"));
        assert!(keep_bracket("vol.3"));
        assert!(keep_bracket("mvt. iv"));
        assert!(keep_bracket("act 1, scene 2"));
        assert!(keep_bracket("intro mix"));
        assert!(!keep_bracket("introduction"));
        assert!(!keep_bracket("apart 2"));
        assert!(!keep_bracket("part 2é"));
        assert!(!keep_bracket("part 2_"));
        assert!(!keep_bracket("movement \u{663}"));
        assert!(keep_bracket("x part xi"));
        // The look-behind reads one UTF-16 unit: a low surrogate is no letter.
        assert!(keep_bracket("\u{20000}intro"));
    }
}
