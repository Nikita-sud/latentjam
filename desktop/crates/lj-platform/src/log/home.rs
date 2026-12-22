// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The user's home folder in the log is written as `~`: its name is mostly the user's own, and
//! people attach the log to public reports. Everything that goes into the log's file passes
//! through here ([`super::LogFile`], [`super::Capped`]), whoever wrote it.
//!
//! What is looked for is the folder's whole path, in the forms a program prints one:
//!
//! - as it is, with any number of separators in a row (a doubled `\` of Rust's `{:?}` and of JSON);
//!   on Windows `\` and `/` mixed, in any letter case, and with `\\?\` before it;
//! - in a URL, with `%20` and the like;
//! - with the `\u{301}` and `\xff` of Rust's `{:?}`;
//! - on macOS also after `/private` and `/System/Volumes/Data` (two more names of the same
//!   folders), and in any letter case, as its disks compare names.
//!
//! A longer name that begins like it (`/Users/anna` for `/Users/ann`) is another folder and stays,
//! and so does the name anywhere else (`/Volumes/ann's disk`, `/Volumes/Copy/Users/ann`).
//!
//! The rules are a function of the home and the [`System`], so each system's are tested on all.

use std::borrow::Cow;
use std::sync::Arc;

#[cfg(test)]
mod tests;

/// Whose rules for paths hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum System {
    Mac,
    Linux,
    Windows,
}

impl System {
    pub(crate) const HERE: System = if cfg!(windows) {
        System::Windows
    } else if cfg!(target_os = "macos") {
        System::Mac
    } else {
        System::Linux
    };

    fn is_separator(self, unit: u32) -> bool {
        unit == '/' as u32 || (self == System::Windows && unit == '\\' as u32)
    }

    /// `unit` as it is compared.
    fn folded(self, unit: u32) -> u32 {
        if self == System::Linux {
            return unit;
        }
        char::from_u32(unit)
            .and_then(|c| c.to_lowercase().next())
            .map_or(unit, u32::from)
    }
}

/// Fewer characters than this below the root is no home of a person (`/`, `C:\`, `/ab`), and would
/// be found where it is not meant.
const SHORTEST: usize = 3;

/// The most separators in a row that are taken for one.
const MOST_SEPARATORS: usize = 8;

/// How far back is looked for what a path is attached to.
const LOOK_BACK: usize = 256;

/// A byte that is not UTF-8 is the character `NOT_TEXT + byte`.
const NOT_TEXT: u32 = 0x11_0000;

/// A piece of a home's path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Token {
    /// The `/` a path begins with: the last of a row (`file:///Users/ann`).
    Root,
    /// The `\\` a network path begins with: the whole row.
    Network,
    Separator,
    /// A character, folded.
    Char(u32),
}

/// How the text spells characters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reading {
    Plain,
    /// `%20`.
    Url,
    /// `\\`, `\"`, `\xff`, `\u{301}`.
    Escaped,
}

/// Whether the home is at a place of the text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Found {
    No,
    /// The text ends before it is known; with the home's length when only what follows it is not.
    Open(Option<usize>),
    /// Its length.
    Yes(usize),
}

fn hex(byte: Option<&u8>) -> Option<u32> {
    byte.and_then(|b| char::from(*b).to_digit(16))
}

/// The next byte the text means, how many of its bytes spell it, and whether that is an escape.
/// `None`: the text ends within it.
fn next_byte(reading: Reading, s: &[u8]) -> Option<(u8, usize, bool)> {
    let first = *s.first()?;
    // Two hexadecimal digits from `at` on: `None` when the text ends there, 0 when they are not.
    let digits = |at: usize| -> Option<Option<u8>> {
        let Some(high) = hex(Some(s.get(at)?)) else {
            return Some(None);
        };
        let low = hex(Some(s.get(at + 1)?));
        Some(low.map(|low| (high * 16 + low) as u8))
    };
    match (reading, first) {
        (Reading::Url, b'%') => {
            if let Some(byte) = digits(1)? {
                return Some((byte, 3, true));
            }
        }
        (Reading::Escaped, b'\\') => match *s.get(1)? {
            b'x' => {
                if let Some(byte) = digits(2)? {
                    return Some((byte, 4, true));
                }
            }
            c @ (b'\\' | b'"' | b'\'') => return Some((c, 2, true)),
            _ => {}
        },
        _ => {}
    }
    Some((first, 1, false))
}

