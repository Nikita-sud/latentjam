// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The ranking and the fusion of the tiers (`hybridSearch` and what it calls,
//! SearchScreen.kt:770-1329).
//!
//! Exact search stays authoritative; the semantic rows only expand it when the model is
//! confident. The order of a result list is: the confident lexical tiers (exact, prefix, word
//! prefix: `rank % QUALITY_SPAN <= 2`), the artists an alias names, the lyric hits in the
//! library's order, the weak lexical tiers (typo family, substring), then the gated semantic rows;
//! all kept to the query's years when it names some, each track once, [`SEARCH_RESULT_LIMIT`] at
//! most.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use lj_library::kt;

use crate::affinity::affinity;
use crate::gate::{self, ScoredTrack};
use crate::index::{Document, SearchIndex};
use crate::lyrics::{search_lyrics, LyricSearchDocument};
use crate::text::{
    before_each_ph, len16, normalize_search_text, search_tokens, spaced_search_text,
    written_readings,
};
use crate::years::SearchYears;
use crate::{Listens, SearchTrack, SEARCH_RESULT_LIMIT, SEMANTIC_RESULT_LIMIT};

/// Title first; artist and album share a tier; genre last (`FIELD_TIERS`).
const FIELD_TIERS: [i32; 4] = [0, 1, 1, 2];
/// Qualities per field tier (`QUALITY_SPAN`): 0 exact, 1 prefix, 2 word prefix, 3 typo family,
/// 4 substring.
const QUALITY_SPAN: i32 = 5;
/// Below every other match: the last field tier's weakest quality (`UNFINISHED_PHRASE_RANK`).
const UNFINISHED_PHRASE_RANK: i32 = 2 * QUALITY_SPAN + 4;
/// Documents between two looks at cancellation (`CANCELLATION_CHECK_INTERVAL`).
const CANCELLATION_CHECK_INTERVAL: usize = 32;

/// The search was cancelled (a newer query replaced it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cancelled;

/// Whether an alias names the artist (`MusicEntityResolver.matches(query, artist)`).
pub type AliasMatches<'a> = dyn Fn(&str, Option<&str>) -> bool + 'a;

/// The ids of the tracks whose lyrics hold a phrase (`LyricHits.matching`).
pub type LyricHits<'a> = dyn Fn(&str) -> HashSet<String> + 'a;

/// What one search reads besides the index and the query.
#[derive(Default)]
pub struct Search<'a> {
    /// The engine's semantic candidates for this very query, best first (empty without the model,
    /// with "Use SMART" off, or before they arrive).
    pub semantic: &'a [ScoredTrack],
    /// Whether an alias names the artist (`MusicEntityResolver.matches(query, artist)`).
    pub alias_matches: Option<&'a AliasMatches<'a>>,
    /// Listening statistics by track id.
    pub stats: Option<&'a HashMap<String, Listens>>,
    /// Now, epoch milliseconds (for the affinity's decay).
    pub now_ms: i64,
    /// The tracks whose lyrics hold a phrase (`LyricHits.matching`).
    pub lyrics: Option<&'a LyricHits<'a>>,
    /// True once a newer query replaced this one.
    pub cancelled: Option<&'a dyn Fn() -> bool>,
}

impl Search<'_> {
    fn check(&self) -> Result<(), Cancelled> {
        match self.cancelled {
            Some(c) if c() => Err(Cancelled),
            _ => Ok(()),
        }
    }

    fn affinity_of(&self, id: &str) -> f64 {
        let s = self
            .stats
            .and_then(|m| m.get(id))
            .copied()
            .unwrap_or_default();
        affinity(s.listens, s.last_listened_at_ms, self.now_ms)
    }

    fn alias(&self, query: &str, artist: Option<&str>) -> bool {
        self.alias_matches.is_some_and(|m| m(query, artist))
    }

    fn lyric_hits(&self, phrase: &str) -> HashSet<String> {
        self.lyrics.map(|l| l(phrase)).unwrap_or_default()
    }
}

