// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! A minimal protobuf wire-format reader and the few ONNX messages this engine needs.
//!
//! Only the fields the interpreter uses are decoded; every other field is skipped by wire type.
//! Every length read from the file is checked against the bytes that are actually left, so a
//! truncated or corrupt file returns an error instead of panicking or allocating absurd amounts.

use crate::error::{Error, Result};

fn perr<T>(m: impl Into<String>) -> Result<T> {
    Err(Error::Parse(m.into()))
}

/// Deepest message nesting accepted (graphs inside attributes inside graphs ...).
const MAX_DEPTH: u32 = 32;

/// A cursor over one protobuf message.
pub(crate) struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
}

/// One field: its number and its payload.
pub(crate) enum Value<'a> {
    Varint(u64),
    Fixed64(u64),
    Bytes(&'a [u8]),
    Fixed32(u32),
}

impl<'a> Reader<'a> {
    pub(crate) fn new(buf: &'a [u8]) -> Self {
        Reader { buf, pos: 0 }
    }

    fn varint(&mut self) -> Result<u64> {
        let mut v: u64 = 0;
        for shift in (0..64).step_by(7) {
            let Some(&b) = self.buf.get(self.pos) else {
                return perr("truncated varint");
            };
            self.pos += 1;
            v |= u64::from(b & 0x7f) << shift;
            if b & 0x80 == 0 {
                return Ok(v);
            }
        }
        perr("varint longer than 10 bytes")
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        if n > self.buf.len() - self.pos {
            return perr(format!(
                "field of {n} bytes runs past the end of its message"
            ));
        }
        let s = &self.buf[self.pos..self.pos + n];
        self.pos += n;
        Ok(s)
    }

    /// The next field, or `None` at the end of the message.
    pub(crate) fn next(&mut self) -> Result<Option<(u32, Value<'a>)>> {
        if self.pos >= self.buf.len() {
            return Ok(None);
        }
        let key = self.varint()?;
        let field = (key >> 3) as u32;
        if field == 0 || key >> 3 > u64::from(u32::MAX >> 3) {
            return perr("invalid field number");
        }
        let v = match key & 7 {
            0 => Value::Varint(self.varint()?),
            1 => {
                let b = self.take(8)?;
                Value::Fixed64(u64::from_le_bytes(b.try_into().unwrap_or([0; 8])))
            }
            2 => {
                let n = self.varint()?;
                let n = usize::try_from(n).map_err(|_| Error::Parse("length too large".into()))?;
                Value::Bytes(self.take(n)?)
            }
            5 => {
                let b = self.take(4)?;
                Value::Fixed32(u32::from_le_bytes(b.try_into().unwrap_or([0; 4])))
            }
            w => return perr(format!("unsupported wire type {w}")),
        };
        Ok(Some((field, v)))
    }
}

fn as_str(b: &[u8]) -> Result<String> {
    String::from_utf8(b.to_vec()).map_err(|_| Error::Parse("string is not UTF-8".into()))
}

fn as_varint(v: &Value) -> Result<u64> {
    match v {
        Value::Varint(x) => Ok(*x),
        _ => perr("expected a varint field"),
    }
}

fn as_bytes<'a>(v: &Value<'a>) -> Result<&'a [u8]> {
    match v {
        Value::Bytes(b) => Ok(b),
        _ => perr("expected a length-delimited field"),
    }
}

/// Appends a repeated varint field, packed or not.
fn push_varints(v: &Value, out: &mut Vec<i64>) -> Result<()> {
    match v {
        Value::Varint(x) => out.push(*x as i64),
        Value::Bytes(b) => {
            let mut r = Reader::new(b);
            // A packed varint takes at least one byte, so `b.len()` bounds the count.
            out.reserve(b.len().min(1 << 20));
            while r.pos < b.len() {
                out.push(r.varint()? as i64);
            }
        }
        _ => return perr("expected varints"),
    }
    Ok(())
}

/// Appends a repeated float field, packed or not.
fn push_floats(v: &Value, out: &mut Vec<f32>) -> Result<()> {
    match v {
        Value::Fixed32(x) => out.push(f32::from_bits(*x)),
        Value::Bytes(b) => {
            if b.len() % 4 != 0 {
                return perr("packed floats not a multiple of 4 bytes");
            }
            out.extend(b.as_chunks::<4>().0.iter().map(|c| f32::from_le_bytes(*c)));
        }
        _ => return perr("expected floats"),
    }
    Ok(())
}

