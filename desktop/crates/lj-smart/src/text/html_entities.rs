// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `HtmlEntities.kt` (core/smart, `smart.text`): Python's `html.unescape` on what music
//! tags carry (numeric references with or without the semicolon, invalid code points to U+FFFD;
//! the HTML 4 / Latin-1 names and a few HTML5 ones, the legacy names also without the semicolon).
//! Used by the `as2` rules of [`super::artist_sets`], which are off in the shipped app.

/// The named entities and their text, sorted by name (`NAMED`, HtmlEntities.kt).
const NAMED: [(&str, char); 145] = [
    ("AElig", '\u{c6}'),
    ("AMP", '\u{26}'),
    ("Aacute", '\u{c1}'),
    ("Acirc", '\u{c2}'),
    ("Agrave", '\u{c0}'),
    ("Aring", '\u{c5}'),
    ("Atilde", '\u{c3}'),
    ("Auml", '\u{c4}'),
    ("COPY", '\u{a9}'),
    ("Ccedil", '\u{c7}'),
    ("Dagger", '\u{2021}'),
    ("ETH", '\u{d0}'),
    ("Eacute", '\u{c9}'),
    ("Ecirc", '\u{ca}'),
    ("Egrave", '\u{c8}'),
    ("Euml", '\u{cb}'),
    ("GT", '\u{3e}'),
    ("Iacute", '\u{cd}'),
    ("Icirc", '\u{ce}'),
    ("Igrave", '\u{cc}'),
    ("Iuml", '\u{cf}'),
    ("LT", '\u{3c}'),
    ("Ntilde", '\u{d1}'),
    ("OElig", '\u{152}'),
    ("Oacute", '\u{d3}'),
    ("Ocirc", '\u{d4}'),
    ("Ograve", '\u{d2}'),
    ("Oslash", '\u{d8}'),
    ("Otilde", '\u{d5}'),
    ("Ouml", '\u{d6}'),
    ("Prime", '\u{2033}'),
    ("QUOT", '\u{22}'),
    ("REG", '\u{ae}'),
    ("Scaron", '\u{160}'),
    ("THORN", '\u{de}'),
    ("Uacute", '\u{da}'),
    ("Ucirc", '\u{db}'),
    ("Ugrave", '\u{d9}'),
    ("Uuml", '\u{dc}'),
    ("Yacute", '\u{dd}'),
    ("Yuml", '\u{178}'),
    ("Zcaron", '\u{17d}'),
    ("aacute", '\u{e1}'),
    ("acirc", '\u{e2}'),
    ("acute", '\u{b4}'),
    ("aelig", '\u{e6}'),
    ("agrave", '\u{e0}'),
    ("amp", '\u{26}'),
    ("apos", '\u{27}'),
    ("aring", '\u{e5}'),
    ("atilde", '\u{e3}'),
    ("auml", '\u{e4}'),
    ("bdquo", '\u{201e}'),
    ("brvbar", '\u{a6}'),
    ("bull", '\u{2022}'),
    ("ccedil", '\u{e7}'),
    ("cedil", '\u{b8}'),
    ("cent", '\u{a2}'),
    ("circ", '\u{2c6}'),
    ("copy", '\u{a9}'),
    ("curren", '\u{a4}'),
    ("dagger", '\u{2020}'),
    ("deg", '\u{b0}'),
    ("divide", '\u{f7}'),
    ("eacute", '\u{e9}'),
    ("ecirc", '\u{ea}'),
    ("egrave", '\u{e8}'),
    ("emsp", '\u{2003}'),
    ("ensp", '\u{2002}'),
    ("eth", '\u{f0}'),
    ("euml", '\u{eb}'),
    ("euro", '\u{20ac}'),
    ("fnof", '\u{192}'),
    ("frac12", '\u{bd}'),
    ("frac14", '\u{bc}'),
    ("frac34", '\u{be}'),
    ("gt", '\u{3e}'),
    ("hellip", '\u{2026}'),
    ("iacute", '\u{ed}'),
    ("icirc", '\u{ee}'),
    ("iexcl", '\u{a1}'),
    ("igrave", '\u{ec}'),
    ("iquest", '\u{bf}'),
    ("iuml", '\u{ef}'),
    ("laquo", '\u{ab}'),
    ("larr", '\u{2190}'),
    ("ldquo", '\u{201c}'),
    ("lrm", '\u{200e}'),
    ("lsaquo", '\u{2039}'),
    ("lsquo", '\u{2018}'),
    ("lt", '\u{3c}'),
    ("macr", '\u{af}'),
    ("mdash", '\u{2014}'),
    ("micro", '\u{b5}'),
    ("middot", '\u{b7}'),
    ("nbsp", '\u{a0}'),
    ("ndash", '\u{2013}'),
    ("not", '\u{ac}'),
    ("ntilde", '\u{f1}'),
    ("oacute", '\u{f3}'),
    ("ocirc", '\u{f4}'),
    ("oelig", '\u{153}'),
    ("ograve", '\u{f2}'),
    ("ordf", '\u{aa}'),
    ("ordm", '\u{ba}'),
    ("oslash", '\u{f8}'),
    ("otilde", '\u{f5}'),
    ("ouml", '\u{f6}'),
    ("para", '\u{b6}'),
    ("permil", '\u{2030}'),
    ("plusmn", '\u{b1}'),
    ("pound", '\u{a3}'),
    ("prime", '\u{2032}'),
    ("quot", '\u{22}'),
    ("raquo", '\u{bb}'),
    ("rarr", '\u{2192}'),
    ("rdquo", '\u{201d}'),
    ("reg", '\u{ae}'),
    ("rlm", '\u{200f}'),
    ("rsaquo", '\u{203a}'),
    ("rsquo", '\u{2019}'),
    ("sbquo", '\u{201a}'),
    ("scaron", '\u{161}'),
    ("sect", '\u{a7}'),
    ("shy", '\u{ad}'),
    ("sup1", '\u{b9}'),
    ("sup2", '\u{b2}'),
    ("sup3", '\u{b3}'),
    ("szlig", '\u{df}'),
    ("thinsp", '\u{2009}'),
    ("thorn", '\u{fe}'),
    ("tilde", '\u{2dc}'),
    ("times", '\u{d7}'),
    ("trade", '\u{2122}'),
    ("uacute", '\u{fa}'),
    ("ucirc", '\u{fb}'),
    ("ugrave", '\u{f9}'),
    ("uml", '\u{a8}'),
    ("uuml", '\u{fc}'),
    ("yacute", '\u{fd}'),
    ("yen", '\u{a5}'),
    ("yuml", '\u{ff}'),
    ("zcaron", '\u{17e}'),
    ("zwj", '\u{200d}'),
    ("zwnj", '\u{200c}'),
];

