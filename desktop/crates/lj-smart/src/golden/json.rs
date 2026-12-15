// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! A small strict JSON reader (RFC 8259) for the golden files, and typed access to its objects
//! that fails on a missing, mistyped or unknown field, so a change of the export's format is
//! noticed. Numbers keep their text: integers are read exactly, floats as the export wrote them.

use std::fmt;

/// A parsed JSON value. Objects keep their fields in order; a repeated key is an error.
#[derive(Debug, Clone, PartialEq)]
pub enum Json {
    /// `null`.
    Null,
    /// `true` / `false`.
    Bool(bool),
    /// A number, as written.
    Number(String),
    /// A string.
    String(String),
    /// An array.
    Array(Vec<Json>),
    /// An object, fields in order.
    Object(Vec<(String, Json)>),
}

/// What went wrong while reading JSON or one of its fields; `path` names the field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JsonError {
    /// The field (`call.out.ids[3]`) or the byte offset.
    pub path: String,
    /// What was wrong.
    pub message: String,
}

impl fmt::Display for JsonError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.path, self.message)
    }
}

impl std::error::Error for JsonError {}

fn err<T>(path: &str, message: impl Into<String>) -> Result<T, JsonError> {
    Err(JsonError {
        path: path.to_string(),
        message: message.into(),
    })
}

/// The deepest nesting accepted (the golden files nest four levels).
const MAX_DEPTH: usize = 64;

/// Parses one complete JSON text (surrounding whitespace allowed, nothing else).
pub fn parse(text: &str) -> Result<Json, JsonError> {
    let mut p = Parser {
        s: text.as_bytes(),
        at: 0,
    };
    p.skip_ws();
    let value = p.value(0)?;
    p.skip_ws();
    if p.at != p.s.len() {
        return p.fail("trailing characters after the value");
    }
    Ok(value)
}

struct Parser<'a> {
    s: &'a [u8],
    at: usize,
}

