// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The few Kotlin/JVM library behaviours the history files and statistics depend on, reproduced so
//! that a file written by the phone reads the same here and a figure computed here equals the
//! phone's.
//!
//! Kotlin strings are UTF-16; Rust strings are UTF-8. Every function here that counts, indexes or
//! compares characters does it over UTF-16 code units, as the Kotlin code did.

use std::cmp::Ordering;

/// Zero of every run of ten decimal digits (Unicode category Nd) in the Basic Multilingual Plane:
/// what `Character.digit` accepts besides ASCII. Kotlin's `toInt`, `toLongOrNull` and
/// `digitToIntOrNull` all read digits through it. Unicode 15 (generated with Python's
/// `unicodedata`).
const ND_ZEROS: [u16; 37] = [
    0x0030, 0x0660, 0x06F0, 0x07C0, 0x0966, 0x09E6, 0x0A66, 0x0AE6, 0x0B66, 0x0BE6, 0x0C66, 0x0CE6,
    0x0D66, 0x0DE6, 0x0E50, 0x0ED0, 0x0F20, 0x1040, 0x1090, 0x17E0, 0x1810, 0x1946, 0x19D0, 0x1A80,
    0x1A90, 0x1B50, 0x1BB0, 0x1C40, 0x1C50, 0xA620, 0xA8D0, 0xA900, 0xA9D0, 0xA9F0, 0xAA50, 0xABF0,
    0xFF10,
];

/// `Character.digit(char, radix)`: Unicode decimal digits, ASCII letters and full-width Latin
/// letters, or `None`.
pub fn digit_of(unit: u16, radix: u32) -> Option<u32> {
    let value = if let Some(zero) = ND_ZEROS
        .iter()
        .copied()
        .find(|zero| unit >= *zero && unit < *zero + 10)
    {
        u32::from(unit - zero)
    } else {
        match unit {
            0x41..=0x5A => u32::from(unit - 0x41) + 10,
            0x61..=0x7A => u32::from(unit - 0x61) + 10,
            0xFF21..=0xFF3A => u32::from(unit - 0xFF21) + 10,
            0xFF41..=0xFF5A => u32::from(unit - 0xFF41) + 10,
            _ => return None,
        }
    };
    (value < radix).then_some(value)
}

/// Kotlin's integer parsing (`toLongOrNull`, `Long.parseLong`, `Integer.parseInt`) over UTF-16
/// units, bounded to `[min, max]`: an optional `+` or `-`, then at least one digit of [digit_of].
fn parse_integer(units: &[u16], radix: u32, min: i128, max: i128) -> Option<i128> {
    let (&first, _) = units.split_first()?;
    let (negative, digits) = if first < u16::from(b'0') {
        if units.len() == 1 {
            return None;
        }
        match first {
            0x2D => (true, &units[1..]),
            0x2B => (false, &units[1..]),
            _ => return None,
        }
    } else {
        (false, units)
    };
    let mut magnitude: i128 = 0;
    for &unit in digits {
        let digit = digit_of(unit, radix)?;
        magnitude = magnitude * i128::from(radix) + i128::from(digit);
        if magnitude > max + 1 {
            return None;
        }
    }
    let value = if negative { -magnitude } else { magnitude };
    (min..=max).contains(&value).then_some(value)
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// `String.toLongOrNull()` (and `toLong()`, which throws where this returns `None`).
pub fn to_long(s: &str) -> Option<i64> {
    // Fast path, same result: up to 18 ASCII digits cannot overflow.
    let bytes = s.as_bytes();
    if !bytes.is_empty() && bytes.len() <= 18 && bytes.iter().all(u8::is_ascii_digit) {
        return Some(bytes.iter().fold(0i64, |v, b| v * 10 + i64::from(b - b'0')));
    }
    let units = utf16(s);
    parse_integer(&units, 10, i128::from(i64::MIN), i128::from(i64::MAX)).map(|v| v as i64)
}

/// `String.toIntOrNull()` (and `toInt()`).
pub fn to_int(s: &str) -> Option<i32> {
    let units = utf16(s);
    parse_integer(&units, 10, i128::from(i32::MIN), i128::from(i32::MAX)).map(|v| v as i32)
}

/// Lower-case hex of the string's UTF-8 bytes, two digits a byte.
pub fn encode_hex(s: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(s.len() * 2);
    for byte in s.bytes() {
        out.push(char::from(HEX[usize::from(byte >> 4)]));
        out.push(char::from(HEX[usize::from(byte & 0x0f)]));
    }
    out
}

/// The bytes of the Kotlin `decodeHex` helpers: every two UTF-16 units read by `toInt(16)` and
/// truncated by `toByte()`. So `-1` is the byte 0xff and `+f` the byte 0x0f, as on the phone.
fn hex_bytes(s: &str) -> Option<Vec<u8>> {
    // Fast path, same result: plain ASCII hex digits (what every writer produces).
    let bytes = s.as_bytes();
    if bytes.len().is_multiple_of(2) && bytes.iter().all(u8::is_ascii_hexdigit) {
        let value = |b: u8| (b as char).to_digit(16).unwrap_or(0) as u8;
        return Some(
            bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|p| value(p[0]) << 4 | value(p[1]))
                .collect(),
        );
    }
    let units = utf16(s);
    if !units.len().is_multiple_of(2) {
        return None;
    }
    let (pairs, _) = units.as_chunks::<2>();
    pairs
        .iter()
        .map(|pair| {
            parse_integer(pair, 16, i128::from(i32::MIN), i128::from(i32::MAX)).map(|v| v as u8)
        })
        .collect()
}

