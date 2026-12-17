// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The wire format of values (D-Bus Specification, "Marshaling (Wire Format)"): every value starts
//! on a multiple of its alignment counted from the start of the message, padding is zero bytes,
//! strings carry a 32-bit length and a closing NUL, signatures an 8-bit length, arrays a 32-bit
//! byte length followed by padding to their element's alignment. We write little-endian and read
//! both byte orders.

use crate::sig::{self, Type};
use crate::value::{is_object_path, Value};
use crate::{Error, Result, MAX_VALUES};

/// The longest array the specification allows (64 MiB of elements).
const MAX_ARRAY_BYTES: usize = 1 << 26;

/// Containers (arrays, structs, dict entries and variants together) nest at most this deep.
const MAX_DEPTH: usize = 64;

/// Writes values little-endian. Offsets count from the start of the buffer, which must be the
/// start of the message or a point on an 8-byte boundary of it (the body is).
#[derive(Default)]
pub struct Writer {
    pub buf: Vec<u8>,
}

impl Writer {
    pub fn new() -> Writer {
        Writer::default()
    }

    /// Pads with zero bytes to a multiple of `n`.
    pub fn align(&mut self, n: usize) {
        while !self.buf.len().is_multiple_of(n) {
            self.buf.push(0);
        }
    }

    pub fn u8(&mut self, v: u8) {
        self.buf.push(v);
    }

    pub fn u32(&mut self, v: u32) {
        self.align(4);
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    fn text(&mut self, s: &str) -> Result<()> {
        if s.contains('\0') {
            return Err(Error::Malformed("string with a NUL inside"));
        }
        let len = u32::try_from(s.len()).map_err(|_| Error::TooLarge(s.len()))?;
        self.u32(len);
        self.buf.extend_from_slice(s.as_bytes());
        self.buf.push(0);
        Ok(())
    }

    pub fn signature(&mut self, s: &str) -> Result<()> {
        sig::parse(s)?;
        // `parse` refused anything longer than 255 bytes.
        self.buf.push(s.len() as u8);
        self.buf.extend_from_slice(s.as_bytes());
        self.buf.push(0);
        Ok(())
    }

    /// Writes one value. Containers must hold values of the type they declare.
    pub fn value(&mut self, v: &Value) -> Result<()> {
        self.value_at(v, 0)
    }

    fn value_at(&mut self, v: &Value, depth: usize) -> Result<()> {
        if depth > MAX_DEPTH {
            return Err(Error::Malformed("values nested too deep"));
        }
        self.align(v.value_type().alignment());
        match v {
            Value::Byte(x) => self.buf.push(*x),
            Value::Bool(x) => self.u32(u32::from(*x)),
            Value::I16(x) => self.buf.extend_from_slice(&x.to_le_bytes()),
            Value::U16(x) => self.buf.extend_from_slice(&x.to_le_bytes()),
            Value::I32(x) => self.buf.extend_from_slice(&x.to_le_bytes()),
            Value::U32(x) | Value::UnixFd(x) => self.buf.extend_from_slice(&x.to_le_bytes()),
            Value::I64(x) => self.buf.extend_from_slice(&x.to_le_bytes()),
            Value::U64(x) => self.buf.extend_from_slice(&x.to_le_bytes()),
            Value::F64(x) => self.buf.extend_from_slice(&x.to_le_bytes()),
            Value::Str(s) => self.text(s)?,
            Value::ObjPath(s) => {
                if !is_object_path(s) {
                    return Err(Error::Malformed("invalid object path"));
                }
                self.text(s)?
            }
            Value::Sig(s) => self.signature(s)?,
            Value::Variant(inner) => {
                self.signature(&inner.value_type().signature())?;
                self.value_at(inner, depth + 1)?;
            }
            Value::Struct(fields) => {
                if fields.is_empty() {
                    return Err(Error::Malformed("empty struct"));
                }
                for f in fields {
                    self.value_at(f, depth + 1)?;
                }
            }
            Value::Array(t, items) => {
                let start = self.array_start(t.alignment());
                for item in items {
                    if item.value_type() != *t {
                        return Err(Error::Malformed("array element of another type"));
                    }
                    self.value_at(item, depth + 1)?;
                }
                self.array_end(start)?;
            }
            Value::Dict(k, t, entries) => {
                if !k.is_basic() {
                    return Err(Error::Malformed("dict key is not a basic type"));
                }
                let start = self.array_start(8);
                for (key, value) in entries {
                    if key.value_type() != *k || value.value_type() != *t {
                        return Err(Error::Malformed("dict entry of another type"));
                    }
                    self.align(8);
                    self.value_at(key, depth + 1)?;
                    self.value_at(value, depth + 1)?;
                }
                self.array_end(start)?;
            }
        }
        Ok(())
    }

    /// Writes a placeholder length and the padding to the elements; returns where the length is.
    fn array_start(&mut self, element_alignment: usize) -> (usize, usize) {
        self.u32(0);
        let length_at = self.buf.len() - 4;
        self.align(element_alignment);
        (length_at, self.buf.len())
    }

    fn array_end(&mut self, (length_at, first): (usize, usize)) -> Result<()> {
        let len = self.buf.len() - first;
        if len > MAX_ARRAY_BYTES {
            return Err(Error::TooLarge(len));
        }
        self.buf[length_at..length_at + 4].copy_from_slice(&(len as u32).to_le_bytes());
        Ok(())
    }
}

/// Reads values in either byte order. Every length is checked against the bytes left, and the
/// number of values made is capped.
pub struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
    big_endian: bool,
    values_left: usize,
}