impl Parser<'_> {
    fn fail<T>(&self, message: &str) -> Result<T, JsonError> {
        err(&format!("byte {}", self.at), message)
    }

    fn skip_ws(&mut self) {
        while let Some(&c) = self.s.get(self.at) {
            if matches!(c, b' ' | b'\t' | b'\n' | b'\r') {
                self.at += 1;
            } else {
                break;
            }
        }
    }

    fn literal(&mut self, word: &[u8], value: Json) -> Result<Json, JsonError> {
        if self.s[self.at..].starts_with(word) {
            self.at += word.len();
            Ok(value)
        } else {
            self.fail("unexpected character")
        }
    }

    fn value(&mut self, depth: usize) -> Result<Json, JsonError> {
        if depth > MAX_DEPTH {
            return self.fail("nesting too deep");
        }
        match self.s.get(self.at) {
            None => self.fail("unexpected end"),
            Some(b'n') => self.literal(b"null", Json::Null),
            Some(b't') => self.literal(b"true", Json::Bool(true)),
            Some(b'f') => self.literal(b"false", Json::Bool(false)),
            Some(b'"') => Ok(Json::String(self.string()?)),
            Some(b'[') => {
                self.at += 1;
                let mut items = Vec::new();
                self.skip_ws();
                if self.s.get(self.at) == Some(&b']') {
                    self.at += 1;
                    return Ok(Json::Array(items));
                }
                loop {
                    self.skip_ws();
                    items.push(self.value(depth + 1)?);
                    self.skip_ws();
                    match self.s.get(self.at) {
                        Some(b',') => self.at += 1,
                        Some(b']') => {
                            self.at += 1;
                            return Ok(Json::Array(items));
                        }
                        _ => return self.fail("expected ',' or ']'"),
                    }
                }
            }
            Some(b'{') => {
                self.at += 1;
                let mut fields: Vec<(String, Json)> = Vec::new();
                self.skip_ws();
                if self.s.get(self.at) == Some(&b'}') {
                    self.at += 1;
                    return Ok(Json::Object(fields));
                }
                loop {
                    self.skip_ws();
                    if self.s.get(self.at) != Some(&b'"') {
                        return self.fail("expected a field name");
                    }
                    let key = self.string()?;
                    if fields.iter().any(|(k, _)| *k == key) {
                        return self.fail(&format!("repeated field {key:?}"));
                    }
                    self.skip_ws();
                    if self.s.get(self.at) != Some(&b':') {
                        return self.fail("expected ':'");
                    }
                    self.at += 1;
                    self.skip_ws();
                    let value = self.value(depth + 1)?;
                    fields.push((key, value));
                    self.skip_ws();
                    match self.s.get(self.at) {
                        Some(b',') => self.at += 1,
                        Some(b'}') => {
                            self.at += 1;
                            return Ok(Json::Object(fields));
                        }
                        _ => return self.fail("expected ',' or '}'"),
                    }
                }
            }
            Some(b'-' | b'0'..=b'9') => self.number(),
            Some(_) => self.fail("unexpected character"),
        }
    }

    fn digits(&mut self) -> usize {
        let start = self.at;
        while matches!(self.s.get(self.at), Some(b'0'..=b'9')) {
            self.at += 1;
        }
        self.at - start
    }

    fn number(&mut self) -> Result<Json, JsonError> {
        let start = self.at;
        if self.s[self.at] == b'-' {
            self.at += 1;
        }
        let int_start = self.at;
        let n = self.digits();
        if n == 0 {
            return self.fail("a number needs digits");
        }
        if n > 1 && self.s[int_start] == b'0' {
            return self.fail("a number may not start with 0");
        }
        if self.s.get(self.at) == Some(&b'.') {
            self.at += 1;
            if self.digits() == 0 {
                return self.fail("a fraction needs digits");
            }
        }
        if matches!(self.s.get(self.at), Some(b'e' | b'E')) {
            self.at += 1;
            if matches!(self.s.get(self.at), Some(b'+' | b'-')) {
                self.at += 1;
            }
            if self.digits() == 0 {
                return self.fail("an exponent needs digits");
            }
        }
        // Only ASCII was consumed.
        let text = String::from_utf8_lossy(&self.s[start..self.at]).into_owned();
        Ok(Json::Number(text))
    }

    fn hex4(&mut self) -> Result<u32, JsonError> {
        let Some(chunk) = self.s.get(self.at..self.at + 4) else {
            return self.fail("short \\u escape");
        };
        let mut v = 0u32;
        for &c in chunk {
            let d = (c as char).to_digit(16).ok_or_else(|| JsonError {
                path: format!("byte {}", self.at),
                message: "bad \\u escape".into(),
            })?;
            v = v * 16 + d;
        }
        self.at += 4;
        Ok(v)
    }

    fn string(&mut self) -> Result<String, JsonError> {
        // At the opening quote.
        self.at += 1;
        let mut out: Vec<u8> = Vec::new();
        loop {
            let Some(&c) = self.s.get(self.at) else {
                return self.fail("unterminated string");
            };
            match c {
                b'"' => {
                    self.at += 1;
                    return String::from_utf8(out).or_else(|_| self.fail("string is not UTF-8"));
                }
                b'\\' => {
                    self.at += 1;
                    let Some(&e) = self.s.get(self.at) else {
                        return self.fail("unterminated escape");
                    };
                    self.at += 1;
                    let ch = match e {
                        b'"' => '"',
                        b'\\' => '\\',
                        b'/' => '/',
                        b'b' => '\u{8}',
                        b'f' => '\u{c}',
                        b'n' => '\n',
                        b'r' => '\r',
                        b't' => '\t',
                        b'u' => {
                            let first = self.hex4()?;
                            let code = if (0xD800..0xDC00).contains(&first) {
                                if self.s.get(self.at..self.at + 2) != Some(b"\\u") {
                                    return self.fail("lone high surrogate");
                                }
                                self.at += 2;
                                let second = self.hex4()?;
                                if !(0xDC00..0xE000).contains(&second) {
                                    return self.fail("bad low surrogate");
                                }
                                0x10000 + ((first - 0xD800) << 10) + (second - 0xDC00)
                            } else if (0xDC00..0xE000).contains(&first) {
                                return self.fail("lone low surrogate");
                            } else {
                                first
                            };
                            match char::from_u32(code) {
                                Some(ch) => ch,
                                None => return self.fail("bad \\u escape"),
                            }
                        }
                        _ => return self.fail("unknown escape"),
                    };
                    let mut buf = [0u8; 4];
                    out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                }
                0..=0x1f => return self.fail("control character in a string"),
                _ => {
                    out.push(c);
                    self.at += 1;
                }
            }
        }
    }
}

