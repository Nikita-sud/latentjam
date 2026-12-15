// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `chain/QueueClasses.kt` (core/smart): kinds of track that jar in a queue started
//! outside them (children's songs, memes, political songs, chanson, karaoke, spoken word, and
//! dance music after a calm seed). A candidate of a kind its seed is not of loses `lambda`
//! standard deviations of the hop's candidate scores (applied by the chain).
//!
//! `WHOLE_WORDS`' regular expressions are matched by [`whole_word`], which quotes them.

use super::metadata::TrackMeta;
use crate::kt::strings::{
    is_letter_or_number, is_regex_space, lowercase, run_length, starts_with_at, trim,
    unit_before_is,
};

/// One kind (`Kind`, QueueClasses.kt).
struct Kind {
    name: &'static str,
    genre: &'static [&'static str],
    tokens: &'static [&'static str],
    text: &'static [&'static str],
    /// The kind pays only after a seed of one of these kinds; empty is any seed.
    seed_in: &'static [&'static str],
    /// The kind is free after a seed of one of these kinds.
    seed_not_in: &'static [&'static str],
    /// False for kinds that only describe the seed.
    pays: bool,
}

/// `WHOLE_WORDS`' entries (no kind lists a bare "radio" today; it only appears as a token).
const WHOLE_WORDS: [&str; 5] = ["happy birthday", "meme", "interview", "ost", "radio"];

/// `WHOLE_WORDS[word].containsMatchIn(s)`: `(?<![\p{L}\p{N}])` + word + `(?![\p{L}\p{N}])`, and
/// for "radio" also `(?!\s+(?:edit|mix|version))` (`\s` ASCII).
pub fn whole_word(s: &str, word: &str) -> bool {
    let chars: Vec<char> = s.chars().collect();
    let letter = |c: char| is_letter_or_number(c, false);
    (0..chars.len()).any(|p| {
        if !starts_with_at(&chars, p, word, false) || unit_before_is(&chars, p, letter) {
            return false;
        }
        let end = p + word.chars().count();
        if chars.get(end).is_some_and(|&c| letter(c)) {
            return false;
        }
        if word == "radio" {
            let ws = run_length(&chars, end, is_regex_space);
            if ws > 0
                && ["edit", "mix", "version"]
                    .iter()
                    .any(|w| starts_with_at(&chars, end + ws, w, false))
            {
                return false;
            }
        }
        true
    })
}

/// `has`: a substring, except the short words that hide inside others, which match as whole
/// words only.
fn has(s: &str, entry: &str) -> bool {
    if WHOLE_WORDS.contains(&entry) {
        whole_word(s, entry)
    } else {
        s.contains(entry)
    }
}

impl Kind {
    fn matches(&self, meta: &TrackMeta) -> bool {
        let f = meta.fields();
        let g = lowercase(f.genre.as_deref().unwrap_or(""));
        if self.genre.iter().any(|e| has(&g, e)) {
            return true;
        }
        if !self.tokens.is_empty() && g.split(';').any(|t| self.tokens.contains(&trim(t))) {
            return true;
        }
        if self.text.is_empty() {
            return false;
        }
        let joined = [&f.title, &f.artist, &f.album]
            .iter()
            .map(|v| v.as_deref().unwrap_or(""))
            .collect::<Vec<_>>()
            .join(" | ");
        let s = lowercase(&joined);
        self.text.iter().any(|e| has(&s, e))
    }
}

