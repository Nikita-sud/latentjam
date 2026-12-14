// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `bert-base-uncased`-style tokenization over the text encoder's own vocabulary: a port of the
//! phone's `BertWordPieceTokenizer.kt` (core/smart/.../text/BertWordPieceTokenizer.kt).
//!
//! A basic pass (clean, space out CJK, split on whitespace, lowercase, strip accents, split on
//! punctuation), then WordPiece: greedy longest-match subwords with `##` continuations, `[UNK]` for
//! the whole word when any piece fails, wrapped in `[CLS] … [SEP]`.
//!
//! Lengths and substrings are counted in UTF-16 units, as the Kotlin does (a word of 51–100 code
//! points above the BMP is `[UNK]` there by length where the Python reference counts code points;
//! the port keeps the phone's answer).

use std::collections::HashMap;

use crate::unicode;

/// The phone's tokenizer.
#[derive(Debug, Clone)]
pub struct Tokenizer {
    vocab: HashMap<String, i32>,
    unk: i32,
    cls: i32,
    sep: i32,
    max_input_chars_per_word: usize,
    max_len: usize,
}

impl Tokenizer {
    /// A tokenizer over `vocab` (token to id) truncating to `max_len` ids, `[CLS]` and `[SEP]`
    /// included (the app uses [`crate::text::MAX_TOKENS`]). `None` when `[UNK]`, `[CLS]` or `[SEP]`
    /// is missing.
    pub fn new(vocab: HashMap<String, i32>, max_len: usize) -> Option<Tokenizer> {
        Some(Tokenizer {
            unk: *vocab.get("[UNK]")?,
            cls: *vocab.get("[CLS]")?,
            sep: *vocab.get("[SEP]")?,
            vocab,
            max_input_chars_per_word: 100,
            max_len,
        })
    }

    /// Parses a BERT `vocab.txt`: one token per line, the line index is its id (a later duplicate
    /// wins). Lines end at `\n`, `\r\n` or `\r`, as Java's `readLine` reads them.
    pub fn parse_vocab(text: &str) -> HashMap<String, i32> {
        let mut map = HashMap::with_capacity(32_768);
        let mut id = 0;
        let mut rest = text;
        while !rest.is_empty() {
            let end = rest.find(['\n', '\r']).unwrap_or(rest.len());
            map.insert(rest[..end].to_string(), id);
            id += 1;
            let tail = &rest[end..];
            rest = if let Some(t) = tail.strip_prefix("\r\n") {
                t
            } else if !tail.is_empty() {
                &tail[1..]
            } else {
                tail
            };
        }
        map
    }

    /// The input ids of `text`, `[CLS]` first and `[SEP]` last.
    pub fn encode(&self, text: &str) -> Vec<i32> {
        let mut pieces = vec![self.cls];
        'outer: for token in basic_tokenize(text) {
            for piece in self.word_piece(&token) {
                pieces.push(piece);
                // Room for the trailing [SEP]; transformers truncates the same way.
                if pieces.len() >= self.max_len.saturating_sub(1) {
                    break 'outer;
                }
            }
        }
        pieces.push(self.sep);
        pieces
    }

    fn word_piece(&self, token: &str) -> Vec<i32> {
        let units: Vec<u16> = token.encode_utf16().collect();
        if units.len() > self.max_input_chars_per_word {
            return vec![self.unk];
        }
        let mut out = Vec::new();
        let mut start = 0;
        while start < units.len() {
            let mut end = units.len();
            let mut matched = None;
            while start < end {
                // A cut through a surrogate pair is no valid string, and no vocabulary line.
                if let Ok(sub) = String::from_utf16(&units[start..end]) {
                    let found = if start > 0 {
                        self.vocab.get(&format!("##{sub}"))
                    } else {
                        self.vocab.get(&sub)
                    };
                    if let Some(&id) = found {
                        matched = Some(id);
                        break;
                    }
                }
                end -= 1;
            }
            // One un-matchable piece makes the WHOLE word [UNK], not just that piece.
            let Some(id) = matched else {
                return vec![self.unk];
            };
            out.push(id);
            start = end;
        }
        out
    }
}

fn basic_tokenize(text: &str) -> Vec<String> {
    let prepared = space_out_cjk(&clean_text(text));
    let mut out = Vec::new();
    for token in prepared.split(is_split_whitespace) {
        if token.is_empty() {
            continue;
        }
        out.extend(split_on_punctuation(&strip_accents(&token.to_lowercase())));
    }
    out
}

/// The phone splits with `Regex("\\s+")`, which on Android (ICU) is `[\t\n\f\r\p{Z}]`. After
/// [`clean_text`] only the space, U+2028 and U+2029 can be left of those: the reference's Python
/// `str.split()` splits on them too. (A JVM host run, whose `\s` is ASCII only, would not.)
fn is_split_whitespace(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\u{0C}' | '\r')
        || matches!(
            unicode::category(c as u32),
            unicode::Category::Zs | unicode::Category::Zl | unicode::Category::Zp
        )
}

