// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Type signatures: the strings like `a{sv}` that say what a message body holds (D-Bus
//! Specification, "Type System").

use crate::{Error, Result};

/// The longest signature the specification allows.
pub const MAX_SIGNATURE: usize = 255;

/// Arrays may nest 32 deep, and structs (dict entries count) 32 deep, by the specification.
const MAX_ARRAY_DEPTH: usize = 32;
const MAX_STRUCT_DEPTH: usize = 32;

/// One complete type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Type {
    Byte,
    Bool,
    I16,
    U16,
    I32,
    U32,
    I64,
    U64,
    F64,
    Str,
    ObjPath,
    Sig,
    UnixFd,
    Variant,
    Array(Box<Type>),
    Struct(Vec<Type>),
    /// An array of dict entries, `a{kv}`: the only place a dict entry may stand.
    Dict(Box<Type>, Box<Type>),
}

impl Type {
    /// The boundary a value of this type starts on, counted from the start of the message.
    pub fn alignment(&self) -> usize {
        match self {
            Type::Byte | Type::Sig | Type::Variant => 1,
            Type::I16 | Type::U16 => 2,
            Type::Bool | Type::I32 | Type::U32 | Type::Str | Type::ObjPath | Type::UnixFd => 4,
            Type::Array(_) | Type::Dict(..) => 4,
            Type::I64 | Type::U64 | Type::F64 | Type::Struct(_) => 8,
        }
    }

    /// Whether this is a basic type (one a dict entry's key may have).
    pub fn is_basic(&self) -> bool {
        !matches!(
            self,
            Type::Variant | Type::Array(_) | Type::Struct(_) | Type::Dict(..)
        )
    }

    /// Appends this type's signature.
    pub fn write_signature(&self, out: &mut String) {
        match self {
            Type::Byte => out.push('y'),
            Type::Bool => out.push('b'),
            Type::I16 => out.push('n'),
            Type::U16 => out.push('q'),
            Type::I32 => out.push('i'),
            Type::U32 => out.push('u'),
            Type::I64 => out.push('x'),
            Type::U64 => out.push('t'),
            Type::F64 => out.push('d'),
            Type::Str => out.push('s'),
            Type::ObjPath => out.push('o'),
            Type::Sig => out.push('g'),
            Type::UnixFd => out.push('h'),
            Type::Variant => out.push('v'),
            Type::Array(t) => {
                out.push('a');
                t.write_signature(out);
            }
            Type::Struct(fields) => {
                out.push('(');
                for f in fields {
                    f.write_signature(out);
                }
                out.push(')');
            }
            Type::Dict(k, v) => {
                out.push_str("a{");
                k.write_signature(out);
                v.write_signature(out);
                out.push('}');
            }
        }
    }

    /// This type's signature.
    pub fn signature(&self) -> String {
        let mut s = String::new();
        self.write_signature(&mut s);
        s
    }
}

/// The complete types a signature lists, in order (a message body's signature lists several).
pub fn parse(signature: &str) -> Result<Vec<Type>> {
    if signature.len() > MAX_SIGNATURE {
        return Err(Error::Malformed("signature too long"));
    }
    let bytes = signature.as_bytes();
    let mut at = 0;
    let mut out = Vec::new();
    while at < bytes.len() {
        out.push(one(bytes, &mut at, 0, 0)?);
    }
    Ok(out)
}

/// A signature that must hold exactly one complete type (a variant's).
pub fn parse_single(signature: &str) -> Result<Type> {
    let mut types = parse(signature)?;
    if types.len() != 1 {
        return Err(Error::Malformed("not a single complete type"));
    }
    Ok(types.remove(0))
}

fn one(b: &[u8], at: &mut usize, arrays: usize, structs: usize) -> Result<Type> {
    let Some(&c) = b.get(*at) else {
        return Err(Error::Malformed("signature ends inside a type"));
    };
    *at += 1;
    Ok(match c {
        b'y' => Type::Byte,
        b'b' => Type::Bool,
        b'n' => Type::I16,
        b'q' => Type::U16,
        b'i' => Type::I32,
        b'u' => Type::U32,
        b'x' => Type::I64,
        b't' => Type::U64,
        b'd' => Type::F64,
        b's' => Type::Str,
        b'o' => Type::ObjPath,
        b'g' => Type::Sig,
        b'h' => Type::UnixFd,
        b'v' => Type::Variant,
        b'a' => {
            if arrays >= MAX_ARRAY_DEPTH {
                return Err(Error::Malformed("arrays nested too deep"));
            }
            if b.get(*at) == Some(&b'{') {
                *at += 1;
                if structs >= MAX_STRUCT_DEPTH {
                    return Err(Error::Malformed("structs nested too deep"));
                }
                let key = one(b, at, arrays + 1, structs + 1)?;
                if !key.is_basic() {
                    return Err(Error::Malformed("dict key is not a basic type"));
                }
                let value = one(b, at, arrays + 1, structs + 1)?;
                if b.get(*at) != Some(&b'}') {
                    return Err(Error::Malformed("dict entry is not two types"));
                }
                *at += 1;
                Type::Dict(Box::new(key), Box::new(value))
            } else {
                Type::Array(Box::new(one(b, at, arrays + 1, structs)?))
            }
        }
        b'(' => {
            if structs >= MAX_STRUCT_DEPTH {
                return Err(Error::Malformed("structs nested too deep"));
            }
            let mut fields = Vec::new();
            loop {
                match b.get(*at) {
                    Some(b')') => {
                        *at += 1;
                        break;
                    }
                    Some(_) => fields.push(one(b, at, arrays, structs + 1)?),
                    None => return Err(Error::Malformed("struct not closed")),
                }
            }
            if fields.is_empty() {
                return Err(Error::Malformed("empty struct"));
            }
            Type::Struct(fields)
        }
        _ => return Err(Error::Malformed("unknown type code in signature")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signatures_read_back_as_written() {
        for s in [
            "",
            "y",
            "sa{sv}as",
            "(ii)",
            "a(oa{sv})",
            "a{oa{sa{sv}}}",
            "aay",
            "v",
        ] {
            let types = parse(s).unwrap();
            let again: String = types.iter().map(Type::signature).collect();
            assert_eq!(again, s);
        }
    }

    #[test]
    fn invalid_signatures_are_refused() {
        for s in [
            "a", "(", "()", "(i", "a{vs}", "a{s}", "a{sss}", "{sv}", "z", ")", "a{s(i}",
        ] {
            assert!(parse(s).is_err(), "{s} was accepted");
        }
        // 33 arrays deep, 33 structs deep, and longer than 255.
        assert!(parse(&"a".repeat(33).chars().chain(['y']).collect::<String>()).is_err());
        assert!(parse(&"a".repeat(32).chars().chain(['y']).collect::<String>()).is_ok());
        let structs = format!("{}y{}", "(".repeat(33), ")".repeat(33));
        assert!(parse(&structs).is_err());
        assert!(parse(&"y".repeat(256)).is_err());
    }

    #[test]
    fn a_variant_holds_one_complete_type() {
        assert_eq!(
            parse_single("as").unwrap(),
            Type::Array(Box::new(Type::Str))
        );
        assert!(parse_single("ss").is_err());
        assert!(parse_single("").is_err());
    }
}