/// `lyricSearchPhrase(query)`: the phrase whose lyrics answer `query`. A year or decade is a
/// filter, not lyric text, so "серебро 1985" searches the texts for "серебро"; a time-only query
/// ("80s") keeps the query as written.
pub fn lyric_search_phrase(query: &str) -> String {
    SearchYears::parse(query)
        .map(|y| y.subject)
        .filter(|s| !kt::is_blank(s))
        .unwrap_or_else(|| query.to_owned())
}

/// `hybridSearch(index, query, ...)`: positions in [`SearchIndex::songs`], best first.
pub fn hybrid_search(
    index: &SearchIndex,
    query: &str,
    search: &Search<'_>,
) -> Result<Vec<usize>, Cancelled> {
    level(index, query, search, true, None)
}

/// What a search shows: the tracks, and the lyric line beside each track found by its words.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SearchOutcome {
    /// Positions in [`SearchIndex::songs`], best first.
    pub tracks: Vec<usize>,
    /// The excerpt of the lyrics around the match, by track id.
    pub lyric_snippets: HashMap<String, String>,
}

/// One search as the Search screen runs it (SearchScreen.kt:214-260): the lyrics are searched for
/// the phrase each level asks for (the cleaned subject under a year), once per phrase, and the
/// snippets shown are those of [`lyric_search_phrase`]. A blank query finds nothing.
pub fn run_search<D: std::borrow::Borrow<LyricSearchDocument>>(
    index: &SearchIndex,
    lyric_documents: &HashMap<String, D>,
    query: &str,
    search: &Search<'_>,
) -> Result<SearchOutcome, Cancelled> {
    let needle = kt::trim(query);
    if kt::is_blank(needle) {
        return Ok(SearchOutcome::default());
    }
    let never = || false;
    let cancelled: &dyn Fn() -> bool = match search.cancelled {
        Some(c) => c,
        None => &never,
    };
    let by_phrase: RefCell<HashMap<String, HashMap<String, String>>> = RefCell::default();
    let failed = std::cell::Cell::new(false);
    let snippets_for = |phrase: &str| -> HashMap<String, String> {
        if let Some(found) = by_phrase.borrow().get(phrase) {
            return found.clone();
        }
        let found = search_lyrics(lyric_documents, phrase, cancelled).unwrap_or_else(|_| {
            failed.set(true);
            HashMap::new()
        });
        by_phrase
            .borrow_mut()
            .insert(phrase.to_owned(), found.clone());
        found
    };
    let snippets = snippets_for(&lyric_search_phrase(needle));
    if failed.get() {
        return Err(Cancelled);
    }
    let hits = |phrase: &str| -> HashSet<String> { snippets_for(phrase).into_keys().collect() };
    let level_search = Search {
        semantic: search.semantic,
        alias_matches: search.alias_matches,
        stats: search.stats,
        now_ms: search.now_ms,
        lyrics: Some(&hits),
        cancelled: search.cancelled,
    };
    let tracks = hybrid_search(index, needle, &level_search)?;
    if failed.get() {
        return Err(Cancelled);
    }
    Ok(SearchOutcome {
        tracks,
        lyric_snippets: snippets,
    })
}

/// Collects positions in order, each track id once, up to a limit.
struct Collector<'a> {
    index: &'a SearchIndex,
    seen: HashSet<&'a str>,
    out: Vec<usize>,
    limit: usize,
}

impl<'a> Collector<'a> {
    fn new(index: &'a SearchIndex, limit: usize) -> Self {
        Collector {
            index,
            seen: HashSet::new(),
            out: Vec::new(),
            limit,
        }
    }

    fn full(&self) -> bool {
        self.out.len() >= self.limit
    }

    /// Adds `position` unless its id is in already; false once the list is full.
    fn push(&mut self, position: usize) -> bool {
        if self.full() {
            return false;
        }
        if self.seen.insert(self.index.songs[position].id.as_str()) {
            self.out.push(position);
        }
        !self.full()
    }