/// Names Python also decodes without the trailing semicolon, sorted (`LEGACY`).
const LEGACY: [&str; 106] = [
    "AElig", "AMP", "Aacute", "Acirc", "Agrave", "Aring", "Atilde", "Auml", "COPY", "Ccedil",
    "ETH", "Eacute", "Ecirc", "Egrave", "Euml", "GT", "Iacute", "Icirc", "Igrave", "Iuml", "LT",
    "Ntilde", "Oacute", "Ocirc", "Ograve", "Oslash", "Otilde", "Ouml", "QUOT", "REG", "THORN",
    "Uacute", "Ucirc", "Ugrave", "Uuml", "Yacute", "aacute", "acirc", "acute", "aelig", "agrave",
    "amp", "aring", "atilde", "auml", "brvbar", "ccedil", "cedil", "cent", "copy", "curren", "deg",
    "divide", "eacute", "ecirc", "egrave", "eth", "euml", "frac12", "frac14", "frac34", "gt",
    "iacute", "icirc", "iexcl", "igrave", "iquest", "iuml", "laquo", "lt", "macr", "micro",
    "middot", "nbsp", "not", "ntilde", "oacute", "ocirc", "ograve", "ordf", "ordm", "oslash",
    "otilde", "ouml", "para", "plusmn", "pound", "quot", "raquo", "reg", "sect", "shy", "sup1",
    "sup2", "sup3", "szlig", "thorn", "times", "uacute", "ucirc", "ugrave", "uml", "uuml",
    "yacute", "yen", "yuml",
];

fn named(name: &str) -> Option<char> {
    NAMED
        .binary_search_by(|&(n, _)| n.cmp(name))
        .ok()
        .map(|i| NAMED[i].1)
}

fn legacy(name: &str) -> bool {
    LEGACY.binary_search(&name).is_ok()
}

