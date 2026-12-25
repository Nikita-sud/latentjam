// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! A year or decade written into a search, and what to look for within it (`SearchYears.kt`).
//!
//! The text encoder places "80s" and "1985" only roughly, while the tags know the year exactly, so
//! search reads the time out of the query and filters by the track's year: [`SearchYears::subject`]
//! is the rest of the query, empty when the query was only a time ("песни 80-х").

use lj_library::kt;

use crate::text::len16;
use crate::SearchTrack;

/// A range of years and the rest of the query.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchYears {
    /// First year, inclusive.
    pub first: i32,
    /// Last year, inclusive.
    pub last: i32,
    /// The query without the time and its filler words.
    pub subject: String,
}

const MIN_YEAR: i32 = 1900;
const MAX_YEAR: i32 = 2099;
const APOSTROPHES: &[char] = &['\'', '’', '`'];
const SEPARATORS: &[char] = &['\'', '’', '`', '-', '‑'];
const YEAR_SUFFIXES: &[&str] = &["г.", "г"];
const DECADE_SUFFIXES: &[&str] = &[
    "s", "х", "x", "е", "e", "ые", "ых", "ті", "er", "ern", "erne", "ler", "lar", "talet",
    "tallet", "年代", "년대",
];
const DECADE_WORDS: &[&str] = &[
    "años", "anos", "anni", "années", "annees", "anii", "jaren", "lata", "década", "decada",
    "decade",
];

/// Words that only say "music from then"; alone they leave nothing to search for.
const FILLER: &[&str] = &[
    "music",
    "songs",
    "song",
    "hits",
    "hit",
    "tracks",
    "best",
    "top",
    "greatest",
    "the",
    "of",
    "from",
    "in",
    "year",
    "years",
    "era",
    "oldies",
    "music's",
    "музыка",
    "музыку",
    "песни",
    "песня",
    "хиты",
    "хит",
    "лучшие",
    "треки",
    "из",
    "с",
    "года",
    "год",
    "году",
    "годов",
    "годы",
    "годах",
    "в",
    "г",
    "музика",
    "пісні",
    "хіти",
    "років",
    "роки",
    "рік",
    "з",
    "musik",
    "lieder",
    "jahre",
    "jahren",
    "aus",
    "der",
    "die",
    "das",
    "den",
    "música",
    "musica",
    "canciones",
    "éxitos",
    "exitos",
    "de",
    "del",
    "los",
    "las",
    "la",
    "el",
    "músicas",
    "canções",
    "sucessos",
    "dos",
    "do",
    "da",
    "musique",
    "chansons",
    "tubes",
    "des",
    "les",
    "du",
    "canzoni",
    "successi",
    "degli",
    "dei",
    "muzică",
    "muzica",
    "piese",
    "cântece",
    "melodii",
    "hituri",
    "din",
    "anul",
    "muzyka",
    "piosenki",
    "przeboje",
    "hity",
    "lat",
    "müzik",
    "şarkılar",
    "şarkıları",
    "yıl",
    "yıllar",
    "muziek",
    "liedjes",
    "uit",
    "van",
    "lagu",
    "tahun",
    "音乐",
    "歌曲",
    "音楽",
    "曲",
    "歌",
    "노래",
    "음악",
    "موسيقى",
    "أغاني",
    "संगीत",
    "गाने",
];

impl SearchYears {
    /// Whether `track` is from these years, as the trusted text reads its year: the original
    /// year first, then the edition's.
    pub fn admits(&self, track: &SearchTrack) -> bool {
        let year = track
            .original_year
            .filter(|&y| y > 0)
            .or(track.year.filter(|&y| y > 0));
        year.is_some_and(|y| (self.first..=self.last).contains(&y))
    }

