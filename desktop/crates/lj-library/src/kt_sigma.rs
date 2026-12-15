// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// The final-sigma rule of `String.toLowerCase(Locale.ROOT)` on a JDK 21:
// `ConditionalSpecialCasing.isFinalCased`. A capital sigma lowercases to the final form U+03C2 when
// a cased letter comes before it and none after it, both looked for only inside the sigma's word,
// where the word is what `BreakIterator.getWordInstance(Locale.ROOT)` says it is. That iterator is
// the JDK's own rule-based one (`sun.text.RuleBasedBreakIterator` over the `WordBreakRules` of
// `sun.text.resources.BreakIteratorRules`), not Unicode's word-boundary algorithm, so Unicode's
// `Final_Sigma` context (what Rust's `to_lowercase` applies) answers differently next to digits,
// dashes, apostrophes, periods, format characters, marks and characters above U+FFFF.
//
// The iterator, as reproduced here:
// - every character has one of its categories (`WORD_CATEGORY`, read from the JDK);
// - from a boundary, the next boundary (`handleNext`) is after the longest text one of these
//   patterns matches, always at least one character; IGNORE characters (format characters but
//   U+00AD) are skipped by the patterns but stay inside the match, and trailing ones join it:
//     let = letter enclosing*          dgt = digit enclosing*
//     word = let+ (mid-word let+)* danda?          number = dgt+ (mid-num dgt+)*
//     1. word? (number word)* (number post-num?)?
//     2. pre-num (number word)* (number post-num?)?
//     3. (ws enclosing*)* \r? line-separator?
//     4. (katakana | CJK mark)*   5. (hiragana | CJK mark)*   6. kanji*
//     7. base enclosing+          8. any one character
// - `isBoundary(offset)` is `following(offset - 1) == offset`, and `following` first syncs on a
//   boundary at or before its offset (`handlePrevious`, which reads the text backwards with a
//   second table) unless the last answer it cached lies before the offset, then steps forward.
//   On a whole code point the sync point is a real boundary, so `following` gives the next real
//   boundary. On the low half of a surrogate pair it is not: the backward table stops after the
//   two halves, read as two lone surrogates, and the position adjustment that follows lands
//   after the pair (`isBoundary` then says yes before the character after any supplementary
//   character that does not start the text). `isFinalCased` calls `isBoundary` on one iterator,
//   so the cache carries from call to call; both are reproduced.
//
// Checked against a JDK 21 on generated strings (`tests/fixtures/jdk_sigma.txt`,
// `oracle/SigmaCasing.java`) and on the text layer's oracle strings.

use std::cmp::Ordering;

use crate::kt_sigma_table::{CASED_LETTER, WORD_CATEGORY};

// The iterator's categories (`WORD_CATEGORY`), named after the rule sets they stand for.
const IGNORE: i8 = -1;
const CONTROL: i8 = 0;
const CJK_MARK_ENCLOSING: i8 = 1; // U+3099, U+309A: CJK marks that are also enclosing
const PERIOD: i8 = 2; // mid-word, mid-num and pre-num
const KANJI: i8 = 3;
const LETTER: i8 = 4;
const DANDA: i8 = 5;
const POST_NUM: i8 = 6;
const CR: i8 = 7;
const QUOTE: i8 = 8; // mid-word and mid-num
const PRE_NUM: i8 = 9;
const CJK_MARK: i8 = 10;
const ENCLOSING: i8 = 11;
const DIGIT: i8 = 12;
const SPACE: i8 = 13; // white space that is a base character
const HIRAGANA: i8 = 14;
const KATAKANA: i8 = 15;
const LINE_SEPARATOR: i8 = 16;
const TAB: i8 = 17; // white space that is a control character
const SOFT_HYPHEN: i8 = 18; // mid-word, not a base character
const MID_NUM: i8 = 19;
const MID_WORD: i8 = 21;

fn in_ranges<T>(ranges: &[T], cp: u32, bounds: impl Fn(&T) -> (u32, u32)) -> Option<usize> {
    ranges
        .binary_search_by(|r| {
            let (first, last) = bounds(r);
            if last < cp {
                Ordering::Less
            } else if first > cp {
                Ordering::Greater
            } else {
                Ordering::Equal
            }
        })
        .ok()
}

