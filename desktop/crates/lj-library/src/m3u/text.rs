// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: app/ImportedText.kt (readImportedText, otherCodePageReadings, decodeUtf8OrWindows1252).

//! The text of a playlist file. A `.m3u` declares no encoding: other players and Windows tools
//! write UTF-8, UTF-16 with a byte order mark, or the ANSI code page. A UTF-16 mark decides;
//! otherwise valid UTF-8 is UTF-8, and anything else is read as Windows-1252 (a superset of
//! Latin-1) instead of turning every accented name into U+FFFD and silently missing its song.
//! Windows-1252 is then only a guess, so the importer also tries the Cyrillic (1251) and Central
//! European (1250) readings of the same bytes and keeps the one whose rows find the most tracks.

/// How a playlist file's bytes were read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TextEncoding {
    /// UTF-8 without a byte order mark (and plain ASCII).
    Utf8,
    /// UTF-8 behind its byte order mark, which is dropped.
    Utf8Bom,
    /// UTF-16 little-endian, by its byte order mark.
    Utf16Le,
    /// UTF-16 big-endian, by its byte order mark.
    Utf16Be,
    /// Not UTF-8 or UTF-16: the Western ANSI code page, the first guess.
    Windows1252,
    /// The Cyrillic ANSI code page, chosen because its reading found more tracks.
    Windows1251,
    /// The Central European ANSI code page, chosen because its reading found more tracks.
    Windows1250,
}

impl TextEncoding {
    /// Whether the encoding is a guess at a one-byte code page rather than declared or proven.
    pub fn is_ansi(self) -> bool {
        matches!(
            self,
            TextEncoding::Windows1252 | TextEncoding::Windows1251 | TextEncoding::Windows1250
        )
    }
}

/// A playlist file's text and how it was read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecodedText {
    pub text: String,
    pub encoding: TextEncoding,
}

/// Reads a playlist file's bytes as the phone does: a UTF-16 mark decides, then strict UTF-8
/// (a UTF-8 mark is dropped), then Windows-1252. Never fails: every byte sequence has a reading.
///
/// Unlike the phone's `String`, a Rust string cannot hold an unpaired UTF-16 surrogate; one reads
/// as U+FFFD. A UTF-16 file with an odd byte count loses its last byte, as the phone's does.
pub fn decode_playlist_bytes(bytes: &[u8]) -> DecodedText {
    match bytes {
        [0xFF, 0xFE, rest @ ..] => DecodedText {
            text: decode_utf16(rest, true),
            encoding: TextEncoding::Utf16Le,
        },
        [0xFE, 0xFF, rest @ ..] => DecodedText {
            text: decode_utf16(rest, false),
            encoding: TextEncoding::Utf16Be,
        },
        _ => {
            let (body, encoding) = match bytes {
                [0xEF, 0xBB, 0xBF, rest @ ..] => (rest, TextEncoding::Utf8Bom),
                _ => (bytes, TextEncoding::Utf8),
            };
            match std::str::from_utf8(body) {
                Ok(text) => DecodedText {
                    text: text.to_string(),
                    encoding,
                },
                // A mark followed by bytes that are not UTF-8 is no UTF-8 file: the whole file,
                // mark included, is read as the code page, as the phone reads it.
                Err(_) => DecodedText {
                    text: decode_code_page(bytes, TextEncoding::Windows1252),
                    encoding: TextEncoding::Windows1252,
                },
            }
        }
    }
}

/// The other one-byte readings of bytes that were read as Windows-1252: Windows-1251, then
/// Windows-1250. A byte a code page does not define reads as U+FFFD.
pub fn other_code_page_readings(bytes: &[u8]) -> [(TextEncoding, String); 2] {
    [
        (
            TextEncoding::Windows1251,
            decode_code_page(bytes, TextEncoding::Windows1251),
        ),
        (
            TextEncoding::Windows1250,
            decode_code_page(bytes, TextEncoding::Windows1250),
        ),
    ]
}