    /// [`Self::push`] for a track the year filter admits; one it does not is passed over.
    fn add(&mut self, position: usize, filter: Option<&SearchYears>) -> bool {
        if !admits(filter, &self.index.songs[position]) {
            return !self.full();
        }
        self.push(position)
    }
}

fn admits(filter: Option<&SearchYears>, track: &SearchTrack) -> bool {
    filter.is_none_or(|y| y.admits(track))
}

/// One level of `hybridSearch`: the query as typed (`read_years`), or the subject of its years.
fn level(
    index: &SearchIndex,
    query: &str,
    search: &Search<'_>,
    read_years: bool,
    year_filter: Option<&SearchYears>,
) -> Result<Vec<usize>, Cancelled> {
    let needle = kt::trim(query);
    let normalized_needle = normalize_search_text(needle);
    if normalized_needle.is_empty() {
        search.check()?;
        return Ok(symbol_name_matches(index, needle)
            .into_iter()
            .filter(|&p| admits(year_filter, &index.songs[p]))
            .collect());
    }
    // A query is read both ways too: "hip-hop" typed for a tag written "Hip Hop".
    let spaced_needle = spaced_search_text(Some(needle), Some(&normalized_needle), false);
    let lexical = lexical_ranking(index, &normalized_needle, spaced_needle.as_deref(), search)?;
    let (strong, weak): (Vec<&Ranked>, Vec<&Ranked>) =
        lexical.iter().partition(|r| r.rank % QUALITY_SPAN <= 2);

    let years = if read_years {
        SearchYears::parse(needle)
    } else {
        None
    };
    if let Some(years) = &years {
        // "rock 80s", "песни 80-х", "1985": the rest of the query, kept to those years by the
        // tags. A title or album that literally is the query still leads.
        let within: Vec<usize> = if kt::is_blank(&years.subject) {
            let mut within: Vec<(usize, f64, String)> = Vec::new();
            for (p, track) in index.songs.iter().enumerate() {
                search.check()?;
                if years.admits(track) {
                    let title = kt::lowercase(track.title.as_deref().unwrap_or(""));
                    within.push((p, search.affinity_of(&track.id), title));
                }
            }
            within.sort_by(|a, b| {
                b.1.total_cmp(&a.1)
                    .then_with(|| kt::compare_utf16(&a.2, &b.2))
            });
            within.into_iter().map(|(p, _, _)| p).collect()
        } else {
            // The recursion searches the cleaned subject and asks the lyric tier for that same
            // subject, so "серебро 1985" looks for "серебро" instead of the whole phrase.
            level(index, &years.subject, search, false, Some(years))?
        };
        // Nothing from those years: the number was a name after all ("Taylor Swift 1989").
        if !within.is_empty() {
            let mut out = Collector::new(index, SEARCH_RESULT_LIMIT);
            for p in strong.iter().map(|r| r.position).chain(within) {
                if !out.push(p) {
                    break;
                }
            }
            return Ok(out.out);
        }
    }

    // A complete multi-word title names a recording, so typo-family and alias guesses are noise.
    // With the artist or album named too ("eminem mockingbird") nothing else is meant. A bare
    // title can also read as a description ("summer vibes"): a confident semantic cluster still
    // follows its literal matches. Single-word queries such as "rock" keep every tier.
    let query_tokens = search_tokens(&normalized_needle);
    let title_hits: Vec<&Ranked> = if query_tokens.len() > 1 {
        strong
            .iter()
            .copied()
            .filter(|r| r.rank == 0 && admits(year_filter, &index.songs[r.position]))
            .collect()
    } else {
        Vec::new()
    };
    let names_recording = !title_hits.is_empty();
    let as_spaced: Option<Vec<String>> = spaced_needle
        .as_deref()
        .map(|s| search_tokens(s).into_iter().map(str::to_owned).collect());
    let names_more_than_the_title = title_hits.iter().any(|hit| {
        let title = index.songs[hit.position].title.as_deref().unwrap_or("");
        let normalized = normalize_search_text(title);
        let spaced_title = spaced_search_text(Some(title), Some(&normalized), true);
        let title_tokens = search_tokens(&normalized);
        let spaced_tokens: Vec<&str> = spaced_title
            .as_deref()
            .map(search_tokens)
            .unwrap_or_default();
        let title_words: Vec<&str> = title_tokens.iter().chain(&spaced_tokens).copied().collect();
        !contains_all(&title_tokens, &query_tokens)
            && !(spaced_title.is_some() && contains_all(&spaced_tokens, &query_tokens))
            && !as_spaced
                .as_ref()
                .is_some_and(|words| words.iter().all(|w| title_words.contains(&w.as_str())))
    });
    if names_more_than_the_title {
        return Ok(strong
            .iter()
            .map(|r| r.position)
            .filter(|&p| admits(year_filter, &index.songs[p]))
            .take(SEARCH_RESULT_LIMIT)
            .collect());
    }

    // The gate measures the background over every candidate and checks eligibility over the
    // ones it may show.
    let mut cancelled = Ok(());
    let gated = gate::gate(search.semantic, |candidate| {
        if let Err(e) = search.check() {
            cancelled = Err(e);
        }
        year_filter.is_none()
            || index
                .by_id
                .get(&candidate.id)
                .is_some_and(|&p| admits(year_filter, &index.songs[p]))
    });
    cancelled?;
    let expanded: Vec<usize> = gated
        .iter()
        .filter_map(|c| index.by_id.get(&c.id).copied())
        .take(SEMANTIC_RESULT_LIMIT)
        .collect();

    // The lyric tier answers for this level's own phrase: under a year query that is the cleaned
    // subject, and its hits pass the year filter below like any other candidate.
    let lyric_hits = search.lyric_hits(needle);

    // An alias hit is knowledge, not chance: it belongs above typo-family and bare-substring
    // guesses. Confident lexical tiers still lead. Each artist is asked once.
    let mut out = Collector::new(index, SEARCH_RESULT_LIMIT);
    for r in &strong {
        if !out.add(r.position, year_filter) {
            return Ok(out.out);
        }
    }
    if !names_recording {
        let mut asked: HashMap<Option<&str>, bool> = HashMap::new();
        for (p, track) in index.songs.iter().enumerate() {
            search.check()?;
            let artist = track.artist.as_deref();
            let named = *asked
                .entry(artist)
                .or_insert_with(|| search.alias(needle, artist));
            if named && !out.add(p, year_filter) {
                return Ok(out.out);
            }
        }
    }
    if !lyric_hits.is_empty() {
        for (p, track) in index.songs.iter().enumerate() {
            if lyric_hits.contains(&track.id) && !out.add(p, year_filter) {
                return Ok(out.out);
            }
        }
    }
    if !names_recording {
        for r in &weak {
            if !out.add(r.position, year_filter) {
                return Ok(out.out);
            }
        }
    }
    for p in expanded {
        search.check()?;
        if !out.add(p, year_filter) {
            break;
        }
    }
    Ok(out.out)
}