fn category(cp: u32) -> i8 {
    in_ranges(&WORD_CATEGORY, cp, |&(first, last, _)| (first, last))
        .map_or(CONTROL, |at| WORD_CATEGORY[at].2)
}

/// `ConditionalSpecialCasing.isCased`: Lu, Ll, Lt, or one of the Other_Lowercase /
/// Other_Uppercase ranges it lists.
fn is_cased(cp: u32) -> bool {
    in_ranges(&CASED_LETTER, cp, |&r| r).is_some()
        || matches!(cp,
            0x02B0..=0x02B8
            | 0x02C0..=0x02C1
            | 0x02E0..=0x02E4
            | 0x0345
            | 0x037A
            | 0x1D2C..=0x1D61
            | 0x2160..=0x217F
            | 0x24B6..=0x24E9)
}

type Class = fn(i8) -> bool;

fn letter(c: i8) -> bool {
    c == LETTER
}
fn digit(c: i8) -> bool {
    c == DIGIT
}
fn enclosing(c: i8) -> bool {
    matches!(c, ENCLOSING | CJK_MARK_ENCLOSING)
}
fn mid_word(c: i8) -> bool {
    matches!(c, PERIOD | QUOTE | SOFT_HYPHEN | MID_WORD)
}
fn mid_num(c: i8) -> bool {
    matches!(c, PERIOD | QUOTE | MID_NUM)
}
fn pre_num(c: i8) -> bool {
    matches!(c, PERIOD | PRE_NUM)
}
fn post_num(c: i8) -> bool {
    c == POST_NUM
}
fn danda(c: i8) -> bool {
    c == DANDA
}
fn white_space(c: i8) -> bool {
    matches!(c, SPACE | TAB)
}
fn carriage_return(c: i8) -> bool {
    c == CR
}
fn line_separator(c: i8) -> bool {
    c == LINE_SEPARATOR
}
fn katakana_run(c: i8) -> bool {
    matches!(c, KATAKANA | CJK_MARK | CJK_MARK_ENCLOSING)
}
fn hiragana_run(c: i8) -> bool {
    matches!(c, HIRAGANA | CJK_MARK | CJK_MARK_ENCLOSING)
}
fn kanji(c: i8) -> bool {
    c == KANJI
}
/// `<base>`: not enclosing, not Cc, Cf, Zl or Zp.
fn base(c: i8) -> bool {
    !matches!(
        c,
        CONTROL | CJK_MARK_ENCLOSING | ENCLOSING | CR | LINE_SEPARATOR | TAB | SOFT_HYPHEN | IGNORE
    )
}
fn any(_: i8) -> bool {
    true
}

/// A regular expression over categories.
enum Re {
    Class(Class),
    Seq(Vec<Re>),
    Alt(Vec<Re>),
    Star(Box<Re>),
}

fn opt(re: Re) -> Re {
    Re::Alt(vec![re, Re::Seq(Vec::new())])
}

fn star(re: Re) -> Re {
    Re::Star(Box::new(re))
}

fn plus(make: impl Fn() -> Re) -> Re {
    Re::Seq(vec![make(), star(make())])
}

fn class(c: Class) -> Re {
    Re::Class(c)
}

/// `<let>`, `<dgt>`, `<ws>`: a character and its enclosing marks.
fn with_marks(c: Class) -> Re {
    Re::Seq(vec![class(c), star(class(enclosing))])
}

fn word() -> Re {
    let letters = || plus(|| with_marks(letter));
    Re::Seq(vec![
        letters(),
        star(Re::Seq(vec![class(mid_word), letters()])),
        opt(class(danda)),
    ])
}

fn number() -> Re {
    let digits = || plus(|| with_marks(digit));
    Re::Seq(vec![
        digits(),
        star(Re::Seq(vec![class(mid_num), digits()])),
    ])
}

/// `(<number><word>)*{<number>{<post-num>}}`, the shared tail of rules 1 and 2.
fn numbers_and_words() -> Re {
    Re::Seq(vec![
        star(Re::Seq(vec![number(), word()])),
        opt(Re::Seq(vec![number(), opt(class(post_num))])),
    ])
}

