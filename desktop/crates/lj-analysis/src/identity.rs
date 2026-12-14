// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! What a vector (or a failure) was made under: the identity strings of
//! `DefaultSimilarityEngine.kt` (`vectorIdentity`, lines 1907-1972) and their 128-bit digests
//! (`IdentityDigests.kt`), whose `#d1:` tokens are what the stores keep.

use std::collections::{BTreeMap, HashMap};

use crate::store::segmented_parse_hex as parse_hex;

/// Audio vectors of a track longer than one window.
pub const AUDIO_IDENTITY_VERSION: &str = "audio-v1";
/// Audio vectors of a track of one window (repeated to fill it).
pub const AUDIO_SHORT_IDENTITY_VERSION: &str = "audio-v1-repeat";
/// Remembered failures.
pub const AUDIO_FAILURE_IDENTITY_VERSION: &str = "audio-failure-v2";
/// Trusted-text vectors.
pub const TEXT_IDENTITY_VERSION: &str = "text-v3";

const TOKEN_PREFIX: &str = "#d1:";

/// A collision-safe canonical identity: `version`, then per field `|` and `-1:` for none or
/// `<UTF-16 length>:<value>`.
pub fn vector_identity(version: &str, fields: &[Option<&str>]) -> String {
    let mut out = String::from(version);
    for field in fields {
        out.push('|');
        match field {
            None => out.push_str("-1:"),
            Some(f) => {
                out.push_str(&f.encode_utf16().count().to_string());
                out.push(':');
                out.push_str(f);
            }
        }
    }
    out
}

/// `WindowCoverage.isSingleWindow`: no duration, or at most one window long.
pub fn is_single_window(duration_ms: Option<i64>) -> bool {
    duration_ms.is_none_or(|d| d <= crate::audio::WINDOW_MS)
}

/// The identity of a track's audio vector: its (container-relative) URI, duration and source
/// revision.
pub fn audio_vector_identity(
    uri: Option<&str>,
    duration_ms: Option<i64>,
    source_revision: Option<&str>,
) -> String {
    let version = if is_single_window(duration_ms) {
        AUDIO_SHORT_IDENTITY_VERSION
    } else {
        AUDIO_IDENTITY_VERSION
    };
    let duration = duration_ms.map(|d| d.to_string());
    vector_identity(version, &[uri, duration.as_deref(), source_revision])
}

/// The identity a failure is remembered under.
pub fn audio_failure_identity(
    uri: Option<&str>,
    duration_ms: Option<i64>,
    source_revision: Option<&str>,
) -> String {
    let duration = duration_ms.map(|d| d.to_string());
    vector_identity(
        AUDIO_FAILURE_IDENTITY_VERSION,
        &[uri, duration.as_deref(), source_revision],
    )
}

/// The identity of a trusted-text vector: the string itself.
pub fn text_vector_identity(text: &str) -> String {
    vector_identity(TEXT_IDENTITY_VERSION, &[Some(text)])
}

/// The identity of engine B's artist-free text vector.
pub fn semantic_text_vector_identity(text: &str) -> String {
    vector_identity(&format!("{TEXT_IDENTITY_VERSION}-b"), &[Some(text)])
}

fn mix(value: i64) -> i64 {
    let mut z = value;
    z = (z ^ ((z as u64) >> 30) as i64).wrapping_mul(-0x40a7_b892_e31b_1a47);
    z = (z ^ ((z as u64) >> 27) as i64).wrapping_mul(-0x6b2f_b644_ecce_ee15);
    z ^ ((z as u64) >> 31) as i64
}

/// FNV-1a over the UTF-16 units, then an avalanche.
pub fn hash_high(text: &str) -> i64 {
    let mut h: i64 = -0x340d_631b_7bdd_dcdb;
    let mut length = 0i64;
    for c in text.encode_utf16() {
        h ^= i64::from(c);
        h = h.wrapping_mul(0x100_0000_01b3);
        length += 1;
    }
    mix(h ^ length)
}

/// A second, independent hash over the units.
pub fn hash_low(text: &str) -> i64 {
    let mut h: i64 = 0x2545_F491_4F6C_DD1D;
    let mut length = 0i64;
    for c in text.encode_utf16() {
        h = h
            .wrapping_add(i64::from(c))
            .wrapping_mul(-0x61c8_8646_80b5_83eb);
        h ^= ((h as u64) >> 29) as i64;
        length += 1;
    }
    mix(h.wrapping_add(length))
}