/// `\u{301}` at the start of `s`. `None`: the text ends within it; `Some(None)`: something else.
fn unicode_escape(s: &[u8]) -> Option<Option<(u32, usize)>> {
    for (at, wanted) in b"\\u{".iter().enumerate() {
        if s.get(at)? != wanted {
            return Some(None);
        }
    }
    let mut value = 0;
    for at in 3..10 {
        let byte = s.get(at)?;
        if *byte == b'}' && at > 3 {
            return Some(Some((value, at + 1)));
        }
        let Some(digit) = hex(Some(byte)) else {
            return Some(None);
        };
        value = value * 16 + digit;
    }
    Some(None)
}

/// The next character, how many bytes spell it, and whether that is an escape. `None`: the text
/// ends within it.
fn next_char(reading: Reading, s: &[u8]) -> Option<(u32, usize, bool)> {
    if reading == Reading::Escaped {
        if let Some((value, length)) = unicode_escape(s)? {
            return Some((value, length, true));
        }
    }
    let (first, mut length, escape) = next_byte(reading, s)?;
    let not_text = Some((NOT_TEXT + u32::from(first), length, escape));
    let width = match first {
        0..=0x7f => return Some((u32::from(first), length, escape)),
        0xc2..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf4 => 4,
        _ => return not_text,
    };
    let mut bytes = [first, 0, 0, 0];
    for place in bytes.iter_mut().take(width).skip(1) {
        let (byte, more, _) = next_byte(reading, s.get(length..)?)?;
        if byte & 0xc0 != 0x80 {
            return not_text;
        }
        *place = byte;
        length += more;
    }
    let text = bytes.get(..width).and_then(|b| std::str::from_utf8(b).ok());
    match text.and_then(|t| t.chars().next()) {
        Some(c) => Some((u32::from(c), length, escape)),
        None => not_text,
    }
}

/// Whether a name goes on with this character.
fn in_a_name(unit: u32) -> bool {
    match char::from_u32(unit) {
        Some(c) if c.is_ascii() => c.is_ascii_alphanumeric() || "_-+~$@%".contains(c),
        // Dashes, quotes, dots and the like of a sentence.
        Some(c) => {
            !(c.is_whitespace()
                || c.is_control()
                || matches!(c, '\u{b7}' | '\u{ab}' | '\u{bb}' | '\u{2010}'..='\u{205e}'))
        }
        None => true,
    }
}

/// A home folder, as it is looked for.
#[derive(Debug)]
pub(crate) struct Home {
    system: System,
    spellings: Vec<Vec<Token>>,
}

impl Home {
    /// Of the user this process runs as.
    pub(crate) fn of_this_user() -> Home {
        let mut homes = Vec::new();
        if let Some(home) = std::env::home_dir().filter(|h| h.is_absolute()) {
            // Where it is a link, the folder it leads to is printed too.
            homes.extend(std::fs::canonicalize(&home).ok());
            homes.push(home);
        }
        let mut spelled = Vec::new();
        for home in &homes {
            super::os::spellings(home, &mut spelled);
        }
        Home::new(&spelled, System::HERE)
    }

