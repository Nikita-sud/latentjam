// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: TextRepair.kt
//
// Kotlin indexes these strings by UTF-16 unit. A text that maps through a codepage holds only
// BMP characters (every other character has no byte), so its chars and units coincide; the
// repaired text may hold surrogate pairs and is handled as UTF-16 units where Kotlin counts them.

/// Repairs text that was UTF-8 but got decoded once (or twice) as a single-byte Windows codepage.
pub struct TextRepair;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Codepage {
    Cp1252,
    Windows1250,
    Windows1251,
}

/// Tried in this order; see [`TextRepair::repair`].
const CODEPAGES: [Codepage; 3] = [
    Codepage::Cp1252,
    Codepage::Windows1250,
    Codepage::Windows1251,
];

const RIGHT_QUOTE: char = '\u{2019}';

/// Windows-1250 (Central European); 81, 83, 88, 90 and 98 are undefined and listed as C1 controls.
const WINDOWS_1250: [u16; 128] = [
    0x20AC, 0x0081, 0x201A, 0x0083, 0x201E, 0x2026, 0x2020, 0x2021, // 80
    0x0088, 0x2030, 0x0160, 0x2039, 0x015A, 0x0164, 0x017D, 0x0179, // 88
    0x0090, 0x2018, 0x2019, 0x201C, 0x201D, 0x2022, 0x2013, 0x2014, // 90
    0x0098, 0x2122, 0x0161, 0x203A, 0x015B, 0x0165, 0x017E, 0x017A, // 98
    0x00A0, 0x02C7, 0x02D8, 0x0141, 0x00A4, 0x0104, 0x00A6, 0x00A7, // A0
    0x00A8, 0x00A9, 0x015E, 0x00AB, 0x00AC, 0x00AD, 0x00AE, 0x017B, // A8
    0x00B0, 0x00B1, 0x02DB, 0x0142, 0x00B4, 0x00B5, 0x00B6, 0x00B7, // B0
    0x00B8, 0x0105, 0x015F, 0x00BB, 0x013D, 0x02DD, 0x013E, 0x017C, // B8
    0x0154, 0x00C1, 0x00C2, 0x0102, 0x00C4, 0x0139, 0x0106, 0x00C7, // C0
    0x010C, 0x00C9, 0x0118, 0x00CB, 0x011A, 0x00CD, 0x00CE, 0x010E, // C8
    0x0110, 0x0143, 0x0147, 0x00D3, 0x00D4, 0x0150, 0x00D6, 0x00D7, // D0
    0x0158, 0x016E, 0x00DA, 0x0170, 0x00DC, 0x00DD, 0x0162, 0x00DF, // D8
    0x0155, 0x00E1, 0x00E2, 0x0103, 0x00E4, 0x013A, 0x0107, 0x00E7, // E0
    0x010D, 0x00E9, 0x0119, 0x00EB, 0x011B, 0x00ED, 0x00EE, 0x010F, // E8
    0x0111, 0x0144, 0x0148, 0x00F3, 0x00F4, 0x0151, 0x00F6, 0x00F7, // F0
    0x0159, 0x016F, 0x00FA, 0x0171, 0x00FC, 0x00FD, 0x0163, 0x02D9, // F8
];