/// `decodeHex` with `decodeToString(throwOnInvalidSequence = true)`: `None` for odd length, a
/// chunk that is not a number, or bytes that are not UTF-8.
pub fn decode_hex(s: &str) -> Option<String> {
    String::from_utf8(hex_bytes(s)?).ok()
}

/// `decodeHex` with a lenient `decodeToString()`: malformed UTF-8 becomes U+FFFD.
pub fn decode_hex_lenient(s: &str) -> Option<String> {
    Some(String::from_utf8_lossy(&hex_bytes(s)?).into_owned())
}

/// `Char.isWhitespace()` on the JVM: `Character.isWhitespace || Character.isSpaceChar`, which is
/// the space, line and paragraph separators plus U+0009..U+000D and U+001C..U+001F. Unlike Rust's
/// `char::is_whitespace` it excludes U+0085 and includes U+001C..U+001F.
pub fn is_whitespace(c: char) -> bool {
    matches!(
        c,
        '\u{0009}'..='\u{000D}'
            | '\u{001C}'..='\u{0020}'
            | '\u{00A0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200A}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202F}'
            | '\u{205F}'
            | '\u{3000}'
    )
}

/// `String.trim()`.
pub fn trim(s: &str) -> &str {
    s.trim_matches(is_whitespace)
}

/// `String.isBlank()`.
pub fn is_blank(s: &str) -> bool {
    s.chars().all(is_whitespace)
}

/// `String.lowercase()` (`toLowerCase(Locale.ROOT)`): full case mapping, final sigma included.
pub fn lowercase(s: &str) -> String {
    s.to_lowercase()
}

/// The single-character case mapping `Character.toUpperCase(char)` applies; a character whose full
/// mapping is longer than one character keeps itself.
fn simple_upper(c: char) -> char {
    let mut mapped = c.to_uppercase();
    match (mapped.next(), mapped.next()) {
        (Some(single), None) => single,
        _ => c,
    }
}

fn simple_lower(c: char) -> char {
    let mut mapped = c.to_lowercase();
    match (mapped.next(), mapped.next()) {
        (Some(single), None) => single,
        _ => c,
    }
}

/// `String.equals(other, ignoreCase = true)`: same UTF-16 length, and character by character equal,
/// equal upper-cased, or equal lower-cased after upper-casing.
pub fn equals_ignore_case(a: &str, b: &str) -> bool {
    if a.len() == b.len() && a == b {
        return true;
    }
    let mut left = a.chars();
    let mut right = b.chars();
    loop {
        match (left.next(), right.next()) {
            (None, None) => return true,
            (Some(x), Some(y)) => {
                if x == y {
                    continue;
                }
                if x.len_utf16() != y.len_utf16() {
                    return false;
                }
                let (ux, uy) = (simple_upper(x), simple_upper(y));
                if ux == uy || simple_lower(ux) == simple_lower(uy) {
                    continue;
                }
                return false;
            }
            _ => return false,
        }
    }
}

