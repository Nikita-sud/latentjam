// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The window's language: the phone's translations (and the desktop's own) compiled into
//! `table.rs` by `desktop/tools/i18n_strings.py`, looked up by index, formatted with the phone's
//! positional placeholders (`%1$s`, `%1$d`) and CLDR plural rules.
//!
//! A text is looked up each time a view is built, so a new language shows on the next frame.
//! Sorting and the library's keys never pass through here: they stay the same in every language,
//! as the phone's do.

use std::borrow::Cow;
use std::fmt::{Display, Write as _};
use std::sync::atomic::AtomicU8;
#[cfg(not(test))]
use std::sync::atomic::Ordering;

mod table;
pub use table::{text, tmpl};

/// The languages the phone speaks, in the table's order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Lang {
    En,
    Ar,
    De,
    Es,
    Fr,
    He,
    Hi,
    Id,
    It,
    Ja,
    Ko,
    Pl,
    PtPt,
    PtBr,
    Ro,
    Ru,
    Tr,
    Uk,
    Zh,
}

impl Lang {
    pub const ALL: [Lang; 19] = [
        Lang::En,
        Lang::Ar,
        Lang::De,
        Lang::Es,
        Lang::Fr,
        Lang::He,
        Lang::Hi,
        Lang::Id,
        Lang::It,
        Lang::Ja,
        Lang::Ko,
        Lang::Pl,
        Lang::PtPt,
        Lang::PtBr,
        Lang::Ro,
        Lang::Ru,
        Lang::Tr,
        Lang::Uk,
        Lang::Zh,
    ];

    /// Its BCP 47 tag, which Settings keeps.
    pub fn code(self) -> &'static str {
        table::CODES[self as usize]
    }

    pub fn from_code(code: &str) -> Option<Lang> {
        Lang::ALL.into_iter().find(|l| l.code() == code)
    }

    /// Its name in itself, for the language choice.
    pub fn native_name(self) -> &'static str {
        match self {
            Lang::En => "English",
            Lang::Ar => "العربية",
            Lang::De => "Deutsch",
            Lang::Es => "Español",
            Lang::Fr => "Français",
            Lang::He => "עברית",
            Lang::Hi => "हिन्दी",
            Lang::Id => "Bahasa Indonesia",
            Lang::It => "Italiano",
            Lang::Ja => "日本語",
            Lang::Ko => "한국어",
            Lang::Pl => "Polski",
            Lang::PtPt => "Português (Portugal)",
            Lang::PtBr => "Português (Brasil)",
            Lang::Ro => "Română",
            Lang::Ru => "Русский",
            Lang::Tr => "Türkçe",
            Lang::Uk => "Українська",
            Lang::Zh => "简体中文",
        }
    }

    /// Written right to left: the window is laid out mirrored (`ui::widgets::mirror`).
    pub fn right_to_left(self) -> bool {
        matches!(self, Lang::Ar | Lang::He)
    }

    #[cfg_attr(test, allow(dead_code))]
    fn from_index(i: u8) -> Lang {
        Lang::ALL.get(usize::from(i)).copied().unwrap_or(Lang::En)
    }
}

static CURRENT: AtomicU8 = AtomicU8::new(Lang::En as u8);

#[cfg(test)]
thread_local! {
    /// Tests run side by side, each on its own thread: each speaks its own language.
    static HERE: std::cell::Cell<Lang> = const { std::cell::Cell::new(Lang::En) };
    /// The pseudo-locale (tests only): every text longer, to find what does not fit.
    static PSEUDO: std::cell::RefCell<Option<std::collections::HashMap<usize, &'static str>>> =
        const { std::cell::RefCell::new(None) };
}

/// Turns the pseudo-locale on or off on this thread: every text in the window's language made
/// longer by half, its placeholders kept, so a layout that cuts or overflows shows.
#[cfg(test)]
pub(crate) fn set_pseudo(on: bool) {
    PSEUDO.with(|p| *p.borrow_mut() = on.then(Default::default));
}