/// `#d1:` and the digest as 32 lowercase hex digits.
pub fn token(hi: i64, lo: i64) -> String {
    format!("{TOKEN_PREFIX}{:016x}{:016x}", hi as u64, lo as u64)
}

/// The token of `identity`'s digest, as a checkpoint stores it.
pub fn token_of(identity: &str) -> String {
    token(hash_high(identity), hash_low(identity))
}

/// The digest a stored token names, or `None` when `stored` is not a token.
pub fn parse_token(stored: &str) -> Option<(i64, i64)> {
    if stored.encode_utf16().count() != TOKEN_PREFIX.len() + 32 || !stored.starts_with(TOKEN_PREFIX)
    {
        return None;
    }
    let body = &stored[TOKEN_PREFIX.len()..];
    if !body.is_ascii() {
        return None;
    }
    let hi = parse_hex(&body[..16])?;
    let lo = parse_hex(&body[16..])?;
    Some((hi as i64, lo as i64))
}

/// Track id to the digest of the identity its vector was made under, in insertion order.
#[derive(Debug, Default, Clone)]
pub struct IdentityDigests {
    cells: HashMap<String, (u64, i64, i64)>,
    order: BTreeMap<u64, String>,
    next: u64,
}

impl IdentityDigests {
    /// Empty.
    pub fn new() -> IdentityDigests {
        IdentityDigests::default()
    }

    /// How many ids are recorded.
    pub fn len(&self) -> usize {
        self.cells.len()
    }

    /// Whether nothing is recorded.
    pub fn is_empty(&self) -> bool {
        self.cells.is_empty()
    }

    /// Whether `id` is recorded.
    pub fn contains(&self, id: &str) -> bool {
        self.cells.contains_key(id)
    }

    /// Whether `id` is recorded under `identity`.
    pub fn matches(&self, id: &str, identity: &str) -> bool {
        self.cells
            .get(id)
            .is_some_and(|&(_, hi, lo)| hi == hash_high(identity) && lo == hash_low(identity))
    }

    /// Records `identity` for `id`; true when that changed what was recorded.
    pub fn put(&mut self, id: &str, identity: &str) -> bool {
        self.put_digest(id, hash_high(identity), hash_low(identity))
    }

    /// Records a string read from a checkpoint: a token as the digest it names, else digested.
    pub fn put_persisted(&mut self, id: &str, stored: &str) {
        match parse_token(stored) {
            Some((hi, lo)) => {
                self.put_digest(id, hi, lo);
            }
            None => {
                self.put(id, stored);
            }
        }
    }

    /// The token recorded for `id`.
    pub fn token_for(&self, id: &str) -> Option<String> {
        self.cells.get(id).map(|&(_, hi, lo)| token(hi, lo))
    }

    /// Whether `stored` (a raw identity or a token) names what is recorded for `id`.
    pub fn matches_stored(&self, id: &str, stored: &str) -> bool {
        if parse_token(stored).is_some() {
            self.token_for(id).as_deref() == Some(stored)
        } else {
            self.matches(id, stored)
        }
    }

    /// Forgets `id`.
    pub fn remove(&mut self, id: &str) -> bool {
        match self.cells.remove(id) {
            Some((seq, _, _)) => {
                self.order.remove(&seq);
                true
            }
            None => false,
        }
    }

    /// Forgets everything.
    pub fn clear(&mut self) {
        self.cells.clear();
        self.order.clear();
    }

    /// The recorded ids in insertion order.
    pub fn ids(&self) -> Vec<String> {
        self.order.values().cloned().collect()
    }

    /// The recorded tokens of the ids `keep` accepts, in insertion order.
    pub fn persisted(&self, keep: impl Fn(&str) -> bool) -> Vec<(String, String)> {
        self.order
            .values()
            .filter(|id| keep(id))
            .map(|id| {
                let (_, hi, lo) = self.cells[id];
                (id.clone(), token(hi, lo))
            })
            .collect()
    }