const KINDS: [Kind; 9] = [
    Kind {
        name: "kids",
        genre: &[
            "children",
            "kids",
            "nursery",
            "lullab",
            "детск",
            "animation ost",
            "kid-friendly",
            "kid friendly",
        ],
        tokens: &[],
        // "Happy Birthday", never a bare "birthday".
        text: &["смешарик", "smeshariki", "мультфильм", "happy birthday"],
        seed_in: &[],
        seed_not_in: &[],
        pays: true,
    },
    Kind {
        name: "meme",
        genre: &[
            "meme",
            "sound effect",
            "tiktok",
            "voice recording",
            "ringtone",
            "game audio",
        ],
        tokens: &[],
        text: &["meme", "-мем", " мем", "sound effect"],
        seed_in: &[],
        seed_not_in: &["soundMood"],
        pays: true,
    },
    Kind {
        name: "political",
        genre: &[
            "patriotic",
            "revolutionary song",
            "soviet song",
            "political",
            "military",
            "patriotic folk",
        ],
        tokens: &[],
        text: &["донбасс"],
        seed_in: &[],
        seed_not_in: &[],
        pays: true,
    },
    Kind {
        name: "chanson",
        genre: &["chanson", "шансон"],
        tokens: &[],
        text: &[],
        seed_in: &[],
        seed_not_in: &[],
        pays: true,
    },
    Kind {
        name: "karaoke",
        genre: &["karaoke"],
        tokens: &[],
        text: &["karaoke", "originally performed by"],
        seed_in: &[],
        seed_not_in: &[],
        pays: true,
    },
    Kind {
        name: "spoken",
        genre: &[
            "spoken word",
            "field recording",
            "audiobook",
            "podcast",
            "speech",
            "jingle",
            "comedy sketch",
            "interview",
            "spoken weird",
            "sound poetry",
            "radio art",
            "audio collage",
            "sound collage",
            "musique concrete",
            "sound art",
        ],
        tokens: &["radio"],
        text: &["field recording", "audiobook", "interview"],
        seed_in: &[],
        seed_not_in: &[],
        pays: true,
    },
    Kind {
        name: "energetic",
        genre: &[
            "electro house",
            "big room",
            "dubstep",
            "drum and bass",
            "drum & bass",
            "dnb",
            "trance",
            "hardstyle",
            "techno",
            "eurodance",
            "breakbeat",
            "edm",
            "future bass",
            "hardcore",
            "phonk",
            "dance-pop",
            "deep house",
            "tech house",
            "progressive house",
            "future house",
            "bass house",
        ],
        tokens: &["electro", "house", "dance", "electronic dance music"],
        text: &[],
        seed_in: &["calm"],
        seed_not_in: &[],
        pays: true,
    },
    Kind {
        name: "calm",
        genre: &[
            "ambient",
            "downtempo",
            "chill",
            "lo-fi",
            "lofi",
            "new age",
            "drone",
            "dungeon synth",
            "trip hop",
            "trip-hop",
            "meditation",
            "sleep",
            "minimalism",
        ],
        tokens: &[],
        text: &[],
        seed_in: &[],
        seed_not_in: &[],
        pays: false,
    },
    Kind {
        name: "soundMood",
        genre: &[
            "ost",
            "soundtrack",
            "score",
            "anime",
            "game",
            "ambient",
            "chill",
            "lo-fi",
            "new age",
            "dungeon",
            "downtempo",
            "meme",
            "comedy",
            "sound effect",
            "tiktok",
            "instrumental",
            "classical",
            "orchestral",
            "epic",
        ],
        tokens: &[],
        text: &[],
        seed_in: &[],
        seed_not_in: &[],
        pays: false,
    },
];

/// The kinds a track is of, by name, in the Kotlin's kind order (diagnostics and tests).
pub fn kinds_of(meta: &TrackMeta) -> Vec<&'static str> {
    KINDS
        .iter()
        .filter(|k| k.matches(meta))
        .map(|k| k.name)
        .collect()
}

/// The kinds a track is of as bits, bit `i` for the `i`-th kind in the Kotlin's order.
pub fn kind_mask(meta: &TrackMeta) -> u16 {
    KINDS
        .iter()
        .enumerate()
        .filter(|(_, k)| k.matches(meta))
        .fold(0, |m, (i, _)| m | (1 << i))
}

/// `QueueClasses`: the class penalty of one plan.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct QueueClasses {
    /// Standard deviations of the hop's candidate scores a paying candidate loses.
    pub lambda: f32,
}

impl QueueClasses {
    /// With penalty `lambda`.
    pub fn new(lambda: f32) -> QueueClasses {
        QueueClasses { lambda }
    }

    /// [`Self::penalised`] from each row's [`kind_mask`] (kept per snapshot): the same answer,
    /// since a row's kinds depend on its metadata alone. `masks[seed_row]` gives the seed's kinds.
    pub fn penalised_by_masks(&self, masks: &[u16], seed_row: usize) -> Vec<bool> {
        let seed = masks.get(seed_row).copied().unwrap_or(0);
        let seed_has = |name: &str| {
            KINDS
                .iter()
                .enumerate()
                .any(|(i, k)| k.name == name && seed & (1 << i) != 0)
        };
        let mut paying = 0u16;
        for (i, kind) in KINDS.iter().enumerate() {
            if kind.pays
                && !seed_has(kind.name)
                && (kind.seed_in.is_empty() || kind.seed_in.iter().any(|k| seed_has(k)))
                && !kind.seed_not_in.iter().any(|k| seed_has(k))
            {
                paying |= 1 << i;
            }
        }
        masks
            .iter()
            .enumerate()
            .map(|(row, &m)| row != seed_row && m & paying != 0)
            .collect()
    }

    /// `penalised(snapshot, seedRow)`: whether each row pays after `seed_row`'s seed. `metas` are
    /// the snapshot's tracks' metadata in row order.
    pub fn penalised(&self, metas: &[&TrackMeta], seed_row: usize) -> Vec<bool> {
        let seed_kinds: Vec<&str> = match metas.get(seed_row) {
            Some(seed) => kinds_of(seed),
            None => Vec::new(),
        };
        let paying: Vec<&Kind> = KINDS
            .iter()
            .filter(|kind| {
                kind.pays
                    && !seed_kinds.contains(&kind.name)
                    && (kind.seed_in.is_empty()
                        || kind.seed_in.iter().any(|k| seed_kinds.contains(k)))
                    && !kind.seed_not_in.iter().any(|k| seed_kinds.contains(k))
            })
            .collect();
        metas
            .iter()
            .enumerate()
            .map(|(row, meta)| row != seed_row && paying.iter().any(|k| k.matches(meta)))
            .collect()
    }
}
