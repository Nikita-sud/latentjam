// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Ports of `Genres.kt` (core/smart, `smart`: the coarse genre vocabulary) and
//! `chain/GenreSets.kt` (genre families as sets).
//!
//! Sets are `Vec<String>` in first-seen order, as the Kotlin's `LinkedHashSet`s iterate, without
//! duplicates.

use crate::kt::strings::{is_blank, is_letter_or_digit_unit, lowercase, split_chars, trim};

/// Token/phrase → family; the first alias found wins (`Genres.ALIASES`).
const ALIASES: [(&str, &str); 25] = [
    ("hip", "rap"),
    ("rap", "rap"),
    ("trap", "rap"),
    ("phonk", "rap"),
    ("rock", "rock"),
    ("metal", "rock"),
    ("punk", "rock"),
    ("grunge", "rock"),
    ("pop", "pop"),
    ("europop", "pop"),
    ("dance", "dance"),
    ("electronic", "dance"),
    ("edm", "dance"),
    ("house", "dance"),
    ("techno", "dance"),
    ("eurodance", "dance"),
    ("hi nrg", "dance"),
    ("trance", "dance"),
    ("classical", "classical"),
    ("orchestral", "classical"),
    ("baroque", "classical"),
    ("soundtrack", "soundtrack"),
    ("score", "soundtrack"),
    ("ost", "soundtrack"),
    ("video game", "soundtrack"),
];

const HUB_TOKENS: [&str; 10] = [
    "ost",
    "soundtrack",
    "score",
    "anime",
    "cinematic",
    "orchestral",
    "game",
    "ambient",
    "library",
    "western",
];

/// The common-code tokenizer of both files: maximal runs of `Char.isLetterOrDigit()` units.
fn tokenize(value: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    for c in value.chars() {
        if is_letter_or_digit_unit(c) {
            current.push(c);
        } else if !current.is_empty() {
            tokens.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

fn contains_phrase(tokens: &[String], phrase: &[&str]) -> bool {
    if phrase.is_empty() || phrase.len() > tokens.len() {
        return false;
    }
    (0..=tokens.len() - phrase.len()).any(|start| {
        phrase
            .iter()
            .enumerate()
            .all(|(o, p)| tokens[start + o] == *p)
    })
}

fn alias_of(tokens: &[String]) -> Option<&'static str> {
    ALIASES.iter().find_map(|&(phrase, family)| {
        let words: Vec<&str> = phrase.split(' ').collect();
        contains_phrase(tokens, &words).then_some(family)
    })
}

fn push_unique(out: &mut Vec<String>, value: &str) {
    if !out.iter().any(|v| v == value) {
        out.push(value.to_string());
    }
}

/// `Genres.normalize`: the coarse genre family, or `None` when the tag is missing or says nothing;
/// a tag outside the alias table comes back lower-cased.
pub fn normalize(genre: Option<&str>) -> Option<String> {
    let lowered = lowercase(genre.unwrap_or(""));
    let raw = trim(&lowered);
    if raw.is_empty() || raw == "<unknown>" || raw == "unknown" || raw == "other" {
        return None;
    }
    let tokens = tokenize(raw);
    Some(alias_of(&tokens).map_or_else(|| raw.to_string(), str::to_string))
}

/// `Genres.aliasFamily`: the alias family of one genre value, or `None` (no raw fallback).
pub fn alias_family(genre: Option<&str>) -> Option<&'static str> {
    let lowered = lowercase(genre.unwrap_or(""));
    alias_of(&tokenize(trim(&lowered)))
}

/// `Genres.families`: every family of a possibly multi-genre tag ([`families`] of GenreSets).
pub fn genre_families(genre: Option<&str>) -> Vec<String> {
    families(genre)
}

/// `Genres.nameFamilies`: the coarse naming families, [`normalize`] of each raw value.
pub fn name_families(genre: Option<&str>) -> Vec<String> {
    let mut out = Vec::new();
    for value in raw_list(genre) {
        if let Some(n) = normalize(Some(&value)) {
            push_unique(&mut out, &n);
        }
    }
    out
}

/// `Genres.rawList`: the individual raw values of a joined genre tag, casing preserved.
pub fn raw_list(genre: Option<&str>) -> Vec<String> {
    let Some(g) = genre else {
        return Vec::new();
    };
    split_chars(g, &[';', '/', ',', '|'])
        .into_iter()
        .map(trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string)
        .collect()
}

/// `Genres.rawSet`: lower-cased raw values, first-seen order.
pub fn raw_set(genre: Option<&str>) -> Vec<String> {
    let mut out = Vec::new();
    for value in raw_list(genre) {
        push_unique(&mut out, &lowercase(&value));
    }
    out
}

/// `Genres.isHub`: whether the tag belongs to the dense cinematic/game/anime cluster
/// (`genre.lowercase().split(Regex("[^a-zа-яё]+"))` meets a hub token).
pub fn is_hub(genre: Option<&str>) -> bool {
    let Some(g) = genre else {
        return false;
    };
    let lowered = lowercase(g);
    lowered
        .split(|c: char| !(c.is_ascii_lowercase() || ('а'..='я').contains(&c) || c == 'ё'))
        .any(|t| HUB_TOKENS.contains(&t))
}

// GenreSets.kt

type Families = &'static [&'static str];