/// `t` made at least 40 % longer: "⟦Play·····⟧".
#[cfg(test)]
pub(crate) fn pseudo(t: &str) -> String {
    if t.is_empty() {
        return String::new();
    }
    let n = t.chars().count();
    let pad = (n / 2).max(2);
    format!("\u{27e6}{t}{}\u{27e7}", "\u{b7}".repeat(pad))
}

/// The window's language now.
#[inline]
pub fn lang() -> Lang {
    #[cfg(test)]
    {
        let _ = &CURRENT;
        HERE.with(std::cell::Cell::get)
    }
    #[cfg(not(test))]
    {
        Lang::from_index(CURRENT.load(Ordering::Relaxed))
    }
}

#[cfg(test)]
thread_local! {
    /// The direction instead of the language's own (tests only).
    static TURNED: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Lays the window out in this direction whatever its language, on this thread: the same words
/// both ways, to compare the two layouts box by box.
#[cfg(test)]
pub(crate) fn set_rtl(turned: Option<bool>) {
    TURNED.with(|t| t.set(turned));
}

/// The window reads right to left now.
#[inline]
pub fn rtl() -> bool {
    #[cfg(test)]
    if let Some(turned) = TURNED.with(std::cell::Cell::get) {
        return turned;
    }
    lang().right_to_left()
}

/// Speak `l` from the next view on (in a test: on this thread only).
pub fn set(l: Lang) {
    #[cfg(test)]
    {
        HERE.with(|h| h.set(l));
    }
    #[cfg(not(test))]
    {
        CURRENT.store(l as u8, Ordering::Relaxed);
    }
}

#[inline]
fn slice(l: Lang, i: usize) -> &'static str {
    let lang = l as usize;
    let o = &table::OFFSETS[lang];
    let t = &table::BLOB[lang][o[i] as usize..o[i + 1] as usize];
    #[cfg(test)]
    {
        let long = PSEUDO.with(|p| {
            p.borrow_mut().as_mut().map(|seen| {
                *seen
                    .entry(lang * table::COUNT + i)
                    .or_insert_with(|| Box::leak(pseudo(t).into_boxed_str()))
            })
        });
        if let Some(long) = long {
            return long;
        }
    }
    t
}

/// Text `i` of the table in the window's language.
#[inline]
fn get(i: usize) -> &'static str {
    slice(lang(), i)
}

/// Plural `p`'s form for `n` in the window's language ("other" where the language's form is not
/// written, as the phone does for the millions of French and Spanish).
fn plural(p: usize, n: u64) -> &'static str {
    let l = lang();
    let base = table::PLURAL_BASE + p * 6;
    let t = slice(l, base + category(l, n) as usize);
    if t.is_empty() {
        slice(l, base + Category::Other as usize)
    } else {
        t
    }
}

/// The CLDR plural categories, in the table's order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Category {
    Zero,
    One,
    Two,
    Few,
    Many,
    Other,
}

