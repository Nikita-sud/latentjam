// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: app/ListenBrainzExport.kt (JsonParser).

//! A small JSON value parser over bytes. Structural characters are ASCII, so it never decodes text
//! except the contents of strings, which it collects as UTF-8 and decodes once. Every record is
//! bounded: by its byte budget (asked as it grows), its nesting depth and its number literals.

use std::collections::HashMap;
use std::io::Read;

use crate::bytes::{ByteReader, Fail};

/// A parsed JSON value, as the Kotlin parser hands them over (`Map`, `List`, `String`, `Long`,
/// `Double`, `Boolean`, `null`).
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Json {
    Null,
    Bool(bool),
    Long(i64),
    Double(f64),
    Str(String),
    List(Vec<Json>),
    Map(HashMap<String, Json>),
}

impl Json {
    pub fn as_map(&self) -> Option<&HashMap<String, Json>> {
        match self {
            Json::Map(map) => Some(map),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Json::Str(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_list(&self) -> Option<&[Json]> {
        match self {
            Json::List(list) => Some(list),
            _ => None,
        }
    }

    /// `Number.toLong()` (a double truncated, saturating, NaN as 0).
    pub fn to_long(&self) -> Option<i64> {
        match self {
            Json::Long(v) => Some(*v),
            Json::Double(v) => Some(*v as i64),
            _ => None,
        }
    }

    /// `Number.toDouble()`.
    pub fn to_double(&self) -> Option<f64> {
        match self {
            Json::Long(v) => Some(*v as f64),
            Json::Double(v) => Some(*v),
            _ => None,
        }
    }
}

/// A map entry as Kotlin's `map[key]` reads it: an absent key and a JSON `null` are both null.
pub(crate) fn get<'a>(map: &'a HashMap<String, Json>, key: &str) -> Option<&'a Json> {
    map.get(key).filter(|v| **v != Json::Null)
}

const BUDGET_STEP: usize = 4096;
const MAX_DEPTH: usize = 64;

pub(crate) struct JsonParser {
    text: Vec<u8>,
    record_start: u64,
    max_record_bytes: u64,
}

fn is_space(c: i32) -> bool {
    c == i32::from(b' ') || c == i32::from(b'\n') || c == i32::from(b'\r') || c == i32::from(b'\t')
}

impl JsonParser {
    pub fn new(max_record_bytes: usize) -> Self {
        JsonParser {
            text: Vec::with_capacity(256),
            record_start: 0,
            max_record_bytes: max_record_bytes as u64,
        }
    }

    pub fn start_record<R: Read>(&mut self, bytes: &ByteReader<R>) {
        self.record_start = bytes.consumed();
    }

    fn budget<R: Read>(&self, bytes: &ByteReader<R>) -> Result<(), Fail> {
        if bytes.consumed() - self.record_start > self.max_record_bytes {
            return Err(Fail::Syntax("Record too large"));
        }
        Ok(())
    }

    pub fn skip_whitespace<R: Read>(&self, bytes: &mut ByteReader<R>) -> Result<(), Fail> {
        while is_space(bytes.peek()?) {
            bytes.next()?;
        }
        Ok(())
    }

    pub fn skip_line<R: Read>(&self, bytes: &mut ByteReader<R>) -> Result<(), Fail> {
        loop {
            let c = bytes.next()?;
            if c < 0 || c == i32::from(b'\n') {
                return Ok(());
            }
        }
    }

    pub fn value<R: Read>(
        &mut self,
        bytes: &mut ByteReader<R>,
        depth: usize,
    ) -> Result<Json, Fail> {
        if depth > MAX_DEPTH {
            return Err(Fail::Syntax("Nested too deep"));
        }
        self.budget(bytes)?;
        self.skip_whitespace(bytes)?;
        let c = bytes.peek()?;
        match u8::try_from(c).unwrap_or(0) {
            b'{' => self.object(bytes, depth),
            b'[' => self.array(bytes, depth),
            b'"' => self.string(bytes).map(Json::Str),
            b't' => self.literal(bytes, b"true", Json::Bool(true)),
            b'f' => self.literal(bytes, b"false", Json::Bool(false)),
            b'n' => self.literal(bytes, b"null", Json::Null),
            b'-' | b'0'..=b'9' if c >= 0 => self.number(bytes),
            _ => Err(Fail::Syntax("Unexpected character")),
        }
    }

    fn object<R: Read>(&mut self, bytes: &mut ByteReader<R>, depth: usize) -> Result<Json, Fail> {
        bytes.next()?;
        let mut result = HashMap::new();
        self.skip_whitespace(bytes)?;
        if bytes.peek()? == i32::from(b'}') {
            bytes.next()?;
            return Ok(Json::Map(result));
        }
        loop {
            self.skip_whitespace(bytes)?;
            if bytes.peek()? != i32::from(b'"') {
                return Err(Fail::Syntax("Expected a key"));
            }
            let key = self.string(bytes)?;
            self.skip_whitespace(bytes)?;
            if bytes.next()? != i32::from(b':') {
                return Err(Fail::Syntax("Expected a colon"));
            }
            let value = self.value(bytes, depth + 1)?;
            result.insert(key, value);
            self.skip_whitespace(bytes)?;
            match u8::try_from(bytes.next()?) {
                Ok(b',') => continue,
                Ok(b'}') => return Ok(Json::Map(result)),
                _ => return Err(Fail::Syntax("Malformed object")),
            }
        }
    }