/// Windows-1251 (Cyrillic); only 98 is undefined.
const WINDOWS_1251: [u16; 128] = [
    0x0402, 0x0403, 0x201A, 0x0453, 0x201E, 0x2026, 0x2020, 0x2021, // 80
    0x20AC, 0x2030, 0x0409, 0x2039, 0x040A, 0x040C, 0x040B, 0x040F, // 88
    0x0452, 0x2018, 0x2019, 0x201C, 0x201D, 0x2022, 0x2013, 0x2014, // 90
    0x0098, 0x2122, 0x0459, 0x203A, 0x045A, 0x045C, 0x045B, 0x045F, // 98
    0x00A0, 0x040E, 0x045E, 0x0408, 0x00A4, 0x0490, 0x00A6, 0x00A7, // A0
    0x0401, 0x00A9, 0x0404, 0x00AB, 0x00AC, 0x00AD, 0x00AE, 0x0407, // A8
    0x00B0, 0x00B1, 0x0406, 0x0456, 0x0491, 0x00B5, 0x00B6, 0x00B7, // B0
    0x0451, 0x2116, 0x0454, 0x00BB, 0x0458, 0x0405, 0x0455, 0x0457, // B8
    0x0410, 0x0411, 0x0412, 0x0413, 0x0414, 0x0415, 0x0416, 0x0417, // C0
    0x0418, 0x0419, 0x041A, 0x041B, 0x041C, 0x041D, 0x041E, 0x041F, // C8
    0x0420, 0x0421, 0x0422, 0x0423, 0x0424, 0x0425, 0x0426, 0x0427, // D0
    0x0428, 0x0429, 0x042A, 0x042B, 0x042C, 0x042D, 0x042E, 0x042F, // D8
    0x0430, 0x0431, 0x0432, 0x0433, 0x0434, 0x0435, 0x0436, 0x0437, // E0
    0x0438, 0x0439, 0x043A, 0x043B, 0x043C, 0x043D, 0x043E, 0x043F, // E8
    0x0440, 0x0441, 0x0442, 0x0443, 0x0444, 0x0445, 0x0446, 0x0447, // F0
    0x0448, 0x0449, 0x044A, 0x044B, 0x044C, 0x044D, 0x044E, 0x044F, // F8
];

/// cp1252's 27 characters above U+00FF and the byte (0x80-0x9F) each decodes from.
const CP1252_SPECIALS: [(u16, u8); 27] = [
    (0x20AC, 0x80),
    (0x201A, 0x82),
    (0x0192, 0x83),
    (0x201E, 0x84),
    (0x2026, 0x85),
    (0x2020, 0x86),
    (0x2021, 0x87),
    (0x02C6, 0x88),
    (0x2030, 0x89),
    (0x0160, 0x8A),
    (0x2039, 0x8B),
    (0x0152, 0x8C),
    (0x017D, 0x8E),
    (0x2018, 0x91),
    (0x2019, 0x92),
    (0x201C, 0x93),
    (0x201D, 0x94),
    (0x2022, 0x95),
    (0x2013, 0x96),
    (0x2014, 0x97),
    (0x02DC, 0x98),
    (0x2122, 0x99),
    (0x0161, 0x9A),
    (0x203A, 0x9B),
    (0x0153, 0x9C),
    (0x017E, 0x9E),
    (0x0178, 0x9F),
];

impl Codepage {
    fn is_fallback(self) -> bool {
        self != Codepage::Cp1252
    }

    /// The byte (80-FF) a non-ASCII char decodes from, or `None` if the codepage has none.
    fn byte_of(self, c: char) -> Option<u8> {
        let code = c as u32;
        let upper: &[u16; 128] = match self {
            Codepage::Cp1252 => {
                if code <= 0xFF {
                    return Some(code as u8);
                }
                return CP1252_SPECIALS
                    .iter()
                    .find(|&&(ch, _)| u32::from(ch) == code)
                    .map(|&(_, b)| b);
            }
            Codepage::Windows1250 => &WINDOWS_1250,
            Codepage::Windows1251 => &WINDOWS_1251,
        };
        upper
            .iter()
            .position(|&ch| u32::from(ch) == code)
            .map(|index| 0x80 + index as u8)
    }

    /// Every char to its byte in this codepage, or `None` if one has none.
    fn encode(self, text: &[char]) -> Option<Vec<u8>> {
        text.iter()
            .map(|&c| {
                if (c as u32) < 0x80 {
                    Some(c as u8)
                } else {
                    self.byte_of(c)
                }
            })
            .collect()
    }
}

/// Kotlin's `Char.isLetter()` for the characters a codepage maps (ASCII and its upper half),
/// where it agrees with `is_alphabetic`.
fn is_letter(c: char) -> bool {
    c.is_alphabetic()
}