fn type_name(v: &Json) -> &'static str {
    match v {
        Json::Null => "null",
        Json::Bool(_) => "a boolean",
        Json::Number(_) => "a number",
        Json::String(_) => "a string",
        Json::Array(_) => "an array",
        Json::Object(_) => "an object",
    }
}

/// Typed reads of single values; `path` names the value in errors.
pub mod value {
    use super::{err, type_name, Json, JsonError, Obj};

    /// A string.
    pub fn string(v: Json, path: &str) -> Result<String, JsonError> {
        match v {
            Json::String(s) => Ok(s),
            other => err(
                path,
                format!("expected a string, found {}", type_name(&other)),
            ),
        }
    }

    /// A string or null.
    pub fn opt_string(v: Json, path: &str) -> Result<Option<String>, JsonError> {
        match v {
            Json::Null => Ok(None),
            other => string(other, path).map(Some),
        }
    }

    /// A boolean.
    pub fn boolean(v: Json, path: &str) -> Result<bool, JsonError> {
        match v {
            Json::Bool(b) => Ok(b),
            other => err(
                path,
                format!("expected a boolean, found {}", type_name(&other)),
            ),
        }
    }

    /// A boolean or null.
    pub fn opt_boolean(v: Json, path: &str) -> Result<Option<bool>, JsonError> {
        match v {
            Json::Null => Ok(None),
            other => boolean(other, path).map(Some),
        }
    }

    /// An integer (no fraction, no exponent) within `i64`.
    pub fn int(v: Json, path: &str) -> Result<i64, JsonError> {
        match v {
            Json::Number(n) => n
                .parse::<i64>()
                .or_else(|_| err(path, format!("expected an integer, found {n}"))),
            other => err(
                path,
                format!("expected an integer, found {}", type_name(&other)),
            ),
        }
    }

    /// An integer or null.
    pub fn opt_int(v: Json, path: &str) -> Result<Option<i64>, JsonError> {
        match v {
            Json::Null => Ok(None),
            other => int(other, path).map(Some),
        }
    }

    /// An integer within `i32` (a Kotlin `Int`).
    pub fn int32(v: Json, path: &str) -> Result<i32, JsonError> {
        let n = int(v, path)?;
        i32::try_from(n).or_else(|_| err(path, format!("{n} is outside Int")))
    }

    /// An `i32` or null.
    pub fn opt_int32(v: Json, path: &str) -> Result<Option<i32>, JsonError> {
        match v {
            Json::Null => Ok(None),
            other => int32(other, path).map(Some),
        }
    }

    /// A plain number as a double (the decimal as written, correctly rounded).
    pub fn number(v: Json, path: &str) -> Result<f64, JsonError> {
        match v {
            Json::Number(n) => n
                .parse::<f64>()
                .or_else(|_| err(path, format!("bad number {n}"))),
            other => err(
                path,
                format!("expected a number, found {}", type_name(&other)),
            ),
        }
    }

    /// A Kotlin `Float` written as `{"v": decimal, "bits": "0x........"}`: the bits are the
    /// value. The decimal must read back as the same float (a NaN only as a NaN).
    pub fn float(v: Json, path: &str) -> Result<f32, JsonError> {
        let mut o = Obj::new(v, path)?;
        let decimal = o.number("v")?;
        let bits_text = o.string("bits")?;
        o.finish()?;
        let hex = bits_text
            .strip_prefix("0x")
            .filter(|h| h.len() == 8 && h.bytes().all(|c| c.is_ascii_hexdigit()))
            .ok_or_else(|| super::JsonError {
                path: format!("{path}.bits"),
                message: format!("expected 0x and eight hex digits, found {bits_text:?}"),
            })?;
        let bits = u32::from_str_radix(hex, 16).or_else(|_| err(path, "bad bits"))?;
        let value = f32::from_bits(bits);
        let from_decimal = decimal as f32;
        if from_decimal.to_bits() != bits && !(value.is_nan() && from_decimal.is_nan()) {
            return err(
                path,
                format!("decimal {decimal} does not read as the float of bits {bits_text}"),
            );
        }
        Ok(value)
    }

    /// A float object or null.
    pub fn opt_float(v: Json, path: &str) -> Result<Option<f32>, JsonError> {
        match v {
            Json::Null => Ok(None),
            other => float(other, path).map(Some),
        }
    }

