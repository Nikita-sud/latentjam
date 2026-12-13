// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The crate's error type.

use std::fmt;

/// Everything that can go wrong while loading or running a model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The model bytes are not a well-formed ONNX protobuf (truncated, corrupt, sizes that do not fit).
    Parse(String),
    /// The model is well formed but uses something this engine does not implement: an operator, an
    /// attribute, a data type, an opset version.
    Unsupported(String),
    /// The graph is inconsistent: a value used before it is produced, two producers for one name, an
    /// attribute with an impossible value.
    Invalid(String),
    /// The caller's inputs do not match the model: unknown or missing names, wrong data type or shape.
    Input(String),
    /// An operator failed while running, e.g. shapes that cannot be broadcast.
    Runtime(String),
    /// Reading the model file failed.
    Io(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Parse(m) => write!(f, "malformed model: {m}"),
            Error::Unsupported(m) => write!(f, "unsupported: {m}"),
            Error::Invalid(m) => write!(f, "invalid model: {m}"),
            Error::Input(m) => write!(f, "bad input: {m}"),
            Error::Runtime(m) => write!(f, "run failed: {m}"),
            Error::Io(m) => write!(f, "i/o: {m}"),
        }
    }
}

impl std::error::Error for Error {}

/// Shorthand used throughout the crate.
pub type Result<T> = std::result::Result<T, Error>;

pub(crate) fn rt<T>(message: impl Into<String>) -> Result<T> {
    Err(Error::Runtime(message.into()))
}