/// Phrases → families, longer phrases first (a stable sort by length, descending) (`PHRASES`).
const PHRASES: [(&str, Families); 59] = [
    ("hip hop", &["hiphop"]),
    ("trip hop", &["electronic", "hiphop"]),
    ("drum and bass", &["dnb", "electronic"]),
    ("drum n bass", &["dnb", "electronic"]),
    ("drum bass", &["dnb", "electronic"]),
    ("r b", &["soul"]),
    ("rhythm and blues", &["soul"]),
    ("new age", &["ambient"]),
    ("singer songwriter", &["folk"]),
    ("old time", &["folk", "country"]),
    ("spoken word", &["spoken"]),
    ("sound art", &["experimental"]),
    ("field recording", &["experimental"]),
    ("field recordings", &["experimental"]),
    ("musique concrete", &["experimental"]),
    ("audio collage", &["experimental"]),
    ("sound collage", &["experimental"]),
    ("avant garde", &["experimental"]),
    ("post rock", &["rock"]),
    ("post punk", &["punk", "rock"]),
    ("dream pop", &["pop"]),
    ("dance pop", &["dance", "pop", "electronic"]),
    ("big band", &["jazz"]),
    ("bossa nova", &["latin", "jazz"]),
    ("hi nrg", &["dance", "electronic"]),
    ("lo fi", &["lofi"]),
    ("free jazz", &["jazz"]),
    ("acid jazz", &["jazz"]),
    ("alternative hip hop", &["hiphop"]),
    ("chip music", &["electronic"]),
    ("easy listening", &["easylistening"]),
    ("no wave", &["punk", "rock"]),
    ("middle east", &["world"]),
    ("north african", &["world"]),
    ("asia far east", &["world"]),
    ("kid friendly", &["children"]),
    ("uk garage", &["dance", "electronic"]),
    ("speed garage", &["dance", "electronic"]),
    ("future garage", &["electronic"]),
    ("garage house", &["dance", "electronic"]),
    ("progressive house", &["dance", "electronic"]),
    ("progressive trance", &["dance", "electronic"]),
    ("psychedelic trance", &["dance", "electronic"]),
    ("happy hardcore", &["dance", "electronic"]),
    ("hardcore techno", &["dance", "electronic"]),
    ("new romantic", &["pop", "electronic"]),
    ("chamber pop", &["pop"]),
    ("symphonic metal", &["metal", "rock"]),
    ("symphonic rock", &["rock"]),
    ("rock opera", &["rock"]),
    ("dub techno", &["dance", "electronic"]),
    ("french house", &["dance", "electronic"]),
    ("hardcore hip hop", &["hiphop"]),
    ("hardcore rap", &["hiphop"]),
    ("emo rap", &["hiphop"]),
    ("emo hip hop", &["hiphop"]),
    ("хип хоп", &["hiphop"]),
    ("авторская песня", &["folk"]),
    ("русский рок", &["rock"]),
];