    /// An array's items.
    pub fn array(v: Json, path: &str) -> Result<Vec<Json>, JsonError> {
        match v {
            Json::Array(items) => Ok(items),
            other => err(
                path,
                format!("expected an array, found {}", type_name(&other)),
            ),
        }
    }

    /// An array of items read by `read`, each with its index in the path.
    pub fn list<T>(
        v: Json,
        path: &str,
        mut read: impl FnMut(Json, &str) -> Result<T, JsonError>,
    ) -> Result<Vec<T>, JsonError> {
        array(v, path)?
            .into_iter()
            .enumerate()
            .map(|(i, item)| read(item, &format!("{path}[{i}]")))
            .collect()
    }

    /// An array of strings.
    pub fn string_list(v: Json, path: &str) -> Result<Vec<String>, JsonError> {
        list(v, path, string)
    }

    /// An array of string arrays.
    pub fn string_lists(v: Json, path: &str) -> Result<Vec<Vec<String>>, JsonError> {
        list(v, path, string_list)
    }
}

/// An object whose fields are taken one by one; [`Obj::finish`] fails on any field not taken.
pub struct Obj {
    fields: Vec<(String, Option<Json>)>,
    path: String,
}

impl Obj {
    /// The object `v`, named `path` in errors.
    pub fn new(v: Json, path: &str) -> Result<Obj, JsonError> {
        match v {
            Json::Object(fields) => Ok(Obj {
                fields: fields.into_iter().map(|(k, v)| (k, Some(v))).collect(),
                path: path.to_string(),
            }),
            other => err(
                path,
                format!("expected an object, found {}", type_name(&other)),
            ),
        }
    }

    /// The path of field `name`.
    pub fn path_of(&self, name: &str) -> String {
        if self.path.is_empty() {
            name.to_string()
        } else {
            format!("{}.{name}", self.path)
        }
    }

    /// Takes field `name`, which must be present.
    pub fn take(&mut self, name: &str) -> Result<Json, JsonError> {
        let path = self.path_of(name);
        match self.fields.iter_mut().find(|(k, _)| k == name) {
            Some((_, slot)) => slot.take().ok_or_else(|| JsonError {
                path,
                message: "field read twice".into(),
            }),
            None => err(&path, "missing field"),
        }
    }

    /// Whether the object has field `name` (taken or not).
    pub fn has(&self, name: &str) -> bool {
        self.fields.iter().any(|(k, _)| k == name)
    }

    /// Fails if any field was not taken.
    pub fn finish(self) -> Result<(), JsonError> {
        let unknown: Vec<&str> = self
            .fields
            .iter()
            .filter(|(_, v)| v.is_some())
            .map(|(k, _)| k.as_str())
            .collect();
        if unknown.is_empty() {
            Ok(())
        } else {
            err(&self.path, format!("unknown fields {unknown:?}"))
        }
    }

    /// The fields not taken yet, in order (for objects keyed by data, not by name).
    pub fn rest(self) -> Vec<(String, Json)> {
        self.fields
            .into_iter()
            .filter_map(|(k, v)| v.map(|v| (k, v)))
            .collect()
    }

    /// Field `name` read by `read`.
    pub fn with<T>(
        &mut self,
        name: &str,
        read: impl FnOnce(Json, &str) -> Result<T, JsonError>,
    ) -> Result<T, JsonError> {
        let v = self.take(name)?;
        read(v, &self.path_of(name))
    }

    /// A string field.
    pub fn string(&mut self, name: &str) -> Result<String, JsonError> {
        self.with(name, value::string)
    }

    /// A string-or-null field.
    pub fn opt_string(&mut self, name: &str) -> Result<Option<String>, JsonError> {
        self.with(name, value::opt_string)
    }

    /// A boolean field.
    pub fn boolean(&mut self, name: &str) -> Result<bool, JsonError> {
        self.with(name, value::boolean)
    }

    /// A boolean-or-null field.
    pub fn opt_boolean(&mut self, name: &str) -> Result<Option<bool>, JsonError> {
        self.with(name, value::opt_boolean)
    }

    /// An integer field.
    pub fn int(&mut self, name: &str) -> Result<i64, JsonError> {
        self.with(name, value::int)
    }

    /// An integer-or-null field.
    pub fn opt_int(&mut self, name: &str) -> Result<Option<i64>, JsonError> {
        self.with(name, value::opt_int)
    }