    /// `homes`: the paths of the one folder. One that is no home of a person (see [`SHORTEST`]) is
    /// left out.
    pub(crate) fn new<H: AsRef<[u8]>>(homes: &[H], system: System) -> Home {
        let mut spellings: Vec<Vec<Token>> = Vec::new();
        let mut add = |tokens: Vec<Token>| {
            if !spellings.contains(&tokens) {
                spellings.push(tokens);
            }
        };
        for home in homes {
            let home = home.as_ref();
            // As `Path::display` writes a name that is not text.
            for home in [Cow::Borrowed(home), lossy(home)] {
                let Some(tokens) = tokens(&home, system) else {
                    continue;
                };
                for before in ["/private", "/System/Volumes/Data"] {
                    if system != System::Mac {
                        break;
                    }
                    let mut longer = before.as_bytes().to_vec();
                    longer.extend_from_slice(&home);
                    if let Some(t) = self::tokens(&longer, system) {
                        add(t);
                    }
                    if let Some(t) = home
                        .strip_prefix(before.as_bytes())
                        .and_then(|h| self::tokens(h, system))
                    {
                        add(t);
                    }
                }
                if system == System::Windows {
                    let (server, rest) = match tokens.split_first() {
                        Some((Token::Network, rest)) => ("UNC\\", rest),
                        _ => ("", tokens.as_slice()),
                    };
                    for sign in ["?\\", ".\\"] {
                        let mut long = vec![Token::Network];
                        for c in sign.chars().chain(server.chars()) {
                            long.push(match c {
                                '\\' => Token::Separator,
                                c => Token::Char(system.folded(c.into())),
                            });
                        }
                        long.extend_from_slice(rest);
                        add(long);
                    }
                }
                add(tokens);
            }
        }
        Home { system, spellings }
    }