fn contains_all(haystack: &[&str], needles: &[&str]) -> bool {
    needles.iter().all(|n| haystack.contains(n))
}

/// A query with no letter or digit in it (`symbolNameMatches`): the names that have none either
/// ("!!!", "÷", "?"), beginning with the query as written; the whole name first, a title before an
/// artist or an album, then library order.
fn symbol_name_matches(index: &SearchIndex, needle: &str) -> Vec<usize> {
    if needle.is_empty() {
        return Vec::new();
    }
    let needle_units = len16(needle);
    let mut found: Vec<(i32, usize)> = Vec::new();
    for (p, (document, track)) in index.documents.iter().zip(&index.songs).enumerate() {
        let mut best: Option<i32> = None;
        let values = [&track.title, &track.artist, &track.album];
        for (field, value) in values.iter().enumerate() {
            // A field with an indexed form has letters or digits.
            if document.field(field).is_some() {
                continue;
            }
            let Some(name) = value.as_deref().map(kt::trim) else {
                continue;
            };
            if !kt::starts_with_ignore_case(name, needle) {
                continue;
            }
            let rank = FIELD_TIERS[field] * 2 + i32::from(len16(name) != needle_units);
            if best.is_none_or(|b| rank < b) {
                best = Some(rank);
            }
        }
        if let Some(rank) = best {
            found.push((rank, p));
        }
    }
    found.sort();
    found
        .into_iter()
        .take(SEARCH_RESULT_LIMIT)
        .map(|(_, p)| p)
        .collect()
}

