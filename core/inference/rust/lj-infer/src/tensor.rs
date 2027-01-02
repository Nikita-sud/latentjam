// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Tensors: an owned [`Tensor`] and a borrowed [`TensorView`] for inputs.

use crate::error::{Error, Result};
use crate::proto::TensorProto;

/// Element types the engine can hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DType {
    F32,
    F16,
    I64,
    I32,
    U8,
    I8,
    Bool,
}

impl DType {
    /// The ONNX `TensorProto.DataType` code, or `None` for types this engine does not hold.
    pub(crate) fn from_onnx(code: i32) -> Option<DType> {
        Some(match code {
            1 => DType::F32,
            2 => DType::U8,
            3 => DType::I8,
            6 => DType::I32,
            7 => DType::I64,
            9 => DType::Bool,
            10 => DType::F16,
            _ => return None,
        })
    }

    pub(crate) fn onnx_name(code: i32) -> &'static str {
        match code {
            0 => "UNDEFINED",
            1 => "FLOAT",
            2 => "UINT8",
            3 => "INT8",
            4 => "UINT16",
            5 => "INT16",
            6 => "INT32",
            7 => "INT64",
            8 => "STRING",
            9 => "BOOL",
            10 => "FLOAT16",
            11 => "DOUBLE",
            12 => "UINT32",
            13 => "UINT64",
            16 => "BFLOAT16",
            _ => "another type",
        }
    }

    /// Bytes per element.
    pub fn size(self) -> usize {
        match self {
            DType::F32 | DType::I32 => 4,
            DType::I64 => 8,
            DType::F16 => 2,
            DType::U8 | DType::I8 | DType::Bool => 1,
        }
    }
}

/// Owned element storage.
#[derive(Debug, Clone, PartialEq)]
pub enum Data {
    F32(Vec<f32>),
    /// IEEE half precision, kept as raw bits.
    F16(Vec<u16>),
    I64(Vec<i64>),
    I32(Vec<i32>),
    U8(Vec<u8>),
    I8(Vec<i8>),
    Bool(Vec<bool>),
}

impl Data {
    pub fn dtype(&self) -> DType {
        match self {
            Data::F32(_) => DType::F32,
            Data::F16(_) => DType::F16,
            Data::I64(_) => DType::I64,
            Data::I32(_) => DType::I32,
            Data::U8(_) => DType::U8,
            Data::I8(_) => DType::I8,
            Data::Bool(_) => DType::Bool,
        }
    }