/// `WORDS`: word → families. A word put twice keeps the last families (`buildMap` `put`).
const WORDS: &[(Families, &[&str])] = &[
    (
        &["rock"],
        &[
            "rock",
            "grunge",
            "krautrock",
            "shoegaze",
            "garage",
            "alternative",
            "psychedelic",
            "stoner",
            "britrock",
        ],
    ),
    (
        &["metal", "rock"],
        &[
            "metal",
            "metalcore",
            "deathcore",
            "doom",
            "sludge",
            "thrash",
            "djent",
        ],
    ),
    (
        &["punk", "rock"],
        &["punk", "hardcore", "emo", "screamo", "grindcore", "oi"],
    ),
    (
        &["pop"],
        &["pop", "europop", "kpop", "jpop", "cpop", "schlager"],
    ),
    (
        &["pop", "electronic"],
        &["synthpop", "electropop", "technopop"],
    ),
    (&["pop", "rock"], &["britpop", "powerpop"]),
    (
        &["electronic"],
        &[
            "electronic",
            "electronica",
            "electro",
            "idm",
            "glitch",
            "chiptune",
            "synthwave",
            "darkwave",
            "vaporwave",
            "dubstep",
            "breakbeat",
            "breakcore",
        ],
    ),
    (
        &["dance", "electronic"],
        &[
            "dance",
            "disco",
            "house",
            "techno",
            "trance",
            "edm",
            "eurodance",
            "electrohouse",
            "hardstyle",
            "club",
            "psytrance",
            "nightcore",
            "frenchcore",
            "uptempo",
        ],
    ),
    (&["dnb", "electronic"], &["dnb", "jungle", "drumnbass"]),
    (
        &["ambient", "electronic"],
        &["downtempo", "chillout", "chill"],
    ),
    (&["ambient"], &["ambient", "drone", "meditation"]),
    (
        &["hiphop"],
        &["hiphop", "rap", "trap", "phonk", "grime", "drill"],
    ),
    (&["jazz"], &["jazz", "swing", "bebop", "fusion"]),
    (&["blues"], &["blues", "boogie"]),
    (&["folk"], &["folk", "songwriter", "americana", "bard"]),
    (&["folk", "country"], &["bluegrass"]),
    (&["country"], &["country"]),
    (&["soul"], &["soul", "rnb", "gospel", "motown"]),
    (&["funk", "soul"], &["funk"]),
    (
        &["classical"],
        &[
            "classical",
            "orchestral",
            "baroque",
            "opera",
            "choral",
            "chamber",
            "symphonic",
            "romantic",
            "renaissance",
            "minimalism",
        ],
    ),
    (
        &["soundtrack"],
        &["soundtrack", "score", "ost", "cinematic", "film"],
    ),
    (
        &["experimental"],
        &[
            "experimental",
            "noise",
            "improvisation",
            "improv",
            "avantgarde",
        ],
    ),
    (
        &["reggae"],
        &["reggae", "dub", "ska", "dancehall", "reggaeton"],
    ),
    (
        &["latin"],
        &["latin", "salsa", "cumbia", "tango", "flamenco", "samba"],
    ),
    (
        &["world"],
        &["world", "international", "afrobeat", "balkan", "klezmer"],
    ),
    (&["world", "folk"], &["celtic"]),
    (
        &["spoken"],
        &["spoken", "poetry", "comedy", "audiobook", "podcast"],
    ),
    (&["industrial"], &["industrial"]),
    (&["hiphop"], &["nerdcore", "horrorcore"]),
    (&["electronic"], &["speedcore", "gabber", "breakcore"]),
    (&["electronic", "experimental"], &["electroacoustic"]),
    (&["electronic"], &["bigbeat"]),
    (&["easylistening"], &["lounge", "exotica"]),
    (
        &["world"],
        &[
            "african", "indian", "europe", "european", "french", "fado", "asian",
        ],
    ),
    (&["world", "latin"], &["brazilian"]),
    (&["children"], &["children", "kids", "nursery", "lullaby"]),
    (&["rock"], &["progressive"]),
    (&["chanson"], &["chanson"]),
    (&["lofi"], &["lofi"]),
];

/// Fused-word heads: "synthpop" → pop (+ the prefix's own families) (`HEADS`).
const HEADS: [(&str, Families); 14] = [
    ("pop", &["pop"]),
    ("rock", &["rock"]),
    ("punk", &["punk", "rock"]),
    ("metal", &["metal", "rock"]),
    ("core", &["punk", "rock"]),
    ("folk", &["folk"]),
    ("jazz", &["jazz"]),
    ("funk", &["funk", "soul"]),
    ("wave", &["electronic"]),
    ("gaze", &["rock"]),
    ("step", &["electronic"]),
    ("tronica", &["electronic"]),
    ("house", &["dance", "electronic"]),
    ("hop", &["hiphop"]),
];

/// Russian stems (tokens starting with them) (`STEMS`).
const STEMS: [(&str, Families); 23] = [
    ("рок", &["rock"]),
    ("поп", &["pop"]),
    ("эстрад", &["pop"]),
    ("рэп", &["hiphop"]),
    ("реп", &["hiphop"]),
    ("джаз", &["jazz"]),
    ("блюз", &["blues"]),
    ("фолк", &["folk"]),
    ("бард", &["folk"]),
    ("метал", &["metal", "rock"]),
    ("панк", &["punk", "rock"]),
    ("электрон", &["electronic"]),
    ("танцев", &["dance", "electronic"]),
    ("классич", &["classical"]),
    ("классик", &["classical"]),
    ("саундтрек", &["soundtrack"]),
    ("шансон", &["chanson"]),
    ("регги", &["reggae"]),
    ("соул", &["soul"]),
    ("эмбиент", &["ambient"]),
    ("альтернатив", &["rock"]),
    ("хаус", &["dance", "electronic"]),
    ("техно", &["dance", "electronic"]),
];