/// One lexical match (`RankedTrack`).
struct Ranked {
    position: usize,
    rank: i32,
    affinity: f64,
}

/// `lexicalRanking`: every track that matches, by rank, then affinity (more first), then name,
/// then library order.
fn lexical_ranking(
    index: &SearchIndex,
    normalized_needle: &str,
    spaced_needle: Option<&str>,
    search: &Search<'_>,
) -> Result<Vec<Ranked>, Cancelled> {
    let query_tokens = search_tokens(normalized_needle);
    let spaced_query = spaced_needle.map(SpacedQuery::new);
    let unfinished_ph = UnfinishedPh::new(normalized_needle, &query_tokens);
    let mut out: Vec<Ranked> = Vec::new();
    for (position, document) in index.documents.iter().enumerate() {
        if position % CANCELLATION_CHECK_INTERVAL == 0 {
            search.check()?;
        }
        let joined = lexical_rank(document, normalized_needle, &query_tokens);
        let spaced = spaced_query.as_ref().and_then(|q| {
            min_of_not_null(
                phrase_rank(document, q),
                whole_words_rank(document, &q.words),
            )
        });
        // The better of the two readings.
        let rank = min_of_not_null(joined, spaced).or_else(|| {
            let query = unfinished_ph.as_ref()?;
            unfinished_ph_rank(document, &index.songs[position], query, &query_tokens)
        });
        if let Some(rank) = rank {
            out.push(Ranked {
                position,
                rank,
                affinity: search.affinity_of(&index.songs[position].id),
            });
        }
    }
    let name_key = |r: &Ranked| -> &str {
        let d = &index.documents[r.position];
        (0..4).find_map(|i| d.field(i)).unwrap_or("")
    };
    out.sort_by(|a, b| {
        a.rank
            .cmp(&b.rank)
            .then_with(|| b.affinity.total_cmp(&a.affinity))
            .then_with(|| kt::compare_utf16(name_key(a), name_key(b)))
            .then_with(|| a.position.cmp(&b.position))
    });
    Ok(out)
}