    /// `text` whole, with the home as `~`; as it is, without a copy, where the home is not in it.
    pub(crate) fn mask<'a>(&self, text: &'a [u8]) -> Cow<'a, [u8]> {
        let mut out = Vec::new();
        let (taken, _) = self.mask_into(&[], text, true, &mut out);
        if taken == 0 {
            return Cow::Borrowed(text);
        }
        out.extend_from_slice(text.get(taken..).unwrap_or_default());
        Cow::Owned(out)
    }

    /// Writes `text` with the home as `~` to `out`, up to the end of the last one in it, and gives
    /// back where that is (0, and nothing written: there is none), and where the text ends for now:
    /// from there on it may be the home, cut by the text's end (never when `end` says that nothing
    /// follows). `before`: the text before.
    fn mask_into(
        &self,
        before: &[u8],
        text: &[u8],
        end: bool,
        out: &mut Vec<u8>,
    ) -> (usize, usize) {
        let mut taken = 0;
        if self.spellings.is_empty() {
            return (taken, text.len());
        }
        let (url, escaped) = (text.contains(&b'%'), text.contains(&b'\\'));
        let mut at = 0;
        while let Some(byte) = text.get(at) {
            let found = if self.may_begin_with(*byte) {
                self.at(before, text, at, url, escaped)
            } else {
                Found::No
            };
            let length = match found {
                Found::Yes(length) => length,
                Found::Open(Some(length)) if end => length,
                Found::Open(_) if !end => return (taken, at),
                _ => {
                    at += 1;
                    continue;
                }
            };
            out.extend_from_slice(text.get(taken..at).unwrap_or_default());
            out.push(b'~');
            at += length;
            taken = at;
        }
        (taken, text.len())
    }

    fn may_begin_with(&self, byte: u8) -> bool {
        byte == b'%'
            || self.system.is_separator(byte.into())
            || (self.system == System::Windows && byte.is_ascii_alphabetic())
    }

    /// Whether the home is at `text[at..]`.
    fn at(&self, before: &[u8], text: &[u8], at: usize, url: bool, escaped: bool) -> Found {
        let Some((ahead, rest)) = text.split_at_checked(at) else {
            return Found::No;
        };
        let readings = [
            (Reading::Plain, true),
            (Reading::Url, url),
            (Reading::Escaped, escaped),
        ];
        let mut best = Found::No;
        for tokens in &self.spellings {
            for (reading, _) in readings.iter().filter(|r| r.1) {
                let found = self.spelled(tokens, *reading, rest);
                best = match (best, found) {
                    (Found::Yes(a), Found::Yes(b)) => Found::Yes(a.max(b)),
                    (Found::Yes(a), _) | (_, Found::Yes(a)) => Found::Yes(a),
                    (Found::Open(a), Found::Open(b)) => Found::Open(a.max(b)),
                    (Found::Open(a), _) | (_, Found::Open(a)) => Found::Open(a),
                    _ => Found::No,
                };
            }
        }
        if best != Found::No && self.attached(ahead.iter().rev().chain(before.iter().rev())) {
            return Found::No;
        }
        best
    }

    /// Whether a path that begins here is the rest of a longer one (`/Volumes/Copy/Users/ann`, at
    /// `/Users`), by the bytes before it, the nearest first.
    fn attached<'a>(&self, before: impl Iterator<Item = &'a u8>) -> bool {
        let mut before = before.take(LOOK_BACK).copied().peekable();
        if self.system == System::Windows {
            // A drive begins a path wherever it stands; a network path begins where its row of
            // separators does, and a drive after `\\?\` is found with that.
            return false;
        }
        while before.next_if_eq(&b'/').is_some() {}
        let mut name = false;
        while before
            .next_if(|b| b.is_ascii_alphanumeric() || b"._-+~$@%".contains(b) || *b >= 0x80)
            .is_some()
        {
            name = true;
        }
        // The host of a URL (`file://localhost/Users/ann`) is no folder.
        name && before.next() == Some(b'/')
            && !(before.next() == Some(b'/') && before.next() == Some(b':'))
    }

    /// Whether `s` begins with the home, spelled as `tokens` say and read as `reading` says.
    fn spelled(&self, tokens: &[Token], reading: Reading, s: &[u8]) -> Found {
        let mut at = 0;
        for token in tokens {
            let next = |at: usize| next_char(reading, s.get(at..).unwrap_or_default());
            match token {
                Token::Char(wanted) => match next(at) {
                    None => return Found::Open(None),
                    Some((unit, length, _)) if self.system.folded(unit) == *wanted => at += length,
                    Some(_) => return Found::No,
                },
                Token::Root | Token::Network | Token::Separator => {
                    let (least, most) = match token {
                        Token::Root => (1, 1),
                        Token::Network => (2, MOST_SEPARATORS),
                        _ => (1, MOST_SEPARATORS),
                    };
                    let mut row = 0;
                    loop {
                        match next(at) {
                            None => return Found::Open(None),
                            Some((unit, length, _)) if self.system.is_separator(unit) => {
                                row += 1;
                                at += length;
                            }
                            Some(_) => break,
                        }
                        if row > most {
                            return Found::No;
                        }
                    }
                    if row < least {
                        return Found::No;
                    }
                }
            }
        }
        match self.ends(reading, s.get(at..).unwrap_or_default()) {
            None => Found::Open(Some(at)),
            Some(true) => Found::Yes(at),
            Some(false) => Found::No,
        }
    }

    /// Whether a folder's name ends before `s`. `None`: `s` ends before it is known.
    fn ends(&self, reading: Reading, s: &[u8]) -> Option<bool> {
        let (unit, length, escape) = next_char(reading, s)?;
        if unit == '\\' as u32 && !escape && unicode_escape(s)?.is_some() {
            // `/Users/jose\u{301}`: another name, printed with `{:?}`.
            return Some(false);
        }
        if self.system.is_separator(unit) {
            return Some(true);
        }
        if escape && reading == Reading::Url {
            // A URL spells what is no part of a name as it is.
            return Some(false);
        }
        if unit == '.' as u32 {
            // The end of a sentence, or `ann.old`.
            let (after, _, _) = next_char(reading, s.get(length..)?)?;
            return Some(!in_a_name(after));
        }
        Some(!in_a_name(unit))
    }
}

fn lossy(bytes: &[u8]) -> Cow<'_, [u8]> {
    match String::from_utf8_lossy(bytes) {
        Cow::Borrowed(s) => Cow::Borrowed(s.as_bytes()),
        Cow::Owned(s) => Cow::Owned(s.into_bytes()),
    }
}