fn is_ascii_letter_unit(units: &[u16], index: isize) -> bool {
    if index < 0 {
        return false;
    }
    units.get(index as usize).is_some_and(|&u| {
        (u16::from(b'a')..=u16::from(b'z')).contains(&u)
            || (u16::from(b'A')..=u16::from(b'Z')).contains(&u)
    })
}

fn is_ascii_letter_char(text: &[char], index: isize) -> bool {
    if index < 0 {
        return false;
    }
    text.get(index as usize)
        .is_some_and(char::is_ascii_alphabetic)
}

impl TextRepair {
    /// Undoes up to two rounds of UTF-8-decoded-as-a-Windows-codepage mojibake.
    pub fn repair(text: &str) -> String {
        if !text.chars().any(|c| (c as u32) >= 0x80) {
            return text.to_string();
        }
        for codepage in CODEPAGES {
            let Some(once) = TextRepair::repair_with(codepage, text) else {
                continue;
            };
            return TextRepair::repair_with(codepage, &once).unwrap_or(once);
        }
        text.to_string()
    }

    /// Decodes `bytes` as strict UTF-8; `None` for anything a conforming decoder rejects.
    pub fn decode_utf8_strict(bytes: &[u8]) -> Option<String> {
        // std's decoder rejects exactly what the Kotlin hand-rolled one rejects: overlong forms,
        // encoded surrogates, code points above U+10FFFF, truncated sequences, stray continuation
        // bytes and the lead bytes C0, C1 and F5-FF.
        std::str::from_utf8(bytes).ok().map(str::to_string)
    }

    /// `bytes` as Windows-1252; the five bytes it leaves undefined become C1 controls.
    pub fn decode_windows_1252(bytes: &[u8]) -> String {
        let special = |byte: u8| {
            let found = CP1252_SPECIALS.iter().find(|&&(_, b)| b == byte);
            found.and_then(|&(c, _)| char::from_u32(u32::from(c)))
        };
        (bytes.iter())
            .map(|&b| special(b).unwrap_or(char::from(b)))
            .collect()
    }

    /// [`decode_utf8_strict`](Self::decode_utf8_strict) over `bytes[from, to)`.
    pub fn decode_utf8_strict_range(bytes: &[u8], from: usize, to: usize) -> Option<String> {
        TextRepair::decode_utf8_strict(bytes.get(from..to)?)
    }

    /// Whether `text` is `of` mangled the way [`repair`](Self::repair) undoes.
    pub fn is_mangling(text: &str, of: &str) -> bool {
        if text == of || !text.chars().any(|c| (c as u32) >= 0x80) {
            return false;
        }
        let chars: Vec<char> = text.chars().collect();
        for codepage in CODEPAGES {
            let Some(once) = codepage
                .encode(&chars)
                .and_then(|b| TextRepair::decode_utf8_strict(&b))
            else {
                continue;
            };
            if once == of {
                return true;
            }
            let once_chars: Vec<char> = once.chars().collect();
            if codepage
                .encode(&once_chars)
                .and_then(|b| TextRepair::decode_utf8_strict(&b))
                .as_deref()
                == Some(of)
            {
                return true;
            }
        }
        false
    }

    /// One round through `codepage`: the repaired text, or `None` if it does not apply.
    fn repair_with(codepage: Codepage, text: &str) -> Option<String> {
        let chars: Vec<char> = text.chars().collect();
        let bytes = codepage.encode(&chars)?;
        let repaired = TextRepair::decode_utf8_strict(&bytes)?;
        let repaired_units: Vec<u16> = repaired.encode_utf16().collect();
        if TextRepair::is_implausible(codepage, &chars, &bytes, &repaired_units) {
            return None;
        }
        if codepage.is_fallback()
            && (!TextRepair::is_plausible_fallback(&chars, &repaired_units)
                || TextRepair::is_standalone_sequence(&chars, &bytes))
        {
            return None;
        }
        Some(repaired)
    }