fn min_of_not_null(first: Option<i32>, second: Option<i32>) -> Option<i32> {
    match (first, second) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

/// Field-major rank (`SearchDocument.lexicalRank`): WHERE the query matched outranks HOW well.
fn lexical_rank(
    document: &Document,
    normalized_needle: &str,
    query_tokens: &[&str],
) -> Option<i32> {
    let mut best: Option<i32> = None;
    for (field_index, tier) in FIELD_TIERS.iter().enumerate() {
        let Some(field) = document.field(field_index) else {
            continue;
        };
        let Some(quality) = field_quality(
            field,
            document.tokens(field_index),
            document.spaced(field_index),
            document.spaced_tokens(field_index),
            normalized_needle,
            query_tokens,
        ) else {
            continue;
        };
        let rank = tier * QUALITY_SPAN + quality;
        best = min_of_not_null(best, Some(rank));
    }
    // A recording query can span metadata fields: "eminem mockingbird" must match artist +
    // title. Genre is excluded so an unrelated genre tag cannot identify a song.
    if query_tokens.len() > 1 {
        let identity = || {
            (0..3)
                .flat_map(|i| document.tokens(i).iter())
                .chain((0..3).flat_map(|i| document.spaced_tokens(i).iter()))
        };
        let all_held = query_tokens.iter().enumerate().all(|(at, q)| {
            identity().any(|t| t.starts_with(*q))
                || (*q == "and" && spoken_and(document, query_tokens, at))
        });
        if all_held {
            let title_tokens = document.tokens(0);
            let spaced_title = document.spaced_tokens(0);
            let complete_title = (!title_tokens.is_empty()
                && title_tokens.iter().all(|t| query_tokens.contains(&&**t)))
                || (!spaced_title.is_empty()
                    && spaced_title.iter().all(|t| query_tokens.contains(&&**t)));
            let touches_title = query_tokens.iter().any(|q| {
                title_tokens.iter().any(|t| t.starts_with(*q))
                    || spaced_title.iter().any(|t| t.starts_with(*q))
            });
            let rank = if complete_title {
                0
            } else if touches_title {
                2
            } else {
                QUALITY_SPAN + 2
            };
            best = min_of_not_null(best, Some(rank));
        }
    }
    best
}

/// A query read with its hyphens and slashes as spaces (`SpacedQuery`), with what every document
/// is asked about it made once.
struct SpacedQuery {
    phrase: String,
    words: Vec<String>,
    at_start: String,
    at_end: String,
    inside: String,
}

impl SpacedQuery {
    fn new(phrase: &str) -> SpacedQuery {
        SpacedQuery {
            phrase: phrase.to_owned(),
            words: search_tokens(phrase)
                .into_iter()
                .map(str::to_owned)
                .collect(),
            at_start: format!("{phrase} "),
            at_end: format!(" {phrase}"),
            inside: format!(" {phrase} "),
        }
    }

    /// 0 the whole of `text`, 1 its first words, 4 words inside it; `None` when it does not hold
    /// the phrase.
    fn quality(&self, text: &str) -> Option<i32> {
        if text == self.phrase {
            Some(0)
        } else if text.starts_with(&self.at_start) {
            Some(1)
        } else if text.ends_with(&self.at_end) || text.contains(&self.inside) {
            Some(4)
        } else {
            None
        }
    }

    /// Whether `text` holds the phrase with its last word still unfinished.
    fn begins(&self, text: &str) -> bool {
        text.starts_with(&self.phrase) || text.contains(&self.at_end)
    }
}

/// `SearchDocument.phraseRank`: the spaced query as a phrase of whole words of a field; a phrase
/// whose last word is still being typed is the weakest match there is.
fn phrase_rank(document: &Document, query: &SpacedQuery) -> Option<i32> {
    let mut best: Option<i32> = None;
    let mut unfinished = false;
    for (field_index, tier) in FIELD_TIERS.iter().enumerate() {
        let field = document.field(field_index);
        let spaced = document.spaced(field_index);
        let quality = min_of_not_null(
            field.and_then(|f| query.quality(f)),
            spaced.and_then(|s| query.quality(s)),
        );
        let Some(quality) = quality else {
            if !unfinished {
                unfinished = field.is_some_and(|f| query.begins(f))
                    || spaced.is_some_and(|s| query.begins(s));
            }
            continue;
        };
        let rank = tier * QUALITY_SPAN + quality;
        best = min_of_not_null(best, Some(rank));
    }
    best.or(unfinished.then_some(UNFINISHED_PHRASE_RANK))
}

/// A query typed up to the "p" of a "ph", with what every document is asked about it made once.
struct UnfinishedPh<'a> {
    /// The needle without its "p", and with the pair it may become: "al" and "alf" for "alp".
    begun: &'a str,
    folded_needle: String,
    /// The same of its last word.
    begun_last: &'a str,
    folded_last: String,
}

impl<'a> UnfinishedPh<'a> {
    fn new(needle: &'a str, query_tokens: &[&'a str]) -> Option<UnfinishedPh<'a>> {
        let begun = needle.strip_suffix('p')?;
        let begun_last = query_tokens.last()?.strip_suffix('p')?;
        Some(UnfinishedPh {
            begun,
            folded_needle: format!("{begun}f"),
            begun_last,
            folded_last: format!("{begun_last}f"),
        })
    }
}

