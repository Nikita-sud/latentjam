// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! A year or decade written into a search, and what to look for within it (`SearchYears.kt`).
//!
//! The text encoder places "80s" and "1985" only roughly, while the tags know the year exactly, so
//! search reads the time out of the query and filters by the track's year: [`SearchYears::subject`]
//! is the rest of the query, empty when the query was only a time ("песни 80-х").

use std::borrow::Cow;

use lj_library::kt;

use crate::text::{is_combining_mark, len16};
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
const YEAR_SUFFIXES: &[&str] = &["г.", "г", "年", "년"];
const DECADE_SUFFIXES: &[&str] = &[
    "s", "х", "x", "е", "e", "ые", "ых", "ті", "тих", "te", "tych", "an", "li", "lı", "lu", "lü",
    "er", "ern", "erne", "ler", "lar", "talet", "tallet", "年代", "년대",
];
const DECADE_WORDS: &[&str] = &[
    "años", "anos", "anni", "années", "annees", "anii", "jaren", "lata", "lat", "década", "decada",
    "decade",
];

/// What may stand between a decade word and its number: "década de los 80".
const DECADE_LINKS: &[&str] = &["de", "los", "dos"];
const BEFORE_YEARS: &[&str] = &["from", "of", "in", "из", "с", "в", "за", "з", "із", "у"];
const WITH_YEARS: &[&str] = &["the", "year", "years", "год", "годы"];