fn push_doubles(v: &Value, out: &mut Vec<f64>) -> Result<()> {
    match v {
        Value::Fixed64(x) => out.push(f64::from_bits(*x)),
        Value::Bytes(b) => {
            if b.len() % 8 != 0 {
                return perr("packed doubles not a multiple of 8 bytes");
            }
            out.extend(b.as_chunks::<8>().0.iter().map(|c| f64::from_le_bytes(*c)));
        }
        _ => return perr("expected doubles"),
    }
    Ok(())
}

/// `onnx.TensorProto`, undecoded payload kept as borrowed slices / vectors.
#[derive(Debug, Default, Clone)]
pub(crate) struct TensorProto {
    pub name: String,
    pub dims: Vec<i64>,
    pub data_type: i32,
    pub raw_data: Option<Vec<u8>>,
    pub float_data: Vec<f32>,
    pub int32_data: Vec<i64>,
    pub int64_data: Vec<i64>,
    pub uint64_data: Vec<i64>,
    pub double_data: Vec<f64>,
    pub external: bool,
    pub has_strings: bool,
}

impl TensorProto {
    pub(crate) fn parse(b: &[u8]) -> Result<Self> {
        let mut t = TensorProto::default();
        let mut r = Reader::new(b);
        while let Some((f, v)) = r.next()? {
            match f {
                1 => push_varints(&v, &mut t.dims)?,
                2 => t.data_type = as_varint(&v)? as i32,
                4 => push_floats(&v, &mut t.float_data)?,
                5 => push_varints(&v, &mut t.int32_data)?,
                6 => t.has_strings = true,
                7 => push_varints(&v, &mut t.int64_data)?,
                8 => t.name = as_str(as_bytes(&v)?)?,
                9 => t.raw_data = Some(as_bytes(&v)?.to_vec()),
                10 => push_doubles(&v, &mut t.double_data)?,
                11 => push_varints(&v, &mut t.uint64_data)?,
                13 => t.external = true,
                14 if as_varint(&v)? == 1 => t.external = true,
                _ => {}
            }
        }
        Ok(t)
    }
}

/// Attribute payload kinds this engine accepts.
#[derive(Debug, Clone)]
pub(crate) enum AttrValue {
    Float(f32),
    Int(i64),
    String(Vec<u8>),
    Tensor(TensorProto),
    Floats(Vec<f32>),
    Ints(Vec<i64>),
    /// A list of strings (no operator here takes one).
    Strings,
    /// A graph, sparse tensor or other kind: kept only to report it by name.
    Other(i32),
}

#[derive(Debug, Clone)]
pub(crate) struct AttributeProto {
    pub name: String,
    pub value: AttrValue,
}