/// `SearchDocument.unfinishedPhRank`: the fold makes one "f" of a "ph", so "alp" on the way to
/// "alphaville" began no word of the index, and the song that "al" and "alph" find was gone for one
/// letter in between. As with an unfinished phrase the weakest match there is, and only where the
/// name itself is written with a "ph": "step" is no beginning of "Stefani". Letters inside a word
/// count as they do for any query: "morp" of "Metamorphosis".
fn unfinished_ph_rank(
    document: &Document,
    track: &SearchTrack,
    query: &UnfinishedPh<'_>,
    query_tokens: &[&str],
) -> Option<i32> {
    let written = [&track.title, &track.artist, &track.album, &track.genre];
    let written_with = |field: usize, test: &dyn Fn(&str) -> bool| {
        written[field]
            .as_deref()
            .is_some_and(|name| written_readings(name).iter().any(|text| test(text)))
    };
    let whole = (0..written.len()).any(|field| {
        document
            .field(field)
            .is_some_and(|f| f.contains(&query.folded_needle))
            && written_with(field, &|text| {
                before_each_ph(text).any(|before| before.ends_with(query.begun))
            })
    });
    if whole {
        return Some(UNFINISHED_PHRASE_RANK);
    }
    let begins = |field: usize, word: &str| {
        document.tokens(field).iter().any(|t| t.starts_with(word))
            || document
                .spaced_tokens(field)
                .iter()
                .any(|t| t.starts_with(word))
    };
    // A genre does not take part in a query of several words, as in [`lexical_rank`].
    let searched = if query_tokens.len() == 1 { 0..4 } else { 0..3 };
    let last_held = searched.clone().any(|field| {
        begins(field, &query.folded_last)
            && written_with(field, &|text| {
                before_each_ph(text)
                    .any(|before| before.rsplit(' ').next() == Some(query.begun_last))
            })
    });
    if !last_held {
        return None;
    }
    let others = &query_tokens[..query_tokens.len() - 1];
    let all_held = others.iter().enumerate().all(|(at, word)| {
        searched.clone().any(|field| begins(field, word))
            || (*word == "and" && spoken_and(document, query_tokens, at))
    });
    all_held.then_some(UNFINISHED_PHRASE_RANK)
}

/// `SearchDocument.spokenAnd`: whether the "and" at `at` is the ampersand of a name, read beside
/// the query's word before or after it.
fn spoken_and(document: &Document, query_tokens: &[&str], at: usize) -> bool {
    let before = at.checked_sub(1).and_then(|i| query_tokens.get(i));
    let after = query_tokens.get(at + 1);
    for field_index in 0..3 {
        let Some(spaced) = document.spaced(field_index) else {
            continue;
        };
        if let Some(before) = before {
            if spaced.starts_with(&format!("{before} and "))
                || spaced.contains(&format!(" {before} and "))
            {
                return true;
            }
        }
        if let Some(after) = after {
            if spaced.contains(&format!(" and {after}")) {
                return true;
            }
        }
    }
    false
}

/// `SearchDocument.wholeWordsRank`: the spaced query's words spread over the title, the artist and
/// the album, each a whole word of one; from three words on.
fn whole_words_rank(document: &Document, words: &[String]) -> Option<i32> {
    if words.len() < 3 {
        return None;
    }
    let held = |word: &str, field: usize| {
        document.tokens(field).iter().any(|t| &**t == word)
            || document.spaced_tokens(field).iter().any(|t| &**t == word)
    };
    if !words.iter().all(|w| held(w, 0) || held(w, 1) || held(w, 2)) {
        return None;
    }
    let title = document.tokens(0);
    let spaced_title = document.spaced_tokens(0);
    let in_words = |t: &str| words.iter().any(|w| w == t);
    let complete_title = (!title.is_empty() && title.iter().all(|t| in_words(t)))
        || (!spaced_title.is_empty() && spaced_title.iter().all(|t| in_words(t)));
    Some(if complete_title {
        0
    } else if words.iter().any(|w| held(w, 0)) {
        2
    } else {
        QUALITY_SPAN + 2
    })
}