/// The category of the whole number `n` in `l`, by the CLDR plural rules (Unicode CLDR,
/// `supplemental/plurals.xml`, integers only: `v = 0`, `i = n`).
pub fn category(l: Lang, n: u64) -> Category {
    use Category::*;
    let (n10, n100) = (n % 10, n % 100);
    let million = n != 0 && n.is_multiple_of(1_000_000);
    match l {
        // one: i = 1 and v = 0
        Lang::En | Lang::De => {
            if n == 1 {
                One
            } else {
                Other
            }
        }
        // one: n = 1
        Lang::Tr => {
            if n == 1 {
                One
            } else {
                Other
            }
        }
        // one: n = 1; many: e = 0 and i != 0 and i % 1000000 = 0 and v = 0
        Lang::Es | Lang::It | Lang::PtPt => {
            if n == 1 {
                One
            } else if million {
                Many
            } else {
                Other
            }
        }
        // one: i = 0,1; many: as Spanish
        Lang::Fr | Lang::PtBr => {
            if n <= 1 {
                One
            } else if million {
                Many
            } else {
                Other
            }
        }
        // one: i = 0 or n = 1
        Lang::Hi => {
            if n <= 1 {
                One
            } else {
                Other
            }
        }
        Lang::Ar => match (n, n100) {
            (0, _) => Zero,
            (1, _) => One,
            (2, _) => Two,
            (_, 3..=10) => Few,
            (_, 11..=99) => Many,
            _ => Other,
        },
        // one: i = 1 and v = 0 or i = 0 and v != 0; two: i = 2 and v = 0
        Lang::He => match n {
            1 => One,
            2 => Two,
            _ => Other,
        },
        // one: i = 1 and v = 0; few: v = 0 and i % 10 = 2..4 and i % 100 != 12..14;
        // many: the other whole numbers
        Lang::Pl => {
            if n == 1 {
                One
            } else if (2..=4).contains(&n10) && !(12..=14).contains(&n100) {
                Few
            } else {
                Many
            }
        }
        // one: v = 0 and i % 10 = 1 and i % 100 != 11; few: v = 0 and i % 10 = 2..4 and
        // i % 100 != 12..14; many: the other whole numbers
        Lang::Ru | Lang::Uk => {
            if n10 == 1 && n100 != 11 {
                One
            } else if (2..=4).contains(&n10) && !(12..=14).contains(&n100) {
                Few
            } else {
                Many
            }
        }
        // one: i = 1 and v = 0; few: v != 0 or n = 0 or n != 1 and n % 100 = 1..19
        Lang::Ro => {
            if n == 1 {
                One
            } else if n == 0 || (1..=19).contains(&n100) {
                Few
            } else {
                Other
            }
        }
        Lang::Id | Lang::Ja | Lang::Ko | Lang::Zh => Other,
    }
}