/// `String.compareTo`: lexicographic over UTF-16 code units (not code points: a character above
/// U+FFFF sorts before U+E000..U+FFFF here, as on the phone).
pub fn cmp_utf16(a: &str, b: &str) -> Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

/// `String.length`.
pub fn utf16_len(s: &str) -> usize {
    s.chars().map(char::len_utf16).sum()
}

/// `java.lang.String.hashCode()`.
pub fn java_string_hash(s: &str) -> i32 {
    s.encode_utf16().fold(0i32, |h, unit| {
        h.wrapping_mul(31).wrapping_add(i32::from(unit))
    })
}

/// The order in which a `java.util.HashMap<String, _>` iterates [keys], given as distinct keys in
/// the order they were first put (no removals): bucket by bucket at the final table size, and in
/// insertion order inside a bucket. Returns indices into [keys].
///
/// Kotlin's `HashMap` on Android is `java.util.HashMap`, and the statistics break some ties by its
/// iteration order, so a faithful port has to know it. The table starts at 16 buckets and doubles
/// when the entries pass three quarters of it, and also when one bucket reaches nine entries while
/// the table is smaller than 64. A bucket of nine or more in a table of 64 or more becomes a tree
/// in Java, whose iteration order is the tree's; that case (nine keys sharing the low six bits or
/// more of their spread hash) is not reproduced and keeps insertion order.
pub fn java_hash_map_order<S: AsRef<str>>(keys: &[S]) -> Vec<usize> {
    let hashes: Vec<u32> = keys
        .iter()
        .map(|key| {
            let h = java_string_hash(key.as_ref()) as u32;
            h ^ (h >> 16)
        })
        .collect();
    let mut capacity: usize = 16;
    let mut counts: Vec<usize> = vec![0; capacity];
    for (size, &hash) in hashes.iter().enumerate() {
        let bucket = hash as usize & (capacity - 1);
        counts[bucket] += 1;
        // putVal: a ninth entry in one bin asks for a tree, which a small table answers by growing.
        if counts[bucket] >= 9 && capacity < 64 {
            capacity *= 2;
            counts = recount(&hashes[..=size], capacity);
        }
        // ++size > threshold
        if size + 1 > capacity / 4 * 3 {
            capacity *= 2;
            counts = recount(&hashes[..=size], capacity);
        }
    }
    let mut order: Vec<usize> = (0..keys.len()).collect();
    // Stable: insertion order inside a bucket.
    order.sort_by_key(|&index| hashes[index] as usize & (capacity - 1));
    order
}

fn recount(hashes: &[u32], capacity: usize) -> Vec<usize> {
    let mut counts = vec![0; capacity];
    for &hash in hashes {
        counts[hash as usize & (capacity - 1)] += 1;
    }
    counts
}

/// `java.lang.Double.compare`: -0.0 before 0.0, NaN after everything and equal to itself.
pub fn java_double_compare(a: f64, b: f64) -> Ordering {
    match (a.is_nan(), b.is_nan()) {
        (true, true) => Ordering::Equal,
        (true, false) => Ordering::Greater,
        (false, true) => Ordering::Less,
        _ => {
            if a < b {
                Ordering::Less
            } else if a > b {
                Ordering::Greater
            } else {
                // Equal values, or 0.0 against -0.0.
                (a.to_bits() as i64).cmp(&(b.to_bits() as i64))
            }
        }
    }
}

/// `java.lang.Float.compare`.
pub fn java_float_compare(a: f32, b: f32) -> Ordering {
    java_double_compare(f64::from(a), f64::from(b))
}