    fn array<R: Read>(&mut self, bytes: &mut ByteReader<R>, depth: usize) -> Result<Json, Fail> {
        bytes.next()?;
        let mut result = Vec::new();
        self.skip_whitespace(bytes)?;
        if bytes.peek()? == i32::from(b']') {
            bytes.next()?;
            return Ok(Json::List(result));
        }
        loop {
            result.push(self.value(bytes, depth + 1)?);
            self.skip_whitespace(bytes)?;
            match u8::try_from(bytes.next()?) {
                Ok(b',') => continue,
                Ok(b']') => return Ok(Json::List(result)),
                _ => return Err(Fail::Syntax("Malformed array")),
            }
        }
    }

    fn literal<R: Read>(
        &mut self,
        bytes: &mut ByteReader<R>,
        word: &[u8],
        result: Json,
    ) -> Result<Json, Fail> {
        for &c in word {
            if bytes.next()? != i32::from(c) {
                return Err(Fail::Syntax("Unexpected literal"));
            }
        }
        Ok(result)
    }

    fn number<R: Read>(&mut self, bytes: &mut ByteReader<R>) -> Result<Json, Fail> {
        self.text.clear();
        let mut integral = true;
        loop {
            let c = bytes.peek()?;
            let Ok(b) = u8::try_from(c) else { break };
            let part = matches!(b, b'-' | b'+' | b'0'..=b'9');
            let fraction = matches!(b, b'.' | b'e' | b'E');
            if !part && !fraction {
                break;
            }
            if fraction {
                integral = false;
            }
            if self.text.len() >= 64 {
                return Err(Fail::Syntax("Number too long"));
            }
            bytes.next()?;
            self.text.push(b);
        }
        // Only ASCII went in.
        let literal = std::str::from_utf8(&self.text).unwrap_or_default();
        if integral {
            if let Some(v) = lj_history::kotlin::to_long(literal) {
                return Ok(Json::Long(v));
            }
        }
        lj_history::kotlin::java_parse_double(literal)
            .map(Json::Double)
            .ok_or(Fail::Syntax("Malformed number"))
    }

    fn append_code_point(&mut self, code_point: u32) {
        let c = char::from_u32(code_point).unwrap_or('\u{FFFD}');
        let mut utf8 = [0u8; 4];
        self.text
            .extend_from_slice(c.encode_utf8(&mut utf8).as_bytes());
    }

    fn hex4<R: Read>(&mut self, bytes: &mut ByteReader<R>) -> Result<u32, Fail> {
        let mut value = 0u32;
        for _ in 0..4 {
            let c = bytes.next()?;
            let digit = u8::try_from(c)
                .ok()
                .and_then(|b| char::from(b).to_digit(16))
                .ok_or(Fail::Syntax("Malformed escape"))?;
            value = value * 16 + digit;
        }
        Ok(value)
    }

    /// A string, its contents decoded once as UTF-8 (malformed bytes as U+FFFD).
    pub fn string<R: Read>(&mut self, bytes: &mut ByteReader<R>) -> Result<String, Fail> {
        bytes.next()?;
        self.text.clear();
        // Asked every 4096 bytes of the string, wherever its length passes that: asked only at an
        // exact multiple, a string of two-byte characters after one single byte never met one.
        let mut ask_at = BUDGET_STEP;
        loop {
            let c = bytes.next()?;
            if c < 0 {
                return Err(Fail::Syntax("Unterminated string"));
            }
            let b = c as u8;
            if b == b'"' {
                break;
            }
            if b == b'\\' {
                match u8::try_from(bytes.next()?).unwrap_or(0) {
                    b'"' => self.text.push(b'"'),
                    b'\\' => self.text.push(b'\\'),
                    b'/' => self.text.push(b'/'),
                    b'b' => self.text.push(8),
                    b'f' => self.text.push(12),
                    b'n' => self.text.push(b'\n'),
                    b'r' => self.text.push(b'\r'),
                    b't' => self.text.push(b'\t'),
                    b'u' => {
                        let unit = self.hex4(bytes)?;
                        if (0xD800..=0xDBFF).contains(&unit) && bytes.peek()? == i32::from(b'\\') {
                            bytes.next()?;
                            if bytes.next()? != i32::from(b'u') {
                                return Err(Fail::Syntax("Malformed escape"));
                            }
                            let low = self.hex4(bytes)?;
                            if (0xDC00..=0xDFFF).contains(&low) {
                                self.append_code_point(
                                    0x10000 + ((unit - 0xD800) << 10) + (low - 0xDC00),
                                );
                            } else {
                                self.append_code_point(0xFFFD);
                                self.append_code_point(if (0xD800..=0xDFFF).contains(&low) {
                                    0xFFFD
                                } else {
                                    low
                                });
                            }
                        } else {
                            self.append_code_point(if (0xD800..=0xDFFF).contains(&unit) {
                                0xFFFD
                            } else {
                                unit
                            });
                        }
                    }
                    _ => return Err(Fail::Syntax("Malformed escape")),
                }
            } else if b < 0x20 {
                return Err(Fail::Syntax("Control character in a string"));
            } else {
                self.text.push(b);
            }
            if self.text.len() >= ask_at {
                self.budget(bytes)?;
                ask_at = self.text.len() + BUDGET_STEP;
            }
        }
        self.budget(bytes)?;
        Ok(String::from_utf8_lossy(&self.text).into_owned())
    }
}