impl<'a> Reader<'a> {
    /// A reader over `data`, which starts at offset 0 of the message or on an 8-byte boundary.
    pub fn new(data: &'a [u8], big_endian: bool) -> Reader<'a> {
        Reader {
            data,
            pos: 0,
            big_endian,
            values_left: MAX_VALUES,
        }
    }

    pub fn position(&self) -> usize {
        self.pos
    }

    pub fn at_end(&self) -> bool {
        self.pos == self.data.len()
    }

    /// Skips padding to a multiple of `n`; the padding must be zero bytes.
    pub fn align(&mut self, n: usize) -> Result<()> {
        let to = self.pos.next_multiple_of(n);
        let pad = self
            .data
            .get(self.pos..to)
            .ok_or(Error::Malformed("message ends inside padding"))?;
        if pad.iter().any(|&b| b != 0) {
            return Err(Error::Malformed("padding is not zero"));
        }
        self.pos = to;
        Ok(())
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self
            .pos
            .checked_add(n)
            .filter(|&e| e <= self.data.len())
            .ok_or(Error::Malformed("message ends inside a value"))?;
        let bytes = &self.data[self.pos..end];
        self.pos = end;
        Ok(bytes)
    }

    fn fixed<const N: usize>(&mut self) -> Result<[u8; N]> {
        self.align(N)?;
        let mut a = [0u8; N];
        a.copy_from_slice(self.take(N)?);
        if self.big_endian {
            a.reverse();
        }
        // Now little-endian whatever the message's order.
        Ok(a)
    }

    pub fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }

    pub fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.fixed()?))
    }

    fn text(&mut self) -> Result<String> {
        let len = self.u32()? as usize;
        let bytes = self.take(len)?;
        if self.take(1)? != [0] {
            return Err(Error::Malformed("string without its closing NUL"));
        }
        let s = std::str::from_utf8(bytes).map_err(|_| Error::Malformed("string is not UTF-8"))?;
        if s.contains('\0') {
            return Err(Error::Malformed("string with a NUL inside"));
        }
        Ok(s.to_string())
    }

    pub fn signature(&mut self) -> Result<String> {
        let len = self.u8()? as usize;
        let bytes = self.take(len)?;
        if self.take(1)? != [0] {
            return Err(Error::Malformed("signature without its closing NUL"));
        }
        let s = std::str::from_utf8(bytes)
            .map_err(|_| Error::Malformed("signature is not ASCII"))?
            .to_string();
        sig::parse(&s)?;
        Ok(s)
    }

    /// Reads one value of type `t`.
    pub fn value(&mut self, t: &Type) -> Result<Value> {
        self.value_at(t, 0)
    }

    fn value_at(&mut self, t: &Type, depth: usize) -> Result<Value> {
        if depth > MAX_DEPTH {
            return Err(Error::Malformed("values nested too deep"));
        }
        self.values_left = self
            .values_left
            .checked_sub(1)
            .ok_or(Error::Malformed("too many values in one message"))?;
        Ok(match t {
            Type::Byte => Value::Byte(self.u8()?),
            Type::Bool => match self.u32()? {
                0 => Value::Bool(false),
                1 => Value::Bool(true),
                _ => return Err(Error::Malformed("boolean that is neither 0 nor 1")),
            },
            Type::I16 => Value::I16(i16::from_le_bytes(self.fixed()?)),
            Type::U16 => Value::U16(u16::from_le_bytes(self.fixed()?)),
            Type::I32 => Value::I32(i32::from_le_bytes(self.fixed()?)),
            Type::U32 => Value::U32(self.u32()?),
            Type::UnixFd => Value::UnixFd(self.u32()?),
            Type::I64 => Value::I64(i64::from_le_bytes(self.fixed()?)),
            Type::U64 => Value::U64(u64::from_le_bytes(self.fixed()?)),
            Type::F64 => Value::F64(f64::from_le_bytes(self.fixed()?)),
            Type::Str => Value::Str(self.text()?),
            Type::ObjPath => {
                let s = self.text()?;
                if !is_object_path(&s) {
                    return Err(Error::Malformed("invalid object path"));
                }
                Value::ObjPath(s)
            }
            Type::Sig => Value::Sig(self.signature()?),
            Type::Variant => {
                let inner = sig::parse_single(&self.signature()?)?;
                Value::Variant(Box::new(self.value_at(&inner, depth + 1)?))
            }
            Type::Struct(fields) => {
                self.align(8)?;
                let mut out = Vec::with_capacity(fields.len());
                for f in fields {
                    out.push(self.value_at(f, depth + 1)?);
                }
                Value::Struct(out)
            }
            Type::Array(element) => {
                let end = self.array_bounds(element.alignment())?;
                let mut items = Vec::new();
                while self.pos < end {
                    items.push(self.value_at(element, depth + 1)?);
                }
                if self.pos != end {
                    return Err(Error::Malformed("array element runs past the array"));
                }
                Value::Array((**element).clone(), items)
            }
            Type::Dict(k, v) => {
                let end = self.array_bounds(8)?;
                let mut entries = Vec::new();
                while self.pos < end {
                    self.align(8)?;
                    let key = self.value_at(k, depth + 1)?;
                    let value = self.value_at(v, depth + 1)?;
                    entries.push((key, value));
                }
                if self.pos != end {
                    return Err(Error::Malformed("dict entry runs past the array"));
                }
                Value::Dict((**k).clone(), (**v).clone(), entries)
            }
        })
    }

    /// Reads an array's length and the padding after it; returns where its elements end.
    fn array_bounds(&mut self, element_alignment: usize) -> Result<usize> {
        let len = self.u32()? as usize;
        if len > MAX_ARRAY_BYTES {
            return Err(Error::Malformed("array longer than 64 MiB"));
        }
        self.align(element_alignment)?;
        let end = self.pos + len;
        if end > self.data.len() {
            return Err(Error::Malformed("array runs past the message"));
        }
        Ok(end)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn written(v: &Value) -> Vec<u8> {
        let mut w = Writer::new();
        w.value(v).unwrap();
        w.buf
    }

    fn round_trip(v: Value) {
        let bytes = written(&v);
        let mut r = Reader::new(&bytes, false);
        assert_eq!(r.value(&v.value_type()).unwrap(), v);
        assert!(r.at_end());
    }

    #[test]
    fn alignment_pads_with_zeros_from_the_message_start() {
        // (y, x): the byte, 7 bytes of padding, the 64-bit number.
        let v = Value::Struct(vec![Value::Byte(7), Value::I64(-2)]);
        assert_eq!(
            written(&v),
            [7, 0, 0, 0, 0, 0, 0, 0, 0xFE, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]
        );
        // A string after a byte starts at 4.
        let mut w = Writer::new();
        w.u8(1);
        w.value(&Value::str("ab")).unwrap();
        assert_eq!(w.buf, [1, 0, 0, 0, 2, 0, 0, 0, b'a', b'b', 0]);
    }

    #[test]
    fn an_empty_array_of_8_byte_elements_still_pads_to_8() {
        // The specification's own case: the length is 0, and the padding to the first element is
        // there even though no element follows.
        let mut w = Writer::new();
        w.u8(1);
        w.value(&Value::Array(Type::I64, Vec::new())).unwrap();
        assert_eq!(w.buf, [1, 0, 0, 0, 0, 0, 0, 0]);
        let mut r = Reader::new(&w.buf, false);
        assert_eq!(r.u8().unwrap(), 1);
        assert_eq!(
            r.value(&Type::Array(Box::new(Type::I64))).unwrap(),
            Value::Array(Type::I64, Vec::new())
        );
        assert!(r.at_end());
    }

    #[test]
    fn a_variant_holding_a_string_array() {
        let v = Value::variant(Value::strings(&["A", "B"]));
        assert_eq!(
            written(&v),
            [
                2, b'a', b's', 0, // signature "as"
                14, 0, 0, 0, // array length: "A" with its padding to 4, then "B" (8 + 6)
                1, 0, 0, 0, b'A', 0, 0, 0, // "A" and padding to 4
                1, 0, 0, 0, b'B', 0, // "B"
            ]
        );
        round_trip(v);
    }

    #[test]
    fn every_type_survives_a_round_trip() {
        round_trip(Value::Struct(vec![
            Value::Byte(1),
            Value::Bool(true),
            Value::I16(-3),
            Value::U16(4),
            Value::I32(-5),
            Value::U32(6),
            Value::I64(-7),
            Value::U64(8),
            Value::F64(0.5),
            Value::str("тест"),
            Value::ObjPath("/a/b".into()),
            Value::Sig("a{sv}".into()),
            Value::variant(Value::Byte(9)),
            Value::property_map(vec![("k".into(), Value::I64(1))]),
            Value::Array(
                Type::Array(Box::new(Type::Byte)),
                vec![Value::Array(
                    Type::Byte,
                    vec![Value::Byte(1), Value::Byte(2)],
                )],
            ),
        ]));
    }

    #[test]
    fn big_endian_values_read_the_same() {
        // (u, s, x) written big-endian by hand: 0x01020304, "hi", -2.
        let bytes = [
            1, 2, 3, 4, 0, 0, 0, 2, b'h', b'i', 0, 0, 0, 0, 0, 0, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
            0xFF, 0xFF, 0xFE,
        ];
        let t = sig::parse_single("(usx)").unwrap();
        assert_eq!(
            Reader::new(&bytes, true).value(&t).unwrap(),
            Value::Struct(vec![
                Value::U32(0x0102_0304),
                Value::str("hi"),
                Value::I64(-2)
            ])
        );
    }

    #[test]
    fn broken_values_are_refused() {
        let cases: &[(&str, &[u8])] = &[
            ("b", &[2, 0, 0, 0]),                      // boolean 2
            ("s", &[3, 0, 0, 0, b'a', b'b']),          // runs out
            ("s", &[1, 0, 0, 0, b'a', 1]),             // no NUL at the end
            ("s", &[1, 0, 0, 0, 0xFF, 0]),             // not UTF-8
            ("s", &[2, 0, 0, 0, b'a', 0, 0]),          // NUL inside
            ("o", &[3, 0, 0, 0, b'a', b'/', b'b', 0]), // not a path
            ("g", &[1, b'z', 0]),                      // not a type
            ("v", &[2, b's', b's', 0]),                // two types in a variant
            ("ay", &[0xFF, 0xFF, 0xFF, 0x0F]),         // too long
            ("ay", &[9, 0, 0, 0, 1]),                  // past the end
            ("ai", &[3, 0, 0, 0, 1, 0, 0, 0]),         // element runs past the array
            ("(yy)", &[1, 2]),                         // fine, the control
            ("(yi)", &[1, 9, 0, 0, 1, 0, 0, 0]),       // padding not zero
        ];
        for (signature, bytes) in cases {
            let t = sig::parse_single(signature).unwrap();
            let result = Reader::new(bytes, false).value(&t);
            assert_eq!(
                result.is_ok(),
                *signature == "(yy)",
                "{signature} {bytes:?}"
            );
        }
    }

    #[test]
    fn deep_variants_are_refused() {
        // 70 variants, each holding the next: deeper than the 64 the specification allows.
        let mut bytes = Vec::new();
        for _ in 0..70 {
            bytes.extend_from_slice(&[1, b'v', 0]);
        }
        bytes.extend_from_slice(&[1, b'y', 0, 5]);
        assert!(Reader::new(&bytes, false).value(&Type::Variant).is_err());
    }

    #[test]
    fn a_byte_flood_hits_the_value_cap() {
        let n = MAX_VALUES + 1;
        let mut bytes = (n as u32).to_le_bytes().to_vec();
        bytes.resize(4 + n, 0);
        assert!(Reader::new(&bytes, false)
            .value(&Type::Array(Box::new(Type::Byte)))
            .is_err());
    }
}