/// One match of `&(#[0-9]+;?|#[xX][0-9a-fA-F]+;?|[A-Za-z][A-Za-z0-9]{0,31};?)` at `start` (an
/// `&`): the end of the match.
fn reference_at(chars: &[char], start: usize) -> Option<usize> {
    if chars.get(start) != Some(&'&') {
        return None;
    }
    let at = start + 1;
    let semicolon = |end: usize| {
        if chars.get(end) == Some(&';') {
            end + 1
        } else {
            end
        }
    };
    match chars.get(at) {
        Some('#') => {
            let digits = chars[at + 1..]
                .iter()
                .take_while(|c| c.is_ascii_digit())
                .count();
            if digits > 0 {
                return Some(semicolon(at + 1 + digits));
            }
            if matches!(chars.get(at + 1), Some('x' | 'X')) {
                let hex = chars[at + 2..]
                    .iter()
                    .take_while(|c| c.is_ascii_hexdigit())
                    .count();
                if hex > 0 {
                    return Some(semicolon(at + 2 + hex));
                }
            }
            None
        }
        Some(c) if c.is_ascii_alphabetic() => {
            let rest = chars[at + 1..]
                .iter()
                .take(31)
                .take_while(|c| c.is_ascii_alphanumeric())
                .count();
            Some(semicolon(at + 1 + rest))
        }
        _ => None,
    }
}

/// The text one reference stands for (the transform of `HtmlEntities.unescape`), `whole` being
/// the matched reference with its `&`.
fn replacement(whole: &str) -> String {
    let body = &whole[1..];
    if let Some(number) = body.strip_prefix('#') {
        let digits = number.trim_end_matches(';');
        let code = if let Some(hex) = digits.strip_prefix(['x', 'X']) {
            i64::from_str_radix(hex, 16).ok()
        } else {
            digits.parse::<i64>().ok()
        };
        let Some(code) = code else {
            return whole.to_string();
        };
        let cp = if (0xD800..=0xDFFF).contains(&code) || code > 0x10FFFF || code == 0 {
            0xFFFD
        } else {
            code as u32
        };
        return char::from_u32(cp).unwrap_or('\u{FFFD}').to_string();
    }
    let name = body.trim_end_matches(';');
    if body.ends_with(';') {
        if let Some(c) = named(name) {
            return c.to_string();
        }
    }
    // Without the semicolon Python decodes the longest legacy name that prefixes the run.
    for len in (2..=name.len().min(32)).rev() {
        let pre = &name[..len];
        if legacy(pre) {
            if let Some(c) = named(pre) {
                return format!("{c}{}", &body[len..]);
            }
        }
    }
    whole.to_string()
}

/// `HtmlEntities.unescape`.
pub fn unescape(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < chars.len() {
        if let Some(end) = reference_at(&chars, i) {
            let whole: String = chars[i..end].iter().collect();
            out.push_str(&replacement(&whole));
            i = end;
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numeric_references_decode_with_or_without_the_semicolon() {
        assert_eq!(unescape("Simon &#38; Garfunkel"), "Simon & Garfunkel");
        assert_eq!(unescape("a&#x26;b"), "a&b");
        // The hex digits run greedily: "26b" is one number.
        assert_eq!(unescape("a&#X26b"), "a\u{26B}");
        assert_eq!(unescape("a&#X26 b"), "a& b");
        assert_eq!(unescape("a&#38b"), "a&b");
        assert_eq!(
            unescape("&#0;&#xD800;&#x110000;"),
            "\u{FFFD}\u{FFFD}\u{FFFD}"
        );
        assert_eq!(unescape("&#128512;"), "\u{1F600}");
        assert_eq!(
            unescape("&#99999999999999999999;"),
            "&#99999999999999999999;"
        );
        assert_eq!(unescape("&#;&#x;"), "&#;&#x;");
    }

    #[test]
    fn named_references_and_legacy_prefixes() {
        assert_eq!(unescape("Simon &amp; Garfunkel"), "Simon & Garfunkel");
        assert_eq!(unescape("Simon &amp Garfunkel"), "Simon & Garfunkel");
        assert_eq!(unescape("&ampx"), "&x");
        assert_eq!(unescape("&notit;"), "\u{AC}it;");
        assert_eq!(unescape("&hellip;"), "\u{2026}");
        assert_eq!(unescape("&hellip"), "&hellip");
        assert_eq!(unescape("&Zcaron;&zwj;"), "\u{17D}\u{200D}");
        assert_eq!(unescape("&unknown; & &1"), "&unknown; & &1");
        assert_eq!(unescape("no entities"), "no entities");
    }
}