const IGNORE: [&str; 14] = [
    "music",
    "musik",
    "музыка",
    "песня",
    "песни",
    "русский",
    "русская",
    "the",
    "and",
    "n",
    "of",
    "genre",
    "misc",
    "other",
];

/// `PHRASES` as token lists, sorted by length descending with a stable sort.
fn phrases() -> Vec<(Vec<&'static str>, Families)> {
    let mut out: Vec<(Vec<&'static str>, Families)> = PHRASES
        .iter()
        .map(|&(p, f)| (p.split(' ').collect(), f))
        .collect();
    out.sort_by_key(|p| std::cmp::Reverse(p.0.len()));
    out
}

fn word(t: &str) -> Option<Families> {
    WORDS
        .iter()
        .rev()
        .find(|(_, words)| words.contains(&t))
        .map(|&(f, _)| f)
}

fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// `wordFamilies`.
fn word_families(t: &str) -> Option<Vec<&'static str>> {
    if let Some(f) = word(t) {
        return Some(f.to_vec());
    }
    if t.chars()
        .next()
        .is_some_and(|c| ('а'..='я').contains(&c) || c == 'ё')
    {
        for &(stem, fam) in &STEMS {
            let hit = if utf16_len(stem) <= 4 {
                t == stem
            } else {
                t.starts_with(stem)
            };
            if hit {
                return Some(fam.to_vec());
            }
        }
        return None;
    }
    for &(head, fam) in &HEADS {
        if utf16_len(t) >= utf16_len(head) + 3 && t.ends_with(head) {
            let prefix = &t[..t.len() - head.len()];
            let mut out: Vec<&'static str> = fam.to_vec();
            for f in word(prefix).unwrap_or(&[]) {
                if !out.contains(f) {
                    out.push(f);
                }
            }
            return Some(out);
        }
    }
    None
}

/// `GenreSets.valueFamilies`: the families of one genre value, and whether the value kept its raw
/// lower-cased self (no family matched).
pub fn value_families(value: &str) -> (Vec<String>, bool) {
    let raw = lowercase(trim(value));
    if raw.is_empty() || raw == "<unknown>" || raw == "unknown" || raw == "other" {
        return (Vec::new(), false);
    }
    let toks = tokenize(&raw);
    let mut out: Vec<String> = Vec::new();
    let mut used = vec![false; toks.len()];
    for (phrase, fam) in phrases() {
        if phrase.len() > toks.len() {
            continue;
        }
        for s in 0..=toks.len() - phrase.len() {
            if (0..phrase.len()).all(|i| toks[s + i] == phrase[i] && !used[s + i]) {
                for f in fam {
                    push_unique(&mut out, f);
                }
                for u in &mut used[s..s + phrase.len()] {
                    *u = true;
                }
            }
        }
    }
    for (i, t) in toks.iter().enumerate() {
        if used[i] || IGNORE.contains(&t.as_str()) {
            continue;
        }
        if let Some(f) = word_families(t) {
            for x in f {
                push_unique(&mut out, x);
            }
        }
    }
    if out.is_empty() && toks.iter().all(|t| IGNORE.contains(&t.as_str())) {
        return (Vec::new(), false);
    }
    if out.is_empty() {
        (vec![raw], true)
    } else {
        (out, false)
    }
}

/// `GenreSets.families`: every family of a possibly multi-valued tag, in first-seen order.
pub fn families(genre: Option<&str>) -> Vec<String> {
    let mut out = Vec::new();
    for piece in split_chars(genre.unwrap_or(""), &[';', '/', ',', '|']) {
        if is_blank(piece) {
            continue;
        }
        for f in value_families(piece).0 {
            push_unique(&mut out, &f);
        }
    }
    out
}

/// `GenreSets.overlap`: the overlap coefficient |A∩B| / min(|A|, |B|); 0 when either is empty.
pub fn overlap(a: &[String], b: &[String]) -> f32 {
    if a.is_empty() || b.is_empty() {
        return 0f32;
    }
    let shared = a.iter().filter(|x| b.contains(x)).count();
    shared as f32 / a.len().min(b.len()) as f32
}