/// What joins the part of a decade to the words around it: "principios de los años 80".
const PART_LINKS: &[&str] = &[
    "a", "à", "au", "en", "la", "las", "los", "de", "del", "des", "du", "der", "am", "im", "dos",
    "do", "no", "em", "degli", "op", "van", "na", "w", "z", "на", "з", "у", "в",
];
/// Parts of a decade that are a name before a single year ("Love Fine 1985").
const PARTS_ELSEWHERE: &[&str] = &[
    "наприкінці",
    "початку",
    "кінці",
    "середині",
    "początek",
    "początku",
    "połowa",
    "połowy",
    "połowie",
    "koniec",
    "końca",
    "końcu",
    "principio",
    "principios",
    "comienzos",
    "inicios",
    "mediados",
    "finales",
    "fines",
    "début",
    "debut",
    "milieu",
    "fin",
    "anfang",
    "mitte",
    "ende",
    "inizio",
    "metà",
    "fine",
    "início",
    "inicio",
    "meados",
    "final",
    "fim",
    "begin",
    "midden",
    "eind",
    "einde",
    "începutul",
    "mijlocul",
    "sfârșitul",
];
const PARTS_OF_YEARS: &[&str] = &[
    "early",
    "mid",
    "late",
    "начало",
    "начала",
    "начале",
    "середина",
    "середины",
    "середине",
    "конец",
    "конца",
    "конце",
    "початок",
    "початку",
    "середини",
    "середині",
    "кінець",
    "кінця",
    "кінці",
];
/// The parts written in one word with the years: "mid-80s".
const JOINED_PARTS: &[&str] = &["early", "mid", "late"];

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
    "роках",
    "рік",
    "року",
    "році",
    "з",
    "із",
    "у",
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
    "的",
    "的歌",
    "的歌曲",
    "的音乐",
    "の曲",
    "の歌",
    "の音楽",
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
    /// `1985г`, `1985年`, `'85`, `80s`, `'80s`, `80's`, `1980s`, `80-х`, `80-е`, `80-ые`, `80er`,
    /// `80'ler`, `80-talet`, `80年代`, `80년대`, and a decade after `años` / `anni` / `années` /
    /// `anos` / `anii` / `jaren` / `lata` / `década` (`anni '80`, `década de 1980`). A bare `80` or
    /// `85` is not a time. The decades `00s` to `20s` and the years `'00` to `'29` are this
    /// century's.
    pub fn parse(query: &str) -> Option<SearchYears> {
        let query = apart_from_words(query);
        // `split(Regex("\\s+"))`: Android's `\s` has the spaces of Unicode too, the wide one of
        // Japanese typing among them.
        let tokens: Vec<&str> = query
            .split(kt::is_whitespace)
            .filter(|t| !t.is_empty())
            .collect();
        let lowered: Vec<String> = tokens.iter().map(|t| kt::lowercase(t)).collect();
        for (index, word) in lowered.iter().enumerate() {
            let token = without_end_marks(word);
            let single = year(token)
                .map(|y| (y, y))
                .or_else(|| decade(token).map(|d| (d, d + 9)));
            // The range, and the first word after it.
            let found = single.map(|range| (range, index + 1)).or_else(|| {
                if !DECADE_WORDS.contains(&token) {
                    return None;
                }
                let number = (index + 1..tokens.len())
                    .find(|&at| !DECADE_LINKS.contains(&lowered[at].as_str()))?;
                let first = decade_number(without_end_marks(&lowered[number]))?;
                Some(((first, first + 9), number + 1))
            });
            if let Some(((first, last), after)) = found {
                let before = without_part_of_decade(&lowered[..index], first != last);
                let subject = (0..before)
                    .chain(after..tokens.len())
                    .filter(|&at| !FILLER.contains(&bare(&lowered[at])))
                    .map(|at| tokens[at])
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

fn without_end_marks(word: &str) -> &str {
    word.trim_end_matches(['.', ',', '!', '?'])
}

fn bare(word: &str) -> &str {
    word.trim_matches(['.', ',', '!', '?', '-'])
}

/// `query` with a space between the years and what is written in one word with them: "mid-80s",
/// and "80年代音乐", as Chinese, Japanese and Korean put none around the years.
fn apart_from_words(query: &str) -> Cow<'_, str> {
    let mut out = Cow::Borrowed(query);
    if query.contains('-') {
        out = Cow::Owned(
            query
                .char_indices()
                .map(|(at, c)| {
                    if c == '-' && joins_part(&query[..at], &query[at + 1..]) {
                        ' '
                    } else {
                        c
                    }
                })
                .collect(),
        );
    }
    if out.contains(['年', '년']) {
        out = Cow::Owned(with_joined_years_apart(&out));
    }
    out
}

/// Whether the hyphen between `before` and `after` joins a part to its years
/// (`\b(early|mid|late)-(?=['’]?\d)`, in any case).
fn joins_part(before: &str, after: &str) -> bool {
    let years = after.strip_prefix(['\'', '’']).unwrap_or(after);
    years.starts_with(kt::is_digit)
        && JOINED_PARTS.iter().any(|part| {
            let Some(at) = before.len().checked_sub(part.len()) else {
                return false;
            };
            before
                .get(at..)
                .is_some_and(|word| word.eq_ignore_ascii_case(part))
                && !before[..at].ends_with(|c: char| {
                    kt::is_letter_or_digit(c) || is_combining_mark(c) || c == '_'
                })
        })
}

/// A space before and after each `(\d{4}|\d{2})(年代|년대)|\d{4}[年년]`.
fn with_joined_years_apart(query: &str) -> String {
    let chars: Vec<char> = query.chars().collect();
    let mut out = String::with_capacity(query.len() + 2);
    let mut at = 0;
    while at < chars.len() {
        match joined_years(&chars[at..]) {
            Some(length) => {
                out.push(' ');
                out.extend(&chars[at..at + length]);
                out.push(' ');
                at += length;
            }
            None => {
                out.push(chars[at]);
                at += 1;
            }
        }
    }
    out
}

/// How many characters the years `text` begins with take, their "年" or "年代" with them.
fn joined_years(text: &[char]) -> Option<usize> {
    let digits = text
        .iter()
        .take(4)
        .take_while(|c| kt::is_digit(**c))
        .count();
    for count in [4, 2] {
        if digits >= count
            && matches!(
                text.get(count..count + 2),
                Some(['年', '代'] | ['년', '대'])
            )
        {
            return Some(count + 2);
        }
    }
    (digits == 4 && matches!(text.get(4), Some('年' | '년'))).then_some(5)
}

/// How many of the words `before` the years are left without the "early" of "rock from the early
/// 90s", which the tags do not answer. Before a single year the word counts only after a
/// preposition: "from late 1985", but "Too Late 1985" and "До конца 2005".
fn without_part_of_decade(before: &[String], decade: bool) -> usize {
    let without_links = |mut end: usize| {
        while end > 0 && PART_LINKS.contains(&bare(&before[end - 1])) {
            end -= 1;
        }
        end
    };
    // "principios de los años 80", "Anfang der 80er".
    let named = if decade {
        without_links(before.len())
    } else {
        before.len()
    };
    let Some(at) = named.checked_sub(1) else {
        return before.len();
    };
    let word = bare(&before[at]);
    if decade && PARTS_ELSEWHERE.contains(&word) {
        return without_links(at);
    }
    if PARTS_OF_YEARS.contains(&word) && (decade || ends_before_years(&before[..at])) {
        at
    } else {
        before.len()
    }
}

/// Whether `words` end with a preposition that years follow: "from the", "in the year".
fn ends_before_years(words: &[String]) -> bool {
    words
        .iter()
        .rev()
        .map(|w| bare(w))
        .find(|w| !WITH_YEARS.contains(w))
        .is_some_and(|w| BEFORE_YEARS.contains(&w))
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
    let token = token.trim_start_matches(APOSTROPHES);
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