    /// An `Int` field.
    pub fn int32(&mut self, name: &str) -> Result<i32, JsonError> {
        self.with(name, value::int32)
    }

    /// An `Int`-or-null field.
    pub fn opt_int32(&mut self, name: &str) -> Result<Option<i32>, JsonError> {
        self.with(name, value::opt_int32)
    }

    /// A plain number field.
    pub fn number(&mut self, name: &str) -> Result<f64, JsonError> {
        self.with(name, value::number)
    }

    /// A float-object field.
    pub fn float(&mut self, name: &str) -> Result<f32, JsonError> {
        self.with(name, value::float)
    }

    /// A float-object-or-null field.
    pub fn opt_float(&mut self, name: &str) -> Result<Option<f32>, JsonError> {
        self.with(name, value::opt_float)
    }

    /// A string-array field.
    pub fn string_list(&mut self, name: &str) -> Result<Vec<String>, JsonError> {
        self.with(name, value::string_list)
    }

    /// An array-of-string-arrays field.
    pub fn string_lists(&mut self, name: &str) -> Result<Vec<Vec<String>>, JsonError> {
        self.with(name, value::string_lists)
    }

    /// An object field.
    pub fn obj(&mut self, name: &str) -> Result<Obj, JsonError> {
        let v = self.take(name)?;
        Obj::new(v, &self.path_of(name))
    }

    /// An object-or-null field.
    pub fn opt_obj(&mut self, name: &str) -> Result<Option<Obj>, JsonError> {
        match self.take(name)? {
            Json::Null => Ok(None),
            v => Obj::new(v, &self.path_of(name)).map(Some),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_shapes_the_golden_uses() {
        let v = parse(r#" {"a":[1,-2.5e3,"x\u00e9\ud83d\ude00"],"b":{"v":0.5,"bits":"0x3f000000"},"c":null,"d":true} "#)
            .expect("valid");
        let mut o = Obj::new(v, "").expect("object");
        let a = o.with("a", value::array).expect("array");
        assert_eq!(a[0], Json::Number("1".into()));
        assert_eq!(a[2], Json::String("x\u{e9}\u{1F600}".into()));
        assert_eq!(o.float("b").expect("float"), 0.5);
        assert_eq!(o.opt_string("c").expect("null"), None);
        assert!(o.boolean("d").expect("bool"));
        o.finish().expect("all read");
    }

    #[test]
    fn rejects_what_json_does_not_allow() {
        for bad in [
            "[1,]",
            "{\"a\":1,}",
            "01",
            "1.",
            "-",
            "\"\\ud800\"",
            "{\"a\":1,\"a\":2}",
            "[1] x",
            "\"a\u{1}\"",
            "nul",
            "'a'",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn unknown_missing_and_mistyped_fields_are_errors() {
        let mut o = Obj::new(parse(r#"{"a":1,"b":2}"#).expect("valid"), "x").expect("object");
        assert_eq!(o.int("a").expect("int"), 1);
        assert!(o.int("c").is_err());
        let e = o.finish().expect_err("b is unknown");
        assert!(e.message.contains("\"b\""), "{e}");
        let mut o = Obj::new(parse(r#"{"a":"1"}"#).expect("valid"), "x").expect("object");
        assert!(o.int("a").is_err());
        assert!(value::int(Json::Number("1.5".into()), "n").is_err());
        assert!(value::int32(Json::Number("3000000000".into()), "n").is_err());
    }

    #[test]
    fn a_float_object_must_agree_with_its_bits() {
        let ok = parse(r#"{"v":-3.2116,"bits":"0xc04d8adb"}"#).expect("valid");
        assert_eq!(value::float(ok, "f").expect("float").to_bits(), 0xc04d8adb);
        let wrong = parse(r#"{"v":1.0,"bits":"0x3f000000"}"#).expect("valid");
        assert!(value::float(wrong, "f").is_err());
        let short = parse(r#"{"v":0.5,"bits":"0x3f00000"}"#).expect("valid");
        assert!(value::float(short, "f").is_err());
        let extra = parse(r#"{"v":0.5,"bits":"0x3f000000","x":1}"#).expect("valid");
        assert!(value::float(extra, "f").is_err());
        let negative_zero = parse(r#"{"v":-0.0,"bits":"0x80000000"}"#).expect("valid");
        assert!(value::float(negative_zero, "f")
            .expect("float")
            .is_sign_negative());
    }
}