/// Strict UTF-8 when the bytes are UTF-8, otherwise Windows-1252: how a percent-escaped name
/// from an older tool's ANSI code page (`%E9` for é) is read.
pub fn decode_utf8_or_windows1252(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_string(),
        Err(_) => decode_code_page(bytes, TextEncoding::Windows1252),
    }
}

fn decode_utf16(bytes: &[u8], little_endian: bool) -> String {
    let units = bytes.as_chunks::<2>().0.iter().map(|&pair| {
        if little_endian {
            u16::from_le_bytes(pair)
        } else {
            u16::from_be_bytes(pair)
        }
    });
    char::decode_utf16(units)
        .map(|unit| unit.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect()
}

/// `bytes` in one of the three one-byte code pages; any other encoding reads as Windows-1252.
fn decode_code_page(bytes: &[u8], encoding: TextEncoding) -> String {
    let mut out = String::with_capacity(bytes.len());
    for &byte in bytes {
        out.push(match (byte, encoding) {
            (0x00..=0x7F, _) => char::from(byte),
            (_, TextEncoding::Windows1251) => WINDOWS_1251_HIGH[usize::from(byte - 0x80)],
            (_, TextEncoding::Windows1250) => WINDOWS_1250_HIGH[usize::from(byte - 0x80)],
            (0x80..=0x9F, _) => WINDOWS_1252_HIGH[usize::from(byte - 0x80)],
            _ => char::from(byte),
        });
    }
    out
}

// The code pages as Microsoft publishes them ("Windows-1252", "Windows-1251", "Windows-1250"
// best-fit tables; the same mappings as the WHATWG Encoding Standard's indexes), ported from the
// phone's ImportedText.kt.

/// 0x80..0x9F of Windows-1252; its five unassigned bytes keep their C1 code point, as browsers do.
const WINDOWS_1252_HIGH: [char; 32] = [
    '\u{20AC}', '\u{0081}', '\u{201A}', '\u{0192}', '\u{201E}', '\u{2026}', '\u{2020}', '\u{2021}',
    '\u{02C6}', '\u{2030}', '\u{0160}', '\u{2039}', '\u{0152}', '\u{008D}', '\u{017D}', '\u{008F}',
    '\u{0090}', '\u{2018}', '\u{2019}', '\u{201C}', '\u{201D}', '\u{2022}', '\u{2013}', '\u{2014}',
    '\u{02DC}', '\u{2122}', '\u{0161}', '\u{203A}', '\u{0153}', '\u{009D}', '\u{017E}', '\u{0178}',
];

/// 0x80..0xFF of Windows-1251.
const WINDOWS_1251_HIGH: [char; 128] = [
    '\u{0402}', '\u{0403}', '\u{201A}', '\u{0453}', '\u{201E}', '\u{2026}', '\u{2020}', '\u{2021}',
    '\u{20AC}', '\u{2030}', '\u{0409}', '\u{2039}', '\u{040A}', '\u{040C}', '\u{040B}', '\u{040F}',
    '\u{0452}', '\u{2018}', '\u{2019}', '\u{201C}', '\u{201D}', '\u{2022}', '\u{2013}', '\u{2014}',
    '\u{FFFD}', '\u{2122}', '\u{0459}', '\u{203A}', '\u{045A}', '\u{045C}', '\u{045B}', '\u{045F}',
    '\u{00A0}', '\u{040E}', '\u{045E}', '\u{0408}', '\u{00A4}', '\u{0490}', '\u{00A6}', '\u{00A7}',
    '\u{0401}', '\u{00A9}', '\u{0404}', '\u{00AB}', '\u{00AC}', '\u{00AD}', '\u{00AE}', '\u{0407}',
    '\u{00B0}', '\u{00B1}', '\u{0406}', '\u{0456}', '\u{0491}', '\u{00B5}', '\u{00B6}', '\u{00B7}',
    '\u{0451}', '\u{2116}', '\u{0454}', '\u{00BB}', '\u{0458}', '\u{0405}', '\u{0455}', '\u{0457}',
    '\u{0410}', '\u{0411}', '\u{0412}', '\u{0413}', '\u{0414}', '\u{0415}', '\u{0416}', '\u{0417}',
    '\u{0418}', '\u{0419}', '\u{041A}', '\u{041B}', '\u{041C}', '\u{041D}', '\u{041E}', '\u{041F}',
    '\u{0420}', '\u{0421}', '\u{0422}', '\u{0423}', '\u{0424}', '\u{0425}', '\u{0426}', '\u{0427}',
    '\u{0428}', '\u{0429}', '\u{042A}', '\u{042B}', '\u{042C}', '\u{042D}', '\u{042E}', '\u{042F}',
    '\u{0430}', '\u{0431}', '\u{0432}', '\u{0433}', '\u{0434}', '\u{0435}', '\u{0436}', '\u{0437}',
    '\u{0438}', '\u{0439}', '\u{043A}', '\u{043B}', '\u{043C}', '\u{043D}', '\u{043E}', '\u{043F}',
    '\u{0440}', '\u{0441}', '\u{0442}', '\u{0443}', '\u{0444}', '\u{0445}', '\u{0446}', '\u{0447}',
    '\u{0448}', '\u{0449}', '\u{044A}', '\u{044B}', '\u{044C}', '\u{044D}', '\u{044E}', '\u{044F}',
];

/// 0x80..0xFF of Windows-1250.
const WINDOWS_1250_HIGH: [char; 128] = [
    '\u{20AC}', '\u{FFFD}', '\u{201A}', '\u{FFFD}', '\u{201E}', '\u{2026}', '\u{2020}', '\u{2021}',
    '\u{FFFD}', '\u{2030}', '\u{0160}', '\u{2039}', '\u{015A}', '\u{0164}', '\u{017D}', '\u{0179}',
    '\u{FFFD}', '\u{2018}', '\u{2019}', '\u{201C}', '\u{201D}', '\u{2022}', '\u{2013}', '\u{2014}',
    '\u{FFFD}', '\u{2122}', '\u{0161}', '\u{203A}', '\u{015B}', '\u{0165}', '\u{017E}', '\u{017A}',
    '\u{00A0}', '\u{02C7}', '\u{02D8}', '\u{0141}', '\u{00A4}', '\u{0104}', '\u{00A6}', '\u{00A7}',
    '\u{00A8}', '\u{00A9}', '\u{015E}', '\u{00AB}', '\u{00AC}', '\u{00AD}', '\u{00AE}', '\u{017B}',
    '\u{00B0}', '\u{00B1}', '\u{02DB}', '\u{0142}', '\u{00B4}', '\u{00B5}', '\u{00B6}', '\u{00B7}',
    '\u{00B8}', '\u{0105}', '\u{015F}', '\u{00BB}', '\u{013D}', '\u{02DD}', '\u{013E}', '\u{017C}',
    '\u{0154}', '\u{00C1}', '\u{00C2}', '\u{0102}', '\u{00C4}', '\u{0139}', '\u{0106}', '\u{00C7}',
    '\u{010C}', '\u{00C9}', '\u{0118}', '\u{00CB}', '\u{011A}', '\u{00CD}', '\u{00CE}', '\u{010E}',
    '\u{0110}', '\u{0143}', '\u{0147}', '\u{00D3}', '\u{00D4}', '\u{0150}', '\u{00D6}', '\u{00D7}',
    '\u{0158}', '\u{016E}', '\u{00DA}', '\u{0170}', '\u{00DC}', '\u{00DD}', '\u{0162}', '\u{00DF}',
    '\u{0155}', '\u{00E1}', '\u{00E2}', '\u{0103}', '\u{00E4}', '\u{013A}', '\u{0107}', '\u{00E7}',
    '\u{010D}', '\u{00E9}', '\u{0119}', '\u{00EB}', '\u{011B}', '\u{00ED}', '\u{00EE}', '\u{010F}',
    '\u{0111}', '\u{0144}', '\u{0148}', '\u{00F3}', '\u{00F4}', '\u{0151}', '\u{00F6}', '\u{00F7}',
    '\u{0159}', '\u{016F}', '\u{00FA}', '\u{0171}', '\u{00FC}', '\u{00FD}', '\u{0163}', '\u{02D9}',
];