fn rules() -> Re {
    Re::Alt(vec![
        Re::Seq(vec![opt(word()), numbers_and_words()]),
        Re::Seq(vec![class(pre_num), numbers_and_words()]),
        Re::Seq(vec![
            star(with_marks(white_space)),
            opt(class(carriage_return)),
            opt(class(line_separator)),
        ]),
        star(class(katakana_run)),
        star(class(hiragana_run)),
        star(class(kanji)),
        Re::Seq(vec![class(base), plus(|| class(enclosing))]),
        class(any),
    ])
}

/// A Thompson automaton: `Char` reads one character of its class, `Split` and `Jump` are empty
/// moves.
enum State {
    Char(Class, usize),
    Split(usize, usize),
    Jump(usize),
    Match,
}

struct Nfa {
    states: Vec<State>,
    start: usize,
}

impl Nfa {
    fn new(re: &Re) -> Nfa {
        let mut states = vec![State::Match];
        let start = Self::compile(re, 0, &mut states);
        Nfa { states, start }
    }

    /// Compiles `re` to continue at `next`; returns its entry state.
    fn compile(re: &Re, next: usize, states: &mut Vec<State>) -> usize {
        match re {
            Re::Class(c) => {
                states.push(State::Char(*c, next));
                states.len() - 1
            }
            Re::Seq(parts) if parts.is_empty() => {
                states.push(State::Jump(next));
                states.len() - 1
            }
            Re::Seq(parts) => parts
                .iter()
                .rev()
                .fold(next, |entry, part| Self::compile(part, entry, states)),
            Re::Alt(options) => {
                let mut entry = next;
                for (k, option) in options.iter().enumerate().rev() {
                    let first = Self::compile(option, next, states);
                    entry = if k == options.len() - 1 {
                        first
                    } else {
                        states.push(State::Split(first, entry));
                        states.len() - 1
                    };
                }
                entry
            }
            Re::Star(inner) => {
                // The loop state comes first so the body can return to it.
                let looping = states.len();
                states.push(State::Jump(next));
                let body = Self::compile(inner, looping, states);
                states[looping] = State::Split(body, next);
                looping
            }
        }
    }

    fn add(&self, state: usize, set: &mut Vec<usize>, seen: &mut [bool]) {
        if seen[state] {
            return;
        }
        seen[state] = true;
        match self.states[state] {
            State::Split(a, b) => {
                self.add(a, set, seen);
                self.add(b, set, seen);
            }
            State::Jump(a) => self.add(a, set, seen),
            State::Char(..) | State::Match => set.push(state),
        }
    }
}

fn is_high(unit: u16) -> bool {
    (0xD800..0xDC00).contains(&unit)
}

fn is_low(unit: u16) -> bool {
    (0xDC00..0xE000).contains(&unit)
}

fn pair(high: u16, low: u16) -> u32 {
    0x10000 + ((u32::from(high) - 0xD800) << 10) + (u32::from(low) - 0xDC00)
}

/// A string as the iterator reads it: UTF-16 units.
struct Text {
    units: Vec<u16>,
    nfa: Nfa,
}

impl Text {
    fn new(s: &str) -> Text {
        Text {
            units: s.encode_utf16().collect(),
            nfa: Nfa::new(&rules()),
        }
    }

    fn len(&self) -> usize {
        self.units.len()
    }

    /// `getCurrent` at `at` and its width: a surrogate pair is one character when `at` is its
    /// high half.
    fn char_at(&self, at: usize) -> (u32, usize) {
        let unit = self.units[at];
        match self.units.get(at + 1) {
            Some(&low) if is_high(unit) && is_low(low) => (pair(unit, low), 2),
            _ => (u32::from(unit), 1),
        }
    }

    /// `codePointBefore(at)` and its width.
    fn char_before(&self, at: usize) -> (u32, usize) {
        let unit = self.units[at - 1];
        if at >= 2 && is_low(unit) && is_high(self.units[at - 2]) {
            (pair(self.units[at - 2], unit), 2)
        } else {
            (u32::from(unit), 1)
        }
    }