/// `template` with its placeholders (`%1$s`, `%2$d`) filled from `args` (1 is the first). A `%`
/// that is not a placeholder stays as it is ("%4$d% untouched"), as on the phone. In a
/// right-to-left language each argument keeps its own direction ([`isolate`]).
pub fn fmt(template: &str, args: &[&dyn Display]) -> String {
    let mut out = String::with_capacity(template.len() + 16);
    let mut rest = template;
    while let Some(at) = rest.find('%') {
        out.push_str(&rest[..at]);
        let after = &rest[at + 1..];
        let digits = after.bytes().take_while(u8::is_ascii_digit).count();
        let tail = &after[digits..];
        let n = after[..digits].parse::<usize>().ok();
        match (n, tail.as_bytes()) {
            (Some(n), [b'$', b's' | b'd', ..]) if n >= 1 && n <= args.len() => {
                if rtl() {
                    out.push_str(&isolate(&args[n - 1].to_string()));
                } else {
                    let _ = write!(out, "{}", args[n - 1]);
                }
                rest = &tail[2..];
            }
            _ => {
                out.push('%');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Reads right to left from here on, whatever the first letter is (RIGHT-TO-LEFT MARK).
const RLM: char = '\u{200f}';
/// A piece of text in its own direction inside a line of another (FIRST STRONG ISOLATE and its
/// end).
pub const FSI: char = '\u{2068}';
pub const PDI: char = '\u{2069}';

/// `s` as a piece of a longer line. In a right-to-left language it is kept apart from the words
/// around it, so that "AC/DC (Live)", "\u{2212}3" or a path reads as it would alone (the phone's
/// `bidiWrap`); a plain number needs nothing.
pub fn isolate(s: &str) -> Cow<'_, str> {
    if !rtl() || s.chars().all(|c| c.is_numeric()) {
        Cow::Borrowed(s)
    } else {
        Cow::Owned(format!("{FSI}{s}{PDI}"))
    }
}

/// A line made of pieces in different directions, in the window's own direction: names and
/// numbers with `between` them ("Kino · 1986 · 12 tracks").
pub fn join<S: AsRef<str>>(pieces: &[S], between: &str) -> String {
    if !rtl() {
        let pieces: Vec<&str> = pieces.iter().map(AsRef::as_ref).collect();
        return pieces.join(between);
    }
    let pieces: Vec<Cow<'_, str>> = pieces.iter().map(|s| isolate(s.as_ref())).collect();
    format!("{RLM}{}", pieces.join(between))
}

/// [`join`] with the window's " · ".
pub fn dots<S: AsRef<str>>(pieces: &[S]) -> String {
    join(pieces, " \u{b7} ")
}

/// `s` starts with a letter written right to left (its first letter that has a direction), as
/// the bidirectional algorithm decides a paragraph's direction.
pub fn reads_rtl(s: &str) -> bool {
    s.chars()
        .find(|c| c.is_alphabetic())
        .is_some_and(written_rtl)
}

/// Some letter of `s` is written right to left.
pub fn has_rtl(s: &str) -> bool {
    s.chars().any(written_rtl)
}

fn written_rtl(c: char) -> bool {
    matches!(c as u32, 0x590..=0x8ff | 0xfb1d..=0xfdff | 0xfe70..=0xfeff)
}

/// Capitals as the window's language writes them (Turkish: i → İ).
pub fn upper(s: &str) -> String {
    if lang() == Lang::Tr {
        s.replace('i', "İ").replace('ı', "I").to_uppercase()
    } else {
        s.to_uppercase()
    }
}

/// How a language writes numbers (CLDR's latn numbers, Arabic's own digits).
struct Numbers {
    group: &'static str,
    /// Digits before the first separator is written (CLDR `minimumGroupingDigits`: 2 writes
    /// 5000 but 50 000).
    min_group: usize,
    /// Groups of two above the thousands (Hindi: 12,34,567).
    indian: bool,
    arabic_digits: bool,
    percent_before: &'static str,
    percent_after: &'static str,
}

fn numbers(l: Lang) -> Numbers {
    let n = |group, min_group, before, after| Numbers {
        group,
        min_group,
        indian: false,
        arabic_digits: false,
        percent_before: before,
        percent_after: after,
    };
    match l {
        Lang::En | Lang::Ja | Lang::Ko | Lang::Zh | Lang::He => n(",", 1, "", "%"),
        Lang::Hi => Numbers {
            indian: true,
            ..n(",", 1, "", "%")
        },
        Lang::Ar => Numbers {
            arabic_digits: true,
            ..n("\u{66c}", 1, "", "\u{66a}\u{61c}")
        },
        Lang::De | Lang::Ro => n(".", 1, "", "\u{a0}%"),
        Lang::Es => n(".", 2, "", "\u{a0}%"),
        Lang::Fr => n("\u{202f}", 1, "", "\u{202f}%"),
        Lang::It | Lang::Id | Lang::PtBr => n(".", 1, "", "%"),
        Lang::PtPt | Lang::Pl => n("\u{a0}", 2, "", "%"),
        Lang::Ru => n("\u{a0}", 1, "", "\u{a0}%"),
        Lang::Uk => n("\u{a0}", 1, "", "%"),
        Lang::Tr => n(".", 1, "%", ""),
    }
}

/// A count as the window's language writes it ("5,000", "5.000", "5 000"), as the phone's
/// Statistics do (`formatCount`).
pub fn count(n: u64) -> String {
    count_in(lang(), n)
}

fn count_in(l: Lang, n: u64) -> String {
    let f = numbers(l);
    let digits = n.to_string();
    let len = digits.len();
    let grouped = len >= 4 && len - 3 >= f.min_group;
    let mut out = String::with_capacity(len * 3);
    for (i, c) in digits.chars().enumerate() {
        let left = len - i;
        let cut = grouped
            && i > 0
            && if f.indian {
                left == 3 || (left > 3 && (left - 3).is_multiple_of(2))
            } else {
                left.is_multiple_of(3)
            };
        if cut {
            out.push_str(f.group);
        }
        if f.arabic_digits {
            out.push(char::from_u32(0x660 + (c as u32 - '0' as u32)).unwrap_or(c));
        } else {
            out.push(c);
        }
    }
    out
}

/// The sign between a number's whole part and its decimals in the window's language, as the
/// phone's `currentDecimalSeparator`.
pub fn decimal_separator() -> char {
    let code = lang().code();
    lj_duplicates::decimal_separator_for(code.split('-').next().unwrap_or(code))
}

/// A number written with a full stop ("3.5"), as the window's language writes it ("3,5").
pub fn decimal(figure: &str) -> String {
    figure.replace('.', decimal_separator().encode_utf8(&mut [0; 4]))
}

/// A whole percentage as the window's language writes it ("85%", "85 %", "%85"), as the phone's
/// `formatPercent`.
pub fn percent(v: i32) -> String {
    percent_in(lang(), v)
}

fn percent_in(l: Lang, v: i32) -> String {
    let f = numbers(l);
    let n = count_in(l, u64::from(v.unsigned_abs()));
    let sign = if v < 0 { "-" } else { "" };
    format!("{}{sign}{n}{}", f.percent_before, f.percent_after)
}

/// The language for the system's list of preferred languages (BCP 47 or POSIX tags, most
/// preferred first): the first one the window speaks, English when none.
///
/// The phone's folders decide the matches: `pt-BR` is Brazilian Portuguese and every other
/// Portuguese the European one (`values-pt`); Simplified Chinese for `zh`, `zh-Hans` and the
/// regions that write it (CN, SG, MY); Traditional Chinese (`zh-Hant`, TW, HK, MO) has no
/// translation and passes to the next language on the list; `iw` is Hebrew and `in` Indonesian.
pub fn resolve<S: AsRef<str>>(preferred: &[S]) -> Lang {
    preferred
        .iter()
        .find_map(|t| match_tag(t.as_ref()))
        .unwrap_or(Lang::En)
}

fn match_tag(tag: &str) -> Option<Lang> {
    // POSIX: "pt_BR.UTF-8@euro"; "C" and "POSIX" name no language.
    let tag = tag.split(['.', '@']).next()?.trim();
    if tag.is_empty() || tag == "C" || tag == "POSIX" {
        return None;
    }
    let parts: Vec<String> = tag
        .split(['-', '_'])
        .map(|p| p.to_ascii_lowercase())
        .collect();
    let lang = parts.first()?.as_str();
    let has = |s: &str| parts.iter().skip(1).any(|p| p == s);
    Some(match lang {
        "en" => Lang::En,
        "ar" => Lang::Ar,
        "de" => Lang::De,
        "es" => Lang::Es,
        "fr" => Lang::Fr,
        "he" | "iw" => Lang::He,
        "hi" => Lang::Hi,
        "id" | "in" => Lang::Id,
        "it" => Lang::It,
        "ja" => Lang::Ja,
        "ko" => Lang::Ko,
        "pl" => Lang::Pl,
        "pt" if has("br") => Lang::PtBr,
        "pt" => Lang::PtPt,
        "ro" | "mo" => Lang::Ro,
        "ru" => Lang::Ru,
        "tr" => Lang::Tr,
        "uk" => Lang::Uk,
        "zh" => {
            if has("hant") || has("tw") || has("hk") || has("mo") {
                if has("hans") {
                    Lang::Zh
                } else {
                    return None;
                }
            } else {
                Lang::Zh
            }
        }
        _ => return None,
    })
}

/// The language for a Settings value: "system" (or nothing) follows `system`, a tag picks one.
/// `LATENTJAM_LANG=<tag>` wins over both, for checks and pictures.
pub fn choose(setting: &str, system: &[String]) -> Lang {
    if let Some(l) = std::env::var("LATENTJAM_LANG")
        .ok()
        .and_then(|t| Lang::from_code(&t).or_else(|| match_tag(&t)))
    {
        return l;
    }
    Lang::from_code(setting).unwrap_or_else(|| resolve(system))
}

/// Every language's every text, for tests and the pseudo-locale.
#[cfg(test)]
pub(crate) fn all_texts(l: Lang) -> impl Iterator<Item = (&'static str, &'static str)> {
    table::KEYS.iter().flat_map(move |&(name, i, plural)| {
        let range: Vec<usize> = if plural {
            (0..6).map(|c| table::PLURAL_BASE + i * 6 + c).collect()
        } else {
            vec![i]
        };
        range.into_iter().map(move |j| (name, slice(l, j)))
    })
}

#[cfg(test)]
mod tests;