    fn put_digest(&mut self, id: &str, hi: i64, lo: i64) -> bool {
        if let Some(cell) = self.cells.get_mut(id) {
            if cell.1 == hi && cell.2 == lo {
                return false;
            }
            cell.1 = hi;
            cell.2 = lo;
            return true;
        }
        let seq = self.next;
        self.next += 1;
        self.cells.insert(id.to_string(), (seq, hi, lo));
        self.order.insert(seq, id.to_string());
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_exactly_the_recorded_string() {
        let mut d = IdentityDigests::new();
        assert!(d.put("a", "audio-v2|5:x.mp3|3:120|-1:"));
        assert!(d.matches("a", "audio-v2|5:x.mp3|3:120|-1:"));
        assert!(!d.matches("a", "audio-v2|5:x.mp3|3:121|-1:"));
        assert!(!d.matches("b", "audio-v2|5:x.mp3|3:120|-1:"));
        assert!(!d.put("a", "audio-v2|5:x.mp3|3:120|-1:"));
        assert!(d.put("a", "other"));
        assert!(d.matches("a", "other"));
    }

    #[test]
    fn checkpoints_round_trip_and_legacy_strings_still_match() {
        let mut written = IdentityDigests::new();
        written.put("a", "text-v3|genre; artist; 1999; en");
        written.put("b", "text-v3|other");
        let tokens = written.persisted(|id| id == "a");
        assert_eq!(tokens.len(), 1);
        assert_eq!(tokens[0].0, "a");
        assert_eq!(token_of("text-v3|genre; artist; 1999; en"), tokens[0].1);
        let mut restored = IdentityDigests::new();
        restored.put_persisted("a", &tokens[0].1);
        restored.put_persisted("b", "text-v3|other");
        assert!(restored.matches("a", "text-v3|genre; artist; 1999; en"));
        assert!(restored.matches("b", "text-v3|other"));
        assert!(!restored.matches("b", "text-v3|changed"));
        assert!(restored.matches_stored("a", &tokens[0].1));
        assert!(restored.matches_stored("b", "text-v3|other"));
    }

    #[test]
    fn removal_frees_the_id_and_keeps_the_others() {
        let mut d = IdentityDigests::new();
        for i in 0..200 {
            d.put(&format!("t{i}"), &format!("identity {i}"));
        }
        for i in 0..100 {
            assert!(d.remove(&format!("t{}", i * 2)));
        }
        assert!(!d.remove("t0"));
        for i in 0..100 {
            d.put(&format!("n{i}"), &format!("new {i}"));
        }
        assert_eq!(200, d.len());
        for i in 0..100 {
            assert!(!d.contains(&format!("t{}", i * 2)));
            assert!(d.matches(
                &format!("t{}", i * 2 + 1),
                &format!("identity {}", i * 2 + 1)
            ));
            assert!(d.matches(&format!("n{i}"), &format!("new {i}")));
        }
        let expected: Vec<String> = (0..100)
            .map(|i| format!("t{}", i * 2 + 1))
            .chain((0..100).map(|i| format!("n{i}")))
            .collect();
        assert_eq!(expected, d.ids());
    }

    #[test]
    fn a_token_looking_string_that_is_not_a_token_is_digested() {
        assert_eq!(None, parse_token("#d1:not-hex-at-all-but-thirty-two-chars"));
        assert_eq!(None, parse_token("audio-v2|#d1:"));
    }

    #[test]
    fn identities_are_length_prefixed_in_utf16_units() {
        assert_eq!(
            vector_identity("audio-v1", &[Some("a|b"), None, Some("😀")]),
            "audio-v1|3:a|b|-1:|2:😀"
        );
        assert_eq!(
            audio_vector_identity(Some("Music/x.flac"), Some(10_000), None),
            "audio-v1-repeat|12:Music/x.flac|5:10000|-1:"
        );
        assert_eq!(
            audio_vector_identity(Some("x"), Some(10_001), Some("r")),
            "audio-v1|1:x|5:10001|1:r"
        );
        assert_eq!(
            audio_failure_identity(None, None, None),
            "audio-failure-v2|-1:|-1:|-1:"
        );
        assert_eq!(text_vector_identity("Pop; 1999"), "text-v3|9:Pop; 1999");
        assert_eq!(semantic_text_vector_identity("Pop"), "text-v3-b|3:Pop");
        // A token is "#d1:" and 32 hex digits, 36 characters.
        assert_eq!(token_of("x").len(), 36);
        assert!(parse_token(&token_of("x")).is_some());
    }
}
