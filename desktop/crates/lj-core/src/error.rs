// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

use std::fmt;

/// One error type for the whole core, so the player can record any failure as text without caring
/// which crate it came from.
#[derive(Debug)]
pub enum Error {
    Io(std::io::Error),
    /// The file is fine but we cannot play or read this format yet.
    Unsupported(String),
    /// The file is broken or the decoder failed.
    Decode(String),
    /// The sound device failed or went away.
    Device(String),
    /// A stored file (folder list, cache) could not be parsed.
    Format(String),
}

pub type Result<T> = std::result::Result<T, Error>;

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(e) => write!(f, "{e}"),
            Error::Unsupported(m) => write!(f, "{m}"),
            Error::Decode(m) => write!(f, "decode error: {m}"),
            Error::Device(m) => write!(f, "audio device error: {m}"),
            Error::Format(m) => write!(f, "bad stored data: {m}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e)
    }
}