    /// Whether `at` is the low half of a surrogate pair.
    fn inside_pair(&self, at: usize) -> bool {
        at > 0 && at < self.len() && is_low(self.units[at]) && is_high(self.units[at - 1])
    }

    /// `handleNext` from `from` (`None` at the end): the end of the longest match.
    fn handle_next(&self, from: usize) -> Option<usize> {
        if from >= self.len() {
            return None;
        }
        let nfa = &self.nfa;
        let mut seen = vec![false; nfa.states.len()];
        let mut current = Vec::new();
        nfa.add(nfa.start, &mut current, &mut seen);
        // At least one character; the start state accepts, so leading IGNOREs join the match.
        let mut result = from + self.char_at(from).1;
        let mut at = from;
        while at < self.len() {
            let (cp, width) = self.char_at(at);
            let c = category(cp);
            if c != IGNORE {
                seen.iter_mut().for_each(|s| *s = false);
                let mut next = Vec::new();
                for &state in &current {
                    if let State::Char(test, to) = nfa.states[state] {
                        if test(c) {
                            nfa.add(to, &mut next, &mut seen);
                        }
                    }
                }
                if next.is_empty() {
                    break;
                }
                current = next;
            }
            if current
                .iter()
                .any(|&s| matches!(nfa.states[s], State::Match))
            {
                result = at + width;
            }
            at += width;
        }
        Some(result)
    }
}

/// One `RuleBasedBreakIterator` over a text, with its cached last answer.
struct WordIterator<'t> {
    text: &'t Text,
    /// The real boundaries (from the start of the text), ascending.
    boundaries: Vec<usize>,
    cached: Option<usize>,
}

impl<'t> WordIterator<'t> {
    fn new(text: &'t Text) -> WordIterator<'t> {
        let mut boundaries = vec![0];
        let mut at = 0;
        while let Some(next) = text.handle_next(at) {
            boundaries.push(next);
            at = next;
        }
        WordIterator {
            text,
            boundaries,
            cached: None,
        }
    }

    /// `handlePrevious` from `at`.
    fn handle_previous(&self, at: usize) -> usize {
        if self.text.inside_pair(at) {
            // The two halves stop the backward table; the adjustment then steps over the pair
            // (when the text goes on after it) or onto it.
            if at == 1 {
                0
            } else if at + 1 < self.text.len() {
                at + 1
            } else {
                at - 1
            }
        } else {
            // A real boundary at or before `at`; any one gives `following` the same answer.
            let k = self.boundaries.partition_point(|&b| b <= at);
            self.boundaries[k.saturating_sub(1)]
        }
    }

    /// `following(offset)`.
    fn following(&mut self, offset: usize) -> Option<usize> {
        if offset == 0 {
            self.cached = self.text.handle_next(0);
            return self.cached;
        }
        let mut result = match self.cached {
            Some(c) if c < offset => Some(c),
            _ => Some(self.handle_previous(offset)),
        };
        while let Some(r) = result {
            if r > offset {
                break;
            }
            result = self.text.handle_next(r);
        }
        self.cached = result;
        result
    }

    /// `isBoundary(offset)`.
    fn is_boundary(&mut self, offset: usize) -> bool {
        offset == 0 || self.following(offset - 1) == Some(offset)
    }
}

/// `ConditionalSpecialCasing.isFinalCased(src, index, Locale.ROOT)` for the capital sigma at
/// UTF-16 offset `index` of `s`.
pub(crate) fn is_final_cased(s: &str, index: usize) -> bool {
    let text = Text::new(s);
    if index >= text.len() {
        return false;
    }
    let mut words = WordIterator::new(&text);
    let mut i = index;
    while !words.is_boundary(i) {
        let (ch, width) = text.char_before(i);
        if is_cased(ch) {
            let mut j = index + text.char_at(index).1;
            while j < text.len() && !words.is_boundary(j) {
                let (ch, width) = text.char_at(j);
                if is_cased(ch) {
                    return false;
                }
                j += width;
            }
            return true;
        }
        i -= width;
    }
    false
}