/// `Double.toString()` as the JDK (19 and later) prints it: the shortest digits that read back as
/// the same double, plain between 10^-3 and 10^7, `d.dddE±n` outside, always with a fraction digit.
pub fn java_double_to_string(x: f64) -> String {
    if x.is_nan() {
        return "NaN".into();
    }
    if x.is_infinite() {
        return if x > 0.0 { "Infinity" } else { "-Infinity" }.into();
    }
    let sign = if x.is_sign_negative() { "-" } else { "" };
    if x == 0.0 {
        return format!("{sign}0.0");
    }
    // Shortest round-trip digits and the decimal exponent of the first one.
    let magnitude = x.abs();
    let (mut digits, mut exponent) = scientific_digits(&format!("{magnitude:e}"));
    if digits.len() == 1 {
        // The JDK prints two significant digits at least, and of those the pair closest to the
        // exact value: Double.MIN_VALUE is "4.9E-324", not "5.0E-324".
        let (two, two_exponent) = scientific_digits(&format!("{magnitude:.1e}"));
        let reads_back = format!("{}.{}e{}", &two[..1], &two[1..], two_exponent)
            .parse::<f64>()
            .is_ok_and(|back| back == magnitude);
        if reads_back {
            digits = two.trim_end_matches('0').to_owned();
            if digits.is_empty() {
                digits.push('0');
            }
            exponent = two_exponent;
        }
    }
    if (1e-3..1e7).contains(&magnitude) {
        let point = exponent + 1; // digits before the decimal point
        let text = if point <= 0 {
            format!("0.{}{}", "0".repeat((-point) as usize), digits)
        } else if point as usize >= digits.len() {
            format!("{}{}.0", digits, "0".repeat(point as usize - digits.len()))
        } else {
            let (whole, fraction) = digits.split_at(point as usize);
            format!("{whole}.{fraction}")
        };
        format!("{sign}{text}")
    } else {
        let (first, rest) = digits.split_at(1);
        let rest = if rest.is_empty() { "0" } else { rest };
        format!("{sign}{first}.{rest}E{exponent}")
    }
}

/// The significant digits and decimal exponent of Rust's `{:e}` output (`1.25e-3` → `125`, -3).
fn scientific_digits(scientific: &str) -> (String, i32) {
    let (mantissa, exponent) = scientific.split_once('e').unwrap_or((scientific, "0"));
    let digits = mantissa.chars().filter(char::is_ascii_digit).collect();
    (digits, exponent.parse().unwrap_or(0))
}

/// `java.lang.Double.parseDouble`: surrounding characters up to U+0020 ignored, an optional sign,
/// then `NaN`, `Infinity`, a decimal or a hexadecimal (`0x1.8p3`) number, with an optional `f`,
/// `F`, `d` or `D` suffix on numbers.
pub fn java_parse_double(s: &str) -> Option<f64> {
    let s = s.trim_matches(|c: char| c <= ' ');
    let (negative, body) = match s.as_bytes().first()? {
        b'-' => (true, &s[1..]),
        b'+' => (false, &s[1..]),
        _ => (false, s),
    };
    let value = match body {
        "NaN" => f64::NAN,
        "Infinity" => f64::INFINITY,
        _ => {
            let number = body.strip_suffix(['f', 'F', 'd', 'D']).unwrap_or(body);
            if let Some(hex) = number
                .strip_prefix("0x")
                .or_else(|| number.strip_prefix("0X"))
            {
                parse_hex_float(hex)?
            } else {
                parse_decimal(number)?
            }
        }
    };
    Some(if negative { -value } else { value })
}

fn parse_decimal(number: &str) -> Option<f64> {
    let bytes = number.as_bytes();
    let mut index = 0;
    let mut mantissa_digits = 0;
    while index < bytes.len() && bytes[index].is_ascii_digit() {
        index += 1;
        mantissa_digits += 1;
    }
    if index < bytes.len() && bytes[index] == b'.' {
        index += 1;
        while index < bytes.len() && bytes[index].is_ascii_digit() {
            index += 1;
            mantissa_digits += 1;
        }
    }
    if mantissa_digits == 0 {
        return None;
    }
    if index < bytes.len() && (bytes[index] == b'e' || bytes[index] == b'E') {
        index += 1;
        if index < bytes.len() && (bytes[index] == b'+' || bytes[index] == b'-') {
            index += 1;
        }
        let start = index;
        while index < bytes.len() && bytes[index].is_ascii_digit() {
            index += 1;
        }
        if index == start {
            return None;
        }
    }
    if index != bytes.len() {
        return None;
    }
    // The grammar above is a subset of Rust's, which rounds correctly as the JDK does.
    number.parse::<f64>().ok()
}

