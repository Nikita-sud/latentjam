// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

use std::fmt;
use std::io;

/// What the history's operations can fail with.
#[derive(Debug)]
pub enum Error {
    /// The store could not read or write (the Kotlin stores' `IllegalStateException` / `IOException`).
    Io(io::Error),
    /// A merge would hold more listens than allowed (Kotlin's `IllegalArgumentException`); nothing
    /// was written.
    TooManyEvents { held: usize, max: usize },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(error) => write!(f, "listening history storage failed: {error}"),
            Error::TooManyEvents { held, max } => write!(
                f,
                "Merged listening history holds {held} events, more than the {max} allowed"
            ),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Io(error) => Some(error),
            Error::TooManyEvents { .. } => None,
        }
    }
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Error::Io(error)
    }
}

pub type Result<T> = std::result::Result<T, Error>;