    /// The first year or decade in `query`, or `None` when it names none. Recognized: `1985`,
    /// `1985г`, `'85`, `80s`, `80's`, `1980s`, `80-х`, `80-е`, `80-ые`, `80er`, `80'ler`,
    /// `80-talet`, `80年代`, `80년대`, and a decade after `años` / `anni` / `années` / `anos` /
    /// `anii` / `jaren` / `lata` / `década` (`anni '80`). A bare `80` or `85` is not a time. The
    /// decades `00s` to `20s` and the years `'00` to `'29` are this century's.
    pub fn parse(query: &str) -> Option<SearchYears> {
        // `split(Regex("\\s+"))`: Android's `\s` has the spaces of Unicode too, the wide one of
        // Japanese typing among them.
        let tokens: Vec<&str> = kt::trim(query)
            .split(kt::is_whitespace)
            .filter(|t| !t.is_empty())
            .collect();
        for index in 0..tokens.len() {
            let lowered = kt::lowercase(tokens[index]);
            let token = lowered.trim_end_matches(['.', ',', '!', '?']);
            let single = year(token)
                .map(|y| (y, y))
                .or_else(|| decade(token).map(|d| (d, d + 9)));
            let range = single.or_else(|| {
                tokens
                    .get(index + 1)
                    .filter(|_| DECADE_WORDS.contains(&token))
                    .and_then(|next| {
                        decade_number(kt::lowercase(next).trim_end_matches(['.', ',', '!', '?']))
                    })
                    .map(|d| (d, d + 9))
            });
            if let Some((first, last)) = range {
                let used = if single.is_some() { 1 } else { 2 };
                let subject = tokens[..index]
                    .iter()
                    .chain(&tokens[index + used..])
                    .filter(|t| {
                        let word = kt::lowercase(t);
                        !FILLER.contains(&word.trim_matches(['.', ',', '!', '?', '-']))
                    })
                    .copied()
                    .collect::<Vec<_>>()
                    .join(" ");
                return Some(SearchYears {
                    first,
                    last,
                    subject,
                });
            }
        }
        None
    }
}

/// `String.toInt()` of a run of Unicode digits.
fn to_int(digits: &str) -> Option<i32> {
    lj_tags::kt::to_int_or_null(digits)
}

/// `1985`, `1985г`, `'85`.
fn year(token: &str) -> Option<i32> {
    let units = len16(token);
    if units == 3 {
        let chars: Vec<char> = token.chars().collect();
        if chars.len() == 3
            && APOSTROPHES.contains(&chars[0])
            && kt::is_digit(chars[1])
            && kt::is_digit(chars[2])
        {
            let value = to_int(&token[chars[0].len_utf8()..])?;
            return Some(if value <= 29 {
                2000 + value
            } else {
                1900 + value
            });
        }
    }
    let digits = YEAR_SUFFIXES
        .iter()
        .find(|s| units == 4 + len16(s) && token.ends_with(**s))
        .map_or(token, |s| &token[..token.len() - s.len()]);
    if len16(digits) != 4 || !digits.chars().all(kt::is_digit) {
        return None;
    }
    to_int(digits).filter(|y| (MIN_YEAR..=MAX_YEAR).contains(y))
}

/// The leading run of digits of `s` (`takeWhile(Char::isDigit)`).
fn leading_digits(s: &str) -> &str {
    let end = s
        .char_indices()
        .find(|&(_, c)| !kt::is_digit(c))
        .map_or(s.len(), |(i, _)| i);
    &s[..end]
}

/// `80s`, `1980s`, `80's`, `80-х`, `80er`, `80年代`...
fn decade(token: &str) -> Option<i32> {
    let digits = leading_digits(token);
    let count = digits.chars().count();
    if count != 2 && count != 4 {
        return None;
    }
    let suffix = token[digits.len()..].trim_start_matches(SEPARATORS);
    if !DECADE_SUFFIXES.contains(&suffix) {
        return None;
    }
    decade_number(digits)
}

/// `80`, `'80`, `1980`, `80s`: the decade a number after a decade word names.
fn decade_number(token: &str) -> Option<i32> {
    let number = token.trim_start_matches(SEPARATORS);
    let digits = leading_digits(number);
    let rest = number[digits.len()..].trim_start_matches(SEPARATORS);
    if !rest.is_empty() && !DECADE_SUFFIXES.contains(&rest) {
        return None;
    }
    let value = to_int(digits)?;
    match digits.chars().count() {
        2 => (value % 10 == 0).then(|| {
            if value <= 20 {
                2000 + value
            } else {
                1900 + value
            }
        }),
        4 => Some(value).filter(|v| v % 10 == 0 && (MIN_YEAR..=MAX_YEAR).contains(v)),
        _ => None,
    }
}