/// A hexadecimal significand (`1.8`, `.8`, `1.`) with its binary exponent (`p3`), correctly rounded.
fn parse_hex_float(text: &str) -> Option<f64> {
    let (significand, exponent) = text.split_once(['p', 'P'])?;
    let exponent_digits = exponent.strip_prefix(['+', '-']).unwrap_or(exponent);
    if exponent_digits.is_empty() || !exponent_digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    // A huge exponent saturates; anything past this bound is infinity or zero anyway.
    let mut binary_exponent: i64 = exponent_digits
        .bytes()
        .fold(0i64, |acc, b| (acc * 10 + i64::from(b - b'0')).min(1 << 40));
    if exponent.starts_with('-') {
        binary_exponent = -binary_exponent;
    }
    let (whole, fraction) = significand.split_once('.').unwrap_or((significand, ""));
    if whole.is_empty() && fraction.is_empty() {
        return None;
    }
    let mut bits: u64 = 0;
    let mut sticky = false;
    let mut shift: i64 = 0; // binary exponent adjustment
    let mut seen_nonzero = false;
    for (position, c) in whole.chars().chain(fraction.chars()).enumerate() {
        let digit = u64::from(c.to_digit(16)?);
        let in_fraction = position >= whole.len();
        seen_nonzero |= digit != 0;
        if bits >> 59 == 0 {
            bits = bits << 4 | digit;
            if in_fraction {
                shift -= 4;
            }
        } else {
            sticky |= digit != 0;
            if !in_fraction {
                shift += 4;
            }
        }
    }
    if !seen_nonzero {
        return Some(0.0);
    }
    // value = bits * 2^(shift + binary_exponent), bits non-zero with at most 63 significant bits.
    let leading = i64::from(bits.leading_zeros());
    let normalized = bits << leading; // top bit set
    let exponent2 = shift + binary_exponent + 63 - leading; // value = 1.xxx * 2^exponent2
    if exponent2 > 1023 {
        return Some(f64::INFINITY);
    }
    // Number of significand bits kept: 53 for normal numbers, fewer for subnormals.
    let kept: i64 = if exponent2 >= -1022 {
        53
    } else {
        53 - (-1022 - exponent2)
    };
    if kept <= 0 {
        // Below half the smallest subnormal rounds to zero; exactly half ties to even (zero).
        if kept == 0 && (normalized << 1 != 0 || sticky) {
            return Some(f64::from_bits(1));
        }
        return Some(0.0);
    }
    let drop = 64 - kept; // at least 11
    let mut mantissa = normalized >> drop;
    let remainder = normalized & ((1u64 << drop) - 1);
    let half = 1u64 << (drop - 1);
    let above_half = remainder > half || (remainder == half && sticky);
    if above_half || (remainder == half && !sticky && mantissa & 1 == 1) {
        mantissa += 1;
    }
    let mut exponent2 = exponent2;
    if kept == 53 {
        if mantissa >> 53 != 0 {
            mantissa >>= 1;
            exponent2 += 1;
            if exponent2 > 1023 {
                return Some(f64::INFINITY);
            }
        }
        let biased = (exponent2 + 1023) as u64;
        Some(f64::from_bits(
            biased << 52 | (mantissa & ((1u64 << 52) - 1)),
        ))
    } else {
        // Subnormal: the mantissa is the raw significand field (a carry into bit 52 makes it normal).
        Some(f64::from_bits(mantissa))
    }
}

/// Lines as `java.io.BufferedReader.readLine` splits them: at `\n`, `\r` or `\r\n`; a final line
/// without a terminator is returned, and nothing after a final terminator. Each line is decoded
/// as UTF-8 with U+FFFD for malformed bytes (the platform reader's REPLACE action).
pub fn jvm_lines(bytes: &[u8], mut consume: impl FnMut(&str)) {
    let mut start = 0;
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'\n' => {
                consume(&String::from_utf8_lossy(&bytes[start..index]));
                index += 1;
                start = index;
            }
            b'\r' => {
                consume(&String::from_utf8_lossy(&bytes[start..index]));
                index += 1;
                if index < bytes.len() && bytes[index] == b'\n' {
                    index += 1;
                }
                start = index;
            }
            _ => index += 1,
        }
    }
    if start < bytes.len() {
        consume(&String::from_utf8_lossy(&bytes[start..]));
    }
}