/// A home's path in pieces; `None`: no path from a root, or too short to be looked for.
fn tokens(home: &[u8], system: System) -> Option<Vec<Token>> {
    let mut units = Vec::new();
    let mut rest = home;
    while let Some(first) = rest.first() {
        let (unit, length, _) =
            next_char(Reading::Plain, rest).unwrap_or((NOT_TEXT + u32::from(*first), 1, false));
        units.push(unit);
        rest = rest.get(length..).unwrap_or_default();
    }
    let separator = |u: &u32| system.is_separator(*u);
    while units.last().is_some_and(separator) {
        units.pop();
    }
    let mut out = Vec::new();
    let leading = units.iter().take_while(|u| separator(u)).count();
    let mut below = units.split_off(leading);
    if system != System::Windows {
        if leading == 0 {
            return None;
        }
        out.push(Token::Root);
    } else {
        if leading >= 2 {
            let is =
                |at: usize, c: char| below.get(at).map(|u| system.folded(*u)) == Some(c.into());
            let long = is(0, '?') && below.get(1).is_some_and(separator);
            let server =
                is(2, 'u') && is(3, 'n') && is(4, 'c') && below.get(5).is_some_and(separator);
            if long && server {
                below.drain(..6);
            } else if long {
                below.drain(..2);
            }
            if server || !long {
                out.push(Token::Network);
            }
        }
        if out.is_empty() {
            let drive = below.first().and_then(|u| char::from_u32(*u));
            let rooted = below.get(1) == Some(&':'.into()) && below.get(2).is_some_and(separator);
            if !rooted || !drive.is_some_and(|c| c.is_ascii_alphabetic()) {
                return None;
            }
            let root = below.drain(..3).take(2);
            out.extend(root.map(|u| Token::Char(system.folded(u))));
            out.push(Token::Separator);
        }
    }
    if below.iter().filter(|u| !separator(u)).count() < SHORTEST {
        return None;
    }
    for unit in below {
        if !separator(&unit) {
            out.push(Token::Char(system.folded(unit)));
        } else if out.last() != Some(&Token::Separator) {
            out.push(Token::Separator);
        }
    }
    Some(out)
}

/// Text that comes in pieces, with the home as `~`: one cut in two by the pieces is found too.
pub(crate) struct Masking {
    home: Arc<Home>,
    /// The last of the text that went through (up to [`LOOK_BACK`]).
    before: Vec<u8>,
    /// The end of the text so far, where it may be the beginning of the home.
    held: Vec<u8>,
    out: Vec<u8>,
}

impl Masking {
    pub(crate) fn new(home: Arc<Home>) -> Masking {
        Masking {
            home,
            before: Vec::with_capacity(LOOK_BACK),
            held: Vec::new(),
            out: Vec::new(),
        }
    }

    /// What can be written now that `bytes` came: they themselves, not copied, when neither the
    /// home nor its beginning is in them. What may be its beginning (never more than the home is
    /// long) waits for the next bytes, or for [`end`](Self::end).
    pub(crate) fn next<'a>(&'a mut self, bytes: &'a [u8]) -> &'a [u8] {
        self.out.clear();
        if self.held.is_empty() {
            let (taken, until) = self
                .home
                .mask_into(&self.before, bytes, false, &mut self.out);
            let (now, later) = bytes.split_at(until);
            self.held.extend_from_slice(later);
            remember(&mut self.before, now);
            if taken == 0 {
                return now;
            }
            self.out.extend_from_slice(&now[taken..]);
        } else {
            self.held.extend_from_slice(bytes);
            let (taken, until) =
                self.home
                    .mask_into(&self.before, &self.held, false, &mut self.out);
            self.out.extend_from_slice(&self.held[taken..until]);
            remember(&mut self.before, &self.held[..until]);
            self.held.drain(..until);
        }
        &self.out
    }

    /// What still waited, when nothing follows it.
    pub(crate) fn end(&mut self) -> &[u8] {
        self.out.clear();
        let (taken, until) = self
            .home
            .mask_into(&self.before, &self.held, true, &mut self.out);
        self.out.extend_from_slice(&self.held[taken..until]);
        self.held.clear();
        &self.out
    }
}

/// Keeps the last [`LOOK_BACK`] bytes of `before` and `text` in `before`.
fn remember(before: &mut Vec<u8>, text: &[u8]) {
    let text = &text[text.len().saturating_sub(LOOK_BACK)..];
    let over = (before.len() + text.len()).saturating_sub(LOOK_BACK);
    before.drain(..over);
    before.extend_from_slice(text);
}
