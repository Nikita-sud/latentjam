// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Values of the D-Bus type system, as messages carry them.

use crate::sig::Type;

/// One value. Arrays and dicts carry their element type so an empty one still has a signature.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Byte(u8),
    Bool(bool),
    I16(i16),
    U16(u16),
    I32(i32),
    U32(u32),
    I64(i64),
    U64(u64),
    F64(f64),
    Str(String),
    ObjPath(String),
    Sig(String),
    UnixFd(u32),
    Variant(Box<Value>),
    Array(Type, Vec<Value>),
    Struct(Vec<Value>),
    Dict(Type, Type, Vec<(Value, Value)>),
}

impl Value {
    /// This value's type.
    pub fn value_type(&self) -> Type {
        match self {
            Value::Byte(_) => Type::Byte,
            Value::Bool(_) => Type::Bool,
            Value::I16(_) => Type::I16,
            Value::U16(_) => Type::U16,
            Value::I32(_) => Type::I32,
            Value::U32(_) => Type::U32,
            Value::I64(_) => Type::I64,
            Value::U64(_) => Type::U64,
            Value::F64(_) => Type::F64,
            Value::Str(_) => Type::Str,
            Value::ObjPath(_) => Type::ObjPath,
            Value::Sig(_) => Type::Sig,
            Value::UnixFd(_) => Type::UnixFd,
            Value::Variant(_) => Type::Variant,
            Value::Array(t, _) => Type::Array(Box::new(t.clone())),
            Value::Struct(fields) => Type::Struct(fields.iter().map(Value::value_type).collect()),
            Value::Dict(k, v, _) => Type::Dict(Box::new(k.clone()), Box::new(v.clone())),
        }
    }

    /// A string.
    pub fn str(s: impl Into<String>) -> Value {
        Value::Str(s.into())
    }

    /// A variant holding `v`.
    pub fn variant(v: Value) -> Value {
        Value::Variant(Box::new(v))
    }

    /// An array of strings (`as`).
    pub fn strings<S: AsRef<str>>(items: &[S]) -> Value {
        Value::Array(
            Type::Str,
            items.iter().map(|s| Value::str(s.as_ref())).collect(),
        )
    }

    /// A dictionary of names to variants (`a{sv}`), the shape of property maps.
    pub fn property_map(entries: Vec<(String, Value)>) -> Value {
        Value::Dict(
            Type::Str,
            Type::Variant,
            entries
                .into_iter()
                .map(|(k, v)| (Value::Str(k), Value::variant(v)))
                .collect(),
        )
    }

    /// The text of a string, object path or signature.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) | Value::ObjPath(s) | Value::Sig(s) => Some(s),
            _ => None,
        }
    }

    /// What a variant holds; any other value as itself.
    pub fn unwrap_variant(&self) -> &Value {
        match self {
            Value::Variant(v) => v.unwrap_variant(),
            other => other,
        }
    }

    /// The entry of an `a{s…}` dictionary under `key`.
    pub fn dict_get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Dict(_, _, entries) => entries
                .iter()
                .find(|(k, _)| k.as_str() == Some(key))
                .map(|(_, v)| v),
            _ => None,
        }
    }
}

/// The signature of a list of values (a message body).
pub fn signature_of(values: &[Value]) -> String {
    let mut s = String::new();
    for v in values {
        v.value_type().write_signature(&mut s);
    }
    s
}

/// Whether `path` is a valid object path: `/`, or `/`-separated non-empty elements of
/// `[A-Za-z0-9_]`, with no trailing `/`.
pub fn is_object_path(path: &str) -> bool {
    if path == "/" {
        return true;
    }
    let Some(rest) = path.strip_prefix('/') else {
        return false;
    };
    rest.split('/')
        .all(|e| !e.is_empty() && e.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn object_paths_follow_the_specification() {
        for ok in ["/", "/org/mpris/MediaPlayer2", "/a_b/C9"] {
            assert!(is_object_path(ok), "{ok}");
        }
        for bad in ["", "org", "/org/", "//", "/a-b", "/a//b", "/ä"] {
            assert!(!is_object_path(bad), "{bad}");
        }
    }

    #[test]
    fn empty_containers_still_have_a_signature() {
        let v = Value::property_map(Vec::new());
        assert_eq!(v.value_type().signature(), "a{sv}");
        assert_eq!(
            signature_of(&[Value::str("x"), v, Value::strings::<&str>(&[])]),
            "sa{sv}as"
        );
    }
}