impl AttributeProto {
    fn parse(b: &[u8]) -> Result<Self> {
        let mut name = String::new();
        let mut ty: i32 = 0;
        let (mut f, mut i, mut s, mut t) = (None, None, None, None);
        let mut floats = Vec::new();
        let mut ints = Vec::new();
        let mut strings = 0usize;
        let mut other = false;
        let mut r = Reader::new(b);
        while let Some((field, v)) = r.next()? {
            match field {
                1 => name = as_str(as_bytes(&v)?)?,
                20 => ty = as_varint(&v)? as i32,
                2 => {
                    if let Value::Fixed32(x) = v {
                        f = Some(f32::from_bits(x));
                    } else {
                        return perr("attribute f is not fixed32");
                    }
                }
                3 => i = Some(as_varint(&v)? as i64),
                4 => s = Some(as_bytes(&v)?.to_vec()),
                5 => t = Some(TensorProto::parse(as_bytes(&v)?)?),
                7 => push_floats(&v, &mut floats)?,
                8 => push_varints(&v, &mut ints)?,
                9 => {
                    as_bytes(&v)?;
                    strings += 1;
                }
                6 | 10 | 11 | 14 | 22 | 23 => other = true,
                21 => {
                    return Err(Error::Unsupported(format!(
                        "attribute {name:?} refers to a function attribute"
                    )))
                }
                _ => {}
            }
        }
        let value = match ty {
            1 => AttrValue::Float(f.unwrap_or(0.0)),
            2 => AttrValue::Int(i.unwrap_or(0)),
            3 => AttrValue::String(s.unwrap_or_default()),
            4 => AttrValue::Tensor(
                t.ok_or_else(|| Error::Parse(format!("attribute {name:?} has no tensor")))?,
            ),
            6 => AttrValue::Floats(floats),
            7 => AttrValue::Ints(ints),
            8 => AttrValue::Strings,
            0 => {
                // Old writers leave `type` unset; infer it from the payload.
                if let Some(x) = f {
                    AttrValue::Float(x)
                } else if let Some(x) = i {
                    AttrValue::Int(x)
                } else if let Some(x) = s {
                    AttrValue::String(x)
                } else if let Some(x) = t {
                    AttrValue::Tensor(x)
                } else if !floats.is_empty() {
                    AttrValue::Floats(floats)
                } else if strings > 0 {
                    AttrValue::Strings
                } else if !ints.is_empty() || !other {
                    AttrValue::Ints(ints)
                } else {
                    AttrValue::Other(0)
                }
            }
            k => AttrValue::Other(k),
        };
        Ok(AttributeProto { name, value })
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct NodeProto {
    pub name: String,
    pub op_type: String,
    pub domain: String,
    pub inputs: Vec<String>,
    pub outputs: Vec<String>,
    pub attributes: Vec<AttributeProto>,
}

impl NodeProto {
    fn parse(b: &[u8]) -> Result<Self> {
        let mut n = NodeProto::default();
        let mut r = Reader::new(b);
        while let Some((f, v)) = r.next()? {
            match f {
                1 => n.inputs.push(as_str(as_bytes(&v)?)?),
                2 => n.outputs.push(as_str(as_bytes(&v)?)?),
                3 => n.name = as_str(as_bytes(&v)?)?,
                4 => n.op_type = as_str(as_bytes(&v)?)?,
                5 => n.attributes.push(AttributeProto::parse(as_bytes(&v)?)?),
                7 => n.domain = as_str(as_bytes(&v)?)?,
                _ => {}
            }
        }
        Ok(n)
    }
}

/// One dimension of a declared shape.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Dim {
    /// A fixed size.
    Fixed(usize),
    /// A named or unnamed dynamic size.
    Dynamic(String),
}

#[derive(Debug, Clone, Default)]
pub(crate) struct ValueInfoProto {
    pub name: String,
    pub elem_type: i32,
    pub shape: Option<Vec<Dim>>,
}

impl ValueInfoProto {
    fn parse(b: &[u8], depth: u32) -> Result<Self> {
        if depth > MAX_DEPTH {
            return perr("nesting too deep");
        }
        let mut vi = ValueInfoProto::default();
        let mut r = Reader::new(b);
        while let Some((f, v)) = r.next()? {
            match f {
                1 => vi.name = as_str(as_bytes(&v)?)?,
                2 => {
                    // TypeProto: tensor_type = 1
                    let mut tr = Reader::new(as_bytes(&v)?);
                    while let Some((tf, tv)) = tr.next()? {
                        if tf != 1 {
                            continue;
                        }
                        let mut rr = Reader::new(as_bytes(&tv)?);
                        while let Some((ef, ev)) = rr.next()? {
                            match ef {
                                1 => vi.elem_type = as_varint(&ev)? as i32,
                                2 => {
                                    let mut dims = Vec::new();
                                    let mut sr = Reader::new(as_bytes(&ev)?);
                                    while let Some((df, dv)) = sr.next()? {
                                        if df != 1 {
                                            continue;
                                        }
                                        let mut d = Dim::Dynamic(String::new());
                                        let mut dr = Reader::new(as_bytes(&dv)?);
                                        while let Some((xf, xv)) = dr.next()? {
                                            match xf {
                                                1 => {
                                                    let x = as_varint(&xv)? as i64;
                                                    d = if x >= 0 {
                                                        Dim::Fixed(x as usize)
                                                    } else {
                                                        Dim::Dynamic(String::new())
                                                    };
                                                }
                                                2 => d = Dim::Dynamic(as_str(as_bytes(&xv)?)?),
                                                _ => {}
                                            }
                                        }
                                        dims.push(d);
                                    }
                                    vi.shape = Some(dims);
                                }
                                _ => {}
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(vi)
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct GraphProto {
    pub nodes: Vec<NodeProto>,
    pub initializers: Vec<TensorProto>,
    pub inputs: Vec<ValueInfoProto>,
    pub outputs: Vec<ValueInfoProto>,
    /// Declared types and shapes of intermediate values (ONNX Runtime keeps them; its fusions
    /// read them).
    pub value_info: Vec<ValueInfoProto>,
    pub has_sparse: bool,
}

impl GraphProto {
    fn parse(b: &[u8]) -> Result<Self> {
        let mut g = GraphProto::default();
        let mut r = Reader::new(b);
        while let Some((f, v)) = r.next()? {
            match f {
                1 => g.nodes.push(NodeProto::parse(as_bytes(&v)?)?),
                5 => g.initializers.push(TensorProto::parse(as_bytes(&v)?)?),
                11 => g.inputs.push(ValueInfoProto::parse(as_bytes(&v)?, 1)?),
                12 => g.outputs.push(ValueInfoProto::parse(as_bytes(&v)?, 1)?),
                13 => g.value_info.push(ValueInfoProto::parse(as_bytes(&v)?, 1)?),
                15 => g.has_sparse = true,
                _ => {}
            }
        }
        Ok(g)
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct ModelProto {
    pub opsets: Vec<(String, i64)>,
    pub graph: GraphProto,
    pub has_functions: bool,
}

impl ModelProto {
    pub(crate) fn parse(b: &[u8]) -> Result<Self> {
        let mut m = ModelProto::default();
        let mut graph = None;
        let mut r = Reader::new(b);
        while let Some((f, v)) = r.next()? {
            match f {
                7 => graph = Some(GraphProto::parse(as_bytes(&v)?)?),
                8 => {
                    let mut domain = String::new();
                    let mut version = 0i64;
                    let mut rr = Reader::new(as_bytes(&v)?);
                    while let Some((of, ov)) = rr.next()? {
                        match of {
                            1 => domain = as_str(as_bytes(&ov)?)?,
                            2 => version = as_varint(&ov)? as i64,
                            _ => {}
                        }
                    }
                    m.opsets.push((domain, version));
                }
                25 => m.has_functions = true,
                _ => {}
            }
        }
        m.graph = graph.ok_or_else(|| Error::Parse("model has no graph".into()))?;
        Ok(m)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn varint_and_lengths() {
        // field 1 varint 150, field 2 bytes "ab"
        let b = [0x08, 0x96, 0x01, 0x12, 0x02, b'a', b'b'];
        let mut r = Reader::new(&b);
        match r.next().unwrap() {
            Some((1, Value::Varint(150))) => {}
            _ => panic!(),
        }
        match r.next().unwrap() {
            Some((2, Value::Bytes(x))) => assert_eq!(x, b"ab"),
            _ => panic!(),
        }
        assert!(r.next().unwrap().is_none());
        // length past the end
        let bad = [0x12, 0x05, b'a'];
        assert!(Reader::new(&bad).next().is_err());
        // endless varint
        let bad = [
            0x08, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x01,
        ];
        assert!(Reader::new(&bad).next().is_err());
    }

    #[test]
    fn packed_and_unpacked_repeated() {
        let mut out = Vec::new();
        push_varints(&Value::Bytes(&[0x01, 0x96, 0x01]), &mut out).unwrap();
        push_varints(&Value::Varint(7), &mut out).unwrap();
        assert_eq!(out, vec![1, 150, 7]);
        let mut f = Vec::new();
        push_floats(&Value::Bytes(&1.5f32.to_le_bytes()), &mut f).unwrap();
        push_floats(&Value::Fixed32(2.0f32.to_bits()), &mut f).unwrap();
        assert_eq!(f, vec![1.5, 2.0]);
        assert!(push_floats(&Value::Bytes(&[0, 0, 0]), &mut f).is_err());
    }
}