/// The JVM's `Regex("\\s+")` (ASCII whitespace: space, tab, LF, VT, FF, CR) replaced by one space.
pub fn collapse_ascii_whitespace(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_run = false;
    for c in s.chars() {
        if matches!(c, ' ' | '\t' | '\n' | '\u{000B}' | '\u{000C}' | '\r') {
            if !in_run {
                out.push(' ');
                in_run = true;
            }
        } else {
            out.push(c);
            in_run = false;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integers_parse_as_kotlin_parses_them() {
        assert_eq!(to_long("123"), Some(123));
        assert_eq!(to_long("+5"), Some(5));
        assert_eq!(to_long("-0"), Some(0));
        assert_eq!(to_long("-"), None);
        assert_eq!(to_long("+"), None);
        assert_eq!(to_long(""), None);
        assert_eq!(to_long(" 1"), None);
        assert_eq!(to_long("9223372036854775807"), Some(i64::MAX));
        assert_eq!(to_long("9223372036854775808"), None);
        assert_eq!(to_long("-9223372036854775808"), Some(i64::MIN));
        assert_eq!(to_long("-9223372036854775809"), None);
        assert_eq!(
            to_long("\u{0661}\u{0662}"),
            Some(12),
            "Arabic-Indic digits are digits"
        );
        assert_eq!(to_long("\u{FF11}"), Some(1), "full-width digits too");
        assert_eq!(to_long("1a"), None);
        assert_eq!(
            to_long("00000000000000000000000000000000000000000001"),
            Some(1)
        );
        assert_eq!(to_int("2147483648"), None);
        assert_eq!(to_int("-2147483648"), Some(i32::MIN));
    }

    #[test]
    fn hex_chunks_take_signs_and_wide_letters_as_kotlin_does() {
        assert_eq!(decode_hex("3432").as_deref(), Some("42"));
        assert_eq!(decode_hex("+4+2").as_deref(), Some("\u{4}\u{2}"));
        assert_eq!(hex_bytes("-1"), Some(vec![0xff]));
        assert_eq!(hex_bytes("\u{FF21}\u{FF21}"), Some(vec![0xaa]));
        assert_eq!(decode_hex("706"), None);
        assert_eq!(decode_hex("zz"), None);
        assert_eq!(decode_hex("ff"), None, "not UTF-8");
        assert_eq!(decode_hex_lenient("ff").as_deref(), Some("\u{FFFD}"));
        assert_eq!(decode_hex(""), Some(String::new()));
        // Two UTF-16 units of one character above U+FFFF: an even length that is no number.
        assert_eq!(decode_hex("\u{1F697}"), None);
    }

    #[test]
    fn whitespace_is_the_jvm_set() {
        assert_eq!(trim("\u{00A0} a \u{001F}"), "a");
        assert_eq!(trim("\u{0085}a"), "\u{0085}a");
        assert!(is_blank(" \t\u{3000}"));
        assert!(!is_blank("\u{0085}"));
    }

    #[test]
    fn case_insensitive_equality_and_utf16_order() {
        assert!(equals_ignore_case("PEGGY", "peggy"));
        assert!(equals_ignore_case("КИНО", "кино"));
        assert!(!equals_ignore_case("ß", "SS"));
        assert!(!equals_ignore_case("a", "ab"));
        assert_eq!(cmp_utf16("\u{FFFD}", "\u{1F600}"), Ordering::Greater);
        assert_eq!("\u{FFFD}".cmp("\u{1F600}"), Ordering::Less);
    }

    #[test]
    fn java_hash_codes_and_iteration_order() {
        assert_eq!(java_string_hash("hello"), 99162322);
        assert_eq!(java_string_hash(""), 0);
        // "Aa" and "BB" collide in Java: same bucket, insertion order.
        assert_eq!(java_hash_map_order(&["BB", "Aa"]), vec![0, 1]);
        // Single-character keys sit in the bucket of their code at 16 buckets.
        assert_eq!(java_hash_map_order(&["c", "b", "a"]), vec![2, 1, 0]);
        // Thirteen keys grow the table to 32 buckets: 'a' (97) is bucket 1 there, '0' (48) bucket 16.
        let keys: Vec<String> = "0abcdefghijkl".chars().map(String::from).collect();
        let order = java_hash_map_order(&keys);
        assert_eq!(keys[order[0]], "a");
        assert_eq!(keys[*order.last().unwrap()], "0");
    }

    #[test]
    fn doubles_print_as_the_jdk_prints_them() {
        for (value, text) in [
            (0.25, "0.25"),
            (1.0, "1.0"),
            (100.0, "100.0"),
            (1.0 / 3.0, "0.3333333333333333"),
            (0.001, "0.001"),
            (0.0001, "1.0E-4"),
            (1e7, "1.0E7"),
            (1234567.0, "1234567.0"),
            (12345678.9, "1.23456789E7"),
            (-0.0, "-0.0"),
            (f64::NAN, "NaN"),
            (f64::NEG_INFINITY, "-Infinity"),
            (5e-324, "4.9E-324"),
            (f64::MAX, "1.7976931348623157E308"),
        ] {
            assert_eq!(java_double_to_string(value), text);
            if !value.is_nan() {
                assert_eq!(java_parse_double(text), Some(value), "{text}");
            }
        }
    }

    #[test]
    fn doubles_parse_as_the_jdk_parses_them() {
        assert_eq!(java_parse_double(" 1.5d\n"), Some(1.5));
        assert_eq!(java_parse_double("1e3"), Some(1000.0));
        assert_eq!(java_parse_double(".5"), Some(0.5));
        assert_eq!(java_parse_double("5."), Some(5.0));
        assert_eq!(java_parse_double("-Infinity"), Some(f64::NEG_INFINITY));
        assert!(java_parse_double("NaN").unwrap().is_nan());
        assert_eq!(java_parse_double("inf"), None);
        assert_eq!(java_parse_double("nan"), None);
        assert_eq!(java_parse_double("1e"), None);
        assert_eq!(java_parse_double("."), None);
        assert_eq!(java_parse_double(""), None);
        assert_eq!(java_parse_double("0x1.8p1"), Some(3.0));
        assert_eq!(java_parse_double("0X.8P0"), Some(0.5));
        assert_eq!(java_parse_double("0x1p-1074"), Some(5e-324));
        assert_eq!(java_parse_double("0x1p-1075"), Some(0.0));
        assert_eq!(
            java_parse_double("0x1.0000000000001p0"),
            Some(1.0000000000000002)
        );
        assert_eq!(
            java_parse_double("0x1.00000000000008p0"),
            Some(1.0),
            "a tie rounds to even"
        );
        assert_eq!(
            java_parse_double("0x1.000000000000081p0"),
            Some(1.0000000000000002)
        );
        assert_eq!(java_parse_double("0x1p1024"), Some(f64::INFINITY));
        assert_eq!(java_parse_double("0x0p0"), Some(0.0));
        assert_eq!(
            java_parse_double("0x1"),
            None,
            "a hexadecimal number needs its exponent"
        );
    }

    #[test]
    fn reader_lines_split_like_buffered_reader() {
        let mut lines = Vec::new();
        jvm_lines(b"a\r\nb\rc\n\nd", |l| lines.push(l.to_owned()));
        assert_eq!(lines, ["a", "b", "c", "", "d"]);
        lines.clear();
        jvm_lines(b"a\n", |l| lines.push(l.to_owned()));
        assert_eq!(lines, ["a"]);
        lines.clear();
        jvm_lines(b"\xff\xfe\nsmart\n", |l| lines.push(l.to_owned()));
        assert_eq!(lines, ["\u{FFFD}\u{FFFD}", "smart"]);
    }

    #[test]
    fn whitespace_runs_collapse_to_one_space() {
        assert_eq!(
            collapse_ascii_whitespace("The  \t Band\u{00A0}x"),
            "The Band\u{00A0}x"
        );
    }
}