    pub fn len(&self) -> usize {
        match self {
            Data::F32(v) => v.len(),
            Data::F16(v) => v.len(),
            Data::I64(v) => v.len(),
            Data::I32(v) => v.len(),
            Data::U8(v) => v.len(),
            Data::I8(v) => v.len(),
            Data::Bool(v) => v.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// An owned tensor: a shape and row-major (C order) data.
#[derive(Debug, Clone, PartialEq)]
pub struct Tensor {
    pub shape: Vec<usize>,
    pub data: Data,
}

/// Borrowed element storage for inputs.
#[derive(Debug, Clone, Copy)]
pub enum ViewData<'a> {
    F32(&'a [f32]),
    I64(&'a [i64]),
    I32(&'a [i32]),
    U8(&'a [u8]),
    I8(&'a [i8]),
    Bool(&'a [bool]),
}

/// A borrowed tensor, used to pass inputs without copying them first.
#[derive(Debug, Clone, Copy)]
pub struct TensorView<'a> {
    pub shape: &'a [usize],
    pub data: ViewData<'a>,
}

impl<'a> TensorView<'a> {
    pub fn f32(shape: &'a [usize], data: &'a [f32]) -> Self {
        TensorView {
            shape,
            data: ViewData::F32(data),
        }
    }
    pub fn i64(shape: &'a [usize], data: &'a [i64]) -> Self {
        TensorView {
            shape,
            data: ViewData::I64(data),
        }
    }
    pub fn i32(shape: &'a [usize], data: &'a [i32]) -> Self {
        TensorView {
            shape,
            data: ViewData::I32(data),
        }
    }
    pub fn u8(shape: &'a [usize], data: &'a [u8]) -> Self {
        TensorView {
            shape,
            data: ViewData::U8(data),
        }
    }
    pub fn i8(shape: &'a [usize], data: &'a [i8]) -> Self {
        TensorView {
            shape,
            data: ViewData::I8(data),
        }
    }
    pub fn bool(shape: &'a [usize], data: &'a [bool]) -> Self {
        TensorView {
            shape,
            data: ViewData::Bool(data),
        }
    }

    pub fn dtype(&self) -> DType {
        match self.data {
            ViewData::F32(_) => DType::F32,
            ViewData::I64(_) => DType::I64,
            ViewData::I32(_) => DType::I32,
            ViewData::U8(_) => DType::U8,
            ViewData::I8(_) => DType::I8,
            ViewData::Bool(_) => DType::Bool,
        }
    }

    pub(crate) fn len(&self) -> usize {
        match self.data {
            ViewData::F32(v) => v.len(),
            ViewData::I64(v) => v.len(),
            ViewData::I32(v) => v.len(),
            ViewData::U8(v) => v.len(),
            ViewData::I8(v) => v.len(),
            ViewData::Bool(v) => v.len(),
        }
    }
}

impl Tensor {
    pub fn new(shape: Vec<usize>, data: Data) -> Result<Tensor> {
        let n = numel(&shape)?;
        if n != data.len() {
            return Err(Error::Invalid(format!(
                "shape {shape:?} holds {n} elements but {} were given",
                data.len()
            )));
        }
        Ok(Tensor { shape, data })
    }

    pub fn from_f32(shape: Vec<usize>, v: Vec<f32>) -> Result<Tensor> {
        Tensor::new(shape, Data::F32(v))
    }

    pub fn from_i64(shape: Vec<usize>, v: Vec<i64>) -> Result<Tensor> {
        Tensor::new(shape, Data::I64(v))
    }

    pub fn dtype(&self) -> DType {
        self.data.dtype()
    }

    pub fn len(&self) -> usize {
        self.data.len()
    }

    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }

    pub fn as_f32(&self) -> Option<&[f32]> {
        match &self.data {
            Data::F32(v) => Some(v),
            _ => None,
        }
    }
    pub fn as_i64(&self) -> Option<&[i64]> {
        match &self.data {
            Data::I64(v) => Some(v),
            _ => None,
        }
    }
    pub fn as_u8(&self) -> Option<&[u8]> {
        match &self.data {
            Data::U8(v) => Some(v),
            _ => None,
        }
    }
    pub fn as_i8(&self) -> Option<&[i8]> {
        match &self.data {
            Data::I8(v) => Some(v),
            _ => None,
        }
    }
    pub fn as_i32(&self) -> Option<&[i32]> {
        match &self.data {
            Data::I32(v) => Some(v),
            _ => None,
        }
    }
    pub fn as_bool(&self) -> Option<&[bool]> {
        match &self.data {
            Data::Bool(v) => Some(v),
            _ => None,
        }
    }

    /// An owned copy of a view.
    pub fn from_view(v: &TensorView) -> Tensor {
        let data = match v.data {
            ViewData::F32(d) => Data::F32(d.to_vec()),
            ViewData::I64(d) => Data::I64(d.to_vec()),
            ViewData::I32(d) => Data::I32(d.to_vec()),
            ViewData::U8(d) => Data::U8(d.to_vec()),
            ViewData::I8(d) => Data::I8(d.to_vec()),
            ViewData::Bool(d) => Data::Bool(d.to_vec()),
        };
        Tensor {
            shape: v.shape.to_vec(),
            data,
        }
    }

    /// Element values as i64, for shape-like inputs (axes, pads, shapes, indices).
    pub(crate) fn to_i64_vec(&self) -> Result<Vec<i64>> {
        Ok(match &self.data {
            Data::I64(v) => v.clone(),
            Data::I32(v) => v.iter().map(|&x| i64::from(x)).collect(),
            Data::U8(v) => v.iter().map(|&x| i64::from(x)).collect(),
            Data::I8(v) => v.iter().map(|&x| i64::from(x)).collect(),
            _ => {
                return Err(Error::Runtime(format!(
                    "expected an integer tensor, got {:?}",
                    self.dtype()
                )))
            }
        })
    }

    /// The single value of a one-element float tensor.
    pub(crate) fn scalar_f32(&self) -> Result<f32> {
        match &self.data {
            Data::F32(v) if v.len() == 1 => Ok(v[0]),
            _ => Err(Error::Runtime(format!(
                "expected a single float, got {:?} {:?}",
                self.dtype(),
                self.shape
            ))),
        }
    }

    /// Decodes an ONNX initializer. `limit` caps the element count (the file length bounds it).
    pub(crate) fn from_proto(t: &TensorProto) -> Result<Tensor> {
        let dt = DType::from_onnx(t.data_type).ok_or_else(|| {
            Error::Unsupported(format!(
                "tensor {:?} has data type {} ({})",
                t.name,
                DType::onnx_name(t.data_type),
                t.data_type
            ))
        })?;
        if t.external {
            return Err(Error::Unsupported(format!(
                "tensor {:?} stores its data in an external file",
                t.name
            )));
        }
        if t.has_strings {
            return Err(Error::Unsupported(format!(
                "tensor {:?} holds strings",
                t.name
            )));
        }
        let mut shape = Vec::with_capacity(t.dims.len());
        for &d in &t.dims {
            if d < 0 {
                return Err(Error::Parse(format!(
                    "tensor {:?} has a negative dimension",
                    t.name
                )));
            }
            shape.push(d as usize);
        }
        let n = numel(&shape)?;
        let bad = |what: &str, got: usize| {
            Error::Parse(format!(
                "tensor {:?}: shape {:?} needs {n} elements, {what} holds {got}",
                t.name, shape
            ))
        };
        let data = if let Some(raw) = &t.raw_data {
            if n.checked_mul(dt.size()) != Some(raw.len()) {
                return Err(bad("raw_data", raw.len() / dt.size().max(1)));
            }
            match dt {
                DType::F32 => Data::F32(
                    raw.as_chunks::<4>()
                        .0
                        .iter()
                        .map(|c| f32::from_le_bytes(*c))
                        .collect(),
                ),
                DType::F16 => Data::F16(
                    raw.as_chunks::<2>()
                        .0
                        .iter()
                        .map(|c| u16::from_le_bytes(*c))
                        .collect(),
                ),
                DType::I64 => Data::I64(
                    raw.as_chunks::<8>()
                        .0
                        .iter()
                        .map(|c| i64::from_le_bytes(*c))
                        .collect(),
                ),
                DType::I32 => Data::I32(
                    raw.as_chunks::<4>()
                        .0
                        .iter()
                        .map(|c| i32::from_le_bytes(*c))
                        .collect(),
                ),
                DType::U8 => Data::U8(raw.clone()),
                DType::I8 => Data::I8(raw.iter().map(|&b| b as i8).collect()),
                DType::Bool => Data::Bool(raw.iter().map(|&b| b != 0).collect()),
            }
        } else {
            match dt {
                DType::F32 => {
                    if t.float_data.len() != n {
                        return Err(bad("float_data", t.float_data.len()));
                    }
                    Data::F32(t.float_data.clone())
                }
                DType::I64 => {
                    if t.int64_data.len() != n {
                        return Err(bad("int64_data", t.int64_data.len()));
                    }
                    Data::I64(t.int64_data.clone())
                }
                _ => {
                    if t.int32_data.len() != n {
                        return Err(bad("int32_data", t.int32_data.len()));
                    }
                    let v = &t.int32_data;
                    match dt {
                        DType::I32 => Data::I32(v.iter().map(|&x| x as i32).collect()),
                        DType::U8 => Data::U8(v.iter().map(|&x| x as u8).collect()),
                        DType::I8 => Data::I8(v.iter().map(|&x| x as i8).collect()),
                        DType::Bool => Data::Bool(v.iter().map(|&x| x != 0).collect()),
                        DType::F16 => Data::F16(v.iter().map(|&x| x as u16).collect()),
                        _ => unreachable!("handled above"),
                    }
                }
            }
        };
        Ok(Tensor { shape, data })
    }
}

/// Element count of a shape, failing on overflow.
pub(crate) fn numel(shape: &[usize]) -> Result<usize> {
    shape
        .iter()
        .try_fold(1usize, |a, &d| a.checked_mul(d))
        .ok_or_else(|| Error::Runtime(format!("shape {shape:?} is too large")))
}

/// IEEE half to single precision, exact.
pub fn f16_to_f32(h: u16) -> f32 {
    let sign = u32::from(h >> 15) << 31;
    let exp = u32::from((h >> 10) & 0x1f);
    let man = u32::from(h & 0x3ff);
    let bits = if exp == 0 {
        if man == 0 {
            sign
        } else {
            // Subnormal: normalise.
            let mut e: i32 = 0;
            let mut m = man;
            while m & 0x400 == 0 {
                m <<= 1;
                e -= 1;
            }
            let m = m & 0x3ff;
            sign | (((127 - 15 + 1 + e) as u32) << 23) | (m << 13)
        }
    } else if exp == 0x1f {
        sign | 0x7f80_0000 | (man << 13)
    } else {
        sign | ((exp + 127 - 15) << 23) | (man << 13)
    };
    f32::from_bits(bits)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_conversion() {
        assert_eq!(f16_to_f32(0x3c00), 1.0);
        assert_eq!(f16_to_f32(0xc000), -2.0);
        assert_eq!(f16_to_f32(0x7bff), 65504.0);
        assert_eq!(f16_to_f32(0x0001), 5.960_464_5e-8);
        assert_eq!(f16_to_f32(0x03ff), 6.097_555e-5);
        assert_eq!(f16_to_f32(0x0400), 6.103_515_6e-5);
        assert!(f16_to_f32(0x7e00).is_nan());
        assert_eq!(f16_to_f32(0xfc00), f32::NEG_INFINITY);
        assert_eq!(f16_to_f32(0x8000).to_bits(), 0x8000_0000);
    }

    #[test]
    fn proto_sizes_checked() {
        let mut t = TensorProto {
            data_type: 1,
            dims: vec![2, 3],
            ..Default::default()
        };
        t.raw_data = Some(vec![0; 23]);
        assert!(Tensor::from_proto(&t).is_err());
        t.raw_data = Some(vec![0; 24]);
        assert_eq!(Tensor::from_proto(&t).unwrap().len(), 6);
        t.dims = vec![i64::MAX, 4];
        assert!(Tensor::from_proto(&t).is_err());
        t.dims = vec![-1];
        assert!(Tensor::from_proto(&t).is_err());
    }
}