    fn is_implausible(codepage: Codepage, text: &[char], bytes: &[u8], repaired: &[u16]) -> bool {
        if repaired.iter().any(|&u| (0x80..=0x9F).contains(&u)) {
            return true;
        }
        for (index, &code) in repaired.iter().enumerate() {
            if !(0x0250..=0x07FF).contains(&code) || (0x02B0..=0x02FF).contains(&code) {
                continue;
            }
            let i = index as isize;
            if is_ascii_letter_unit(repaired, i - 1) || is_ascii_letter_unit(repaired, i + 1) {
                return true;
            }
        }
        for index in 0..bytes.len().saturating_sub(1) {
            let (Some(&b0), Some(&b1)) = (bytes.get(index), bytes.get(index + 1)) else {
                continue;
            };
            if !(0xC2..=0xDF).contains(&b0) || !(0x80..=0xBF).contains(&b1) {
                continue;
            }
            if codepage == Codepage::Cp1252 && (0xC3..=0xC5).contains(&b0) {
                continue;
            }
            let (Some(&first), Some(&second)) = (text.get(index), text.get(index + 1)) else {
                continue;
            };
            if first.is_uppercase()
                && (second.is_uppercase() || second == RIGHT_QUOTE)
                && TextRepair::is_caps_word(text, index, index + 2)
            {
                return true;
            }
        }
        for index in 0..bytes.len().saturating_sub(2) {
            let (Some(&b0), Some(&b1), Some(&b2)) =
                (bytes.get(index), bytes.get(index + 1), bytes.get(index + 2))
            else {
                continue;
            };
            if !(0xE0..=0xEF).contains(&b0)
                || !(0x80..=0xBF).contains(&b1)
                || !(0x80..=0xBF).contains(&b2)
            {
                continue;
            }
            let code = ((u32::from(b0) & 0x0F) << 12)
                | ((u32::from(b1) & 0x3F) << 6)
                | (u32::from(b2) & 0x3F);
            if (0x1E00..=0x1EFF).contains(&code) || (0x2000..=0x2BFF).contains(&code) {
                continue;
            }
            let letters = (0..3).all(|k| text.get(index + k).is_some_and(|&c| is_letter(c)));
            let i = index as isize;
            if letters && (is_ascii_letter_char(text, i - 1) || is_ascii_letter_char(text, i + 3)) {
                return true;
            }
        }
        false
    }

    /// Whether `text[from, to)` lies in an all-caps word.
    fn is_caps_word(text: &[char], from: usize, to: usize) -> bool {
        let word_char = |c: char| is_letter(c) || c == RIGHT_QUOTE;
        let mut start = from;
        while start > 0 && text.get(start - 1).is_some_and(|&c| word_char(c)) {
            start -= 1;
        }
        let mut end = to;
        while end < text.len() && text.get(end).is_some_and(|&c| word_char(c)) {
            end += 1;
        }
        let mut has_ascii_capital = false;
        for &c in text.get(start..end).unwrap_or(&[]) {
            if c.is_lowercase() {
                return false;
            }
            if c.is_ascii_uppercase() {
                has_ascii_capital = true;
            }
        }
        has_ascii_capital
    }

    fn is_plausible_fallback(text: &[char], repaired: &[u16]) -> bool {
        // Kotlin compares UTF-16 lengths; the text is BMP-only here, so its chars are its units.
        text.len() as isize - repaired.len() as isize >= 2
            || text.iter().any(|c| c.is_ascii_alphanumeric())
    }

    fn is_standalone_sequence(text: &[char], bytes: &[u8]) -> bool {
        let mut seen = false;
        let mut index = 0usize;
        while index < bytes.len() {
            let lead = bytes.get(index).copied().unwrap_or(0);
            let length = if lead < 0x80 {
                1
            } else if lead < 0xE0 {
                2
            } else if lead < 0xF0 {
                3
            } else {
                4
            };
            if length > 1 {
                let end = index + length;
                let letter_before = index > 0 && text.get(index - 1).is_some_and(|&c| is_letter(c));
                let letter_after = end < text.len() && text.get(end).is_some_and(|&c| is_letter(c));
                if letter_before || letter_after {
                    return false;
                }
                seen = true;
            }
            index += length;
        }
        seen
    }
}