/// `fieldQuality`: how well the query matches one field, read both ways it can be typed.
fn field_quality(
    field: &str,
    tokens: &[Box<str>],
    spaced: Option<&str>,
    spaced_tokens: &[Box<str>],
    normalized_needle: &str,
    query_tokens: &[&str],
) -> Option<i32> {
    if field == normalized_needle || spaced == Some(normalized_needle) {
        return Some(0);
    }
    if field.starts_with(normalized_needle)
        || spaced.is_some_and(|s| s.starts_with(normalized_needle))
    {
        return Some(1);
    }
    if tokens.iter().any(|t| t.starts_with(normalized_needle))
        || spaced_tokens
            .iter()
            .any(|t| t.starts_with(normalized_needle))
    {
        return Some(2);
    }
    if !query_tokens.is_empty()
        && query_tokens.iter().all(|q| {
            tokens.iter().any(|t| related_search_tokens(q, t))
                || spaced_tokens.iter().any(|t| related_search_tokens(q, t))
        })
    {
        return Some(3);
    }
    // Inside the spaced reading only a query of several words is looked for: one word found
    // there and not in the field itself is nearly always a piece of the "and" an ampersand is
    // read as.
    if field.contains(normalized_needle)
        || (normalized_needle.contains(' ')
            && spaced.is_some_and(|s| s.contains(normalized_needle)))
    {
        return Some(4);
    }
    None
}

/// Length in UTF-16 units of a normalized word (letters, digits and marks of the BMP only).
fn units(s: &str) -> usize {
    if s.is_ascii() {
        s.len()
    } else {
        s.chars().count()
    }
}

/// `relatedSearchTokens`: kinship of a query word and a field word (prefix either way, or a
/// small edit distance between words of four letters or more with the same first letter).
fn related_search_tokens(query_token: &str, field_token: &str) -> bool {
    if query_token == field_token {
        return true;
    }
    // Typing progressively: the query being a prefix of a real word is kinship at any length.
    if field_token.starts_with(query_token) {
        return true;
    }
    let (q_len, f_len) = (units(query_token), units(field_token));
    // The reverse only counts when the field token is a word, not an initial.
    if f_len >= 3 && query_token.starts_with(field_token) {
        return true;
    }
    if q_len < 4 || f_len < 4 || query_token.chars().next() != field_token.chars().next() {
        return false;
    }
    let allowed = if q_len.max(f_len) >= 8 { 2 } else { 1 };
    edit_distance_at_most(query_token, field_token, allowed)
}

/// `editDistanceAtMost`: whether the Levenshtein distance is at most `limit`, stopping as soon as
/// a row exceeds it.
fn edit_distance_at_most(left: &str, right: &str, limit: usize) -> bool {
    let left: Vec<char> = left.chars().collect();
    let right: Vec<char> = right.chars().collect();
    if left.len().abs_diff(right.len()) > limit {
        return false;
    }
    let mut previous: Vec<usize> = (0..=right.len()).collect();
    let mut current = vec![0usize; right.len() + 1];
    for (li, &lc) in left.iter().enumerate() {
        current[0] = li + 1;
        let mut row_minimum = current[0];
        for (ri, &rc) in right.iter().enumerate() {
            current[ri + 1] = (current[ri] + 1)
                .min(previous[ri + 1] + 1)
                .min(previous[ri] + usize::from(lc != rc));
            row_minimum = row_minimum.min(current[ri + 1]);
        }
        if row_minimum > limit {
            return false;
        }
        std::mem::swap(&mut previous, &mut current);
    }
    previous[right.len()] <= limit
}