/// Drops null, replacement and control characters; every whitespace kind becomes a space.
fn clean_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        let cp = c as u32;
        if cp == 0 || cp == 0xFFFD || is_control(cp) {
            continue;
        }
        if is_whitespace(cp) {
            out.push(' ');
        } else {
            out.push(c);
        }
    }
    out
}

fn space_out_cjk(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if is_cjk(c as u32) {
            out.push(' ');
            out.push(c);
            out.push(' ');
        } else {
            out.push(c);
        }
    }
    out
}

/// NFD, then the non-spacing marks it peeled off dropped.
fn strip_accents(token: &str) -> String {
    unicode::nfd(token)
        .chars()
        .filter(|&c| !unicode::is_non_spacing_mark(c as u32))
        .collect()
}

fn split_on_punctuation(token: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    for c in token.chars() {
        if is_punctuation(c as u32) {
            if !current.is_empty() {
                out.push(std::mem::take(&mut current));
            }
            out.push(c.to_string());
        } else {
            current.push(c);
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

fn is_whitespace(cp: u32) -> bool {
    cp == ' ' as u32
        || cp == '\t' as u32
        || cp == '\n' as u32
        || cp == '\r' as u32
        || unicode::is_space_separator(cp)
}

fn is_control(cp: u32) -> bool {
    if cp == '\t' as u32 || cp == '\n' as u32 || cp == '\r' as u32 {
        false
    } else {
        unicode::is_control_category(cp)
    }
}

/// transformers counts every non-alphanumeric ASCII character as punctuation, plus any `P*`.
fn is_punctuation(cp: u32) -> bool {
    (33..=47).contains(&cp)
        || (58..=64).contains(&cp)
        || (91..=96).contains(&cp)
        || (123..=126).contains(&cp)
        || unicode::is_punctuation_category(cp)
}

fn is_cjk(cp: u32) -> bool {
    (0x4E00..=0x9FFF).contains(&cp)
        || (0x3400..=0x4DBF).contains(&cp)
        || (0x20000..=0x2A6DF).contains(&cp)
        || (0x2A700..=0x2B73F).contains(&cp)
        || (0x2B740..=0x2B81F).contains(&cp)
        || (0x2B820..=0x2CEAF).contains(&cp)
        || (0xF900..=0xFAFF).contains(&cp)
        || (0x2F800..=0x2FA1F).contains(&cp)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tiny(tokens: &[&str]) -> Tokenizer {
        let vocab = tokens
            .iter()
            .enumerate()
            .map(|(i, t)| (t.to_string(), i as i32))
            .collect();
        Tokenizer::new(vocab, 512).unwrap()
    }

    // TextUnicodeCategoryTest.`normalization and category decisions affect tokens like the reference`
    #[test]
    fn normalization_and_category_decisions_affect_tokens_like_the_reference() {
        let t = tiny(&["[UNK]", "[CLS]", "[SEP]", "a", "\u{55A}", "b"]);
        // Armenian punctuation must split into its own token.
        assert_eq!(t.encode("a\u{55A}b"), [1, 3, 4, 5, 2]);
        // Hebrew Mn marks must be stripped.
        assert_eq!(t.encode("a\u{5BF}"), [1, 3, 2]);
    }

    #[test]
    fn wordpiece_takes_the_longest_match_and_a_failed_piece_unks_the_word() {
        let t = tiny(&["[UNK]", "[CLS]", "[SEP]", "un", "##aff", "##able", "x", "é"]);
        assert_eq!(t.encode("Unaffable"), [1, 3, 4, 5, 2]);
        assert_eq!(t.encode("unaffablez x"), [1, 0, 6, 2]);
        // Accents go before the lookup: "é" is never seen, "e" is not in this vocabulary.
        assert_eq!(t.encode("É"), [1, 0, 2]);
    }

    #[test]
    fn truncation_keeps_room_for_sep() {
        let mut t = tiny(&["[UNK]", "[CLS]", "[SEP]", "a"]);
        t.max_len = 4;
        assert_eq!(t.encode("a a a a a"), [1, 3, 3, 2]);
    }

    #[test]
    fn whitespace_kinds_split_and_controls_vanish() {
        let t = tiny(&["[UNK]", "[CLS]", "[SEP]", "a", "b", "ab"]);
        assert_eq!(t.encode("a\u{2028}b"), [1, 3, 4, 2]);
        assert_eq!(t.encode("a\u{3000}b\tb"), [1, 3, 4, 4, 2]);
        assert_eq!(t.encode("a\u{200B}b"), [1, 5, 2]); // ZERO WIDTH SPACE is Cf: dropped
        assert_eq!(t.encode("a\u{0}\u{FFFD}b"), [1, 5, 2]);
    }

    #[test]
    fn vocab_lines_end_like_java_readline() {
        let v = Tokenizer::parse_vocab("a\r\nb\rc\nd");
        assert_eq!(v["a"], 0);
        assert_eq!(v["b"], 1);
        assert_eq!(v["c"], 2);
        assert_eq!(v["d"], 3);
        assert_eq!(Tokenizer::parse_vocab("x\n").len(), 1);
    }
}
