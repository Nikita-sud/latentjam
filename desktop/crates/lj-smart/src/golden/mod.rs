// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! TEST SUPPORT: readers of the SMART golden data, the Kotlin engine's own output for 1,468 calls
//! over synthetic libraries (`SmartGoldenExport`, see the folder's README), which the port is
//! checked against. Library code so that tests and tools share it; the app never calls it.
//!
//! The folder is `$LJ_SMART_GOLDEN`, else `$HOME/Documents/LJ/smart-golden-2026-12-15`; tests skip
//! when it is absent. Nothing here writes into it.
//!
//! Every reader is strict: a missing, unknown or mistyped field, a short file or a record out of
//! order is an error naming the file and line, so a change of the export's format is noticed.
//! `out/calls.jsonl` and the other outputs are streamed scenario by scenario ([`GoldenStream`]).

pub mod artist_adapter;
pub mod inputs;
pub mod journey_check;
pub mod json;
pub mod model;
pub mod sha256;
pub mod stream;

use std::fmt;
use std::path::{Component, Path, PathBuf};

pub use inputs::{RawPlaylist, TextEncoderData, VectorFile};
pub use model::{
    Call, CallKind, CallOutput, FileRef, PersonalInputs, Queue, QueueLabel, QueuePick, Scenario,
    ScenarioKind, SmartHistoryEvent, Trace, TraceCandidate, TrackDescriptor, Via,
};
pub use stream::{GoldenStream, ResolvedCall, ScenarioReplay};

/// The environment variable naming the golden folder.
pub const GOLDEN_ENV: &str = "LJ_SMART_GOLDEN";

/// The folder's default place under the home folder.
pub const DEFAULT_RELATIVE: &str = "Documents/LJ/smart-golden-2026-12-15";

/// What went wrong reading the golden: the file (relative to the folder), the line when it is a
/// line format, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoldenError {
    /// The file, relative to the golden folder.
    pub file: String,
    /// 1-based line, for line formats.
    pub line: Option<usize>,
    /// What was wrong.
    pub message: String,
}

impl GoldenError {
    /// An error in `file`.
    pub fn new(file: impl Into<String>, message: impl Into<String>) -> GoldenError {
        GoldenError {
            file: file.into(),
            line: None,
            message: message.into(),
        }
    }

    /// An error on `line` of `file`.
    pub fn at(file: impl Into<String>, line: usize, message: impl Into<String>) -> GoldenError {
        GoldenError {
            file: file.into(),
            line: Some(line),
            message: message.into(),
        }
    }
}

impl fmt::Display for GoldenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.line {
            Some(line) => write!(f, "{}:{line}: {}", self.file, self.message),
            None => write!(f, "{}: {}", self.file, self.message),
        }
    }
}

impl std::error::Error for GoldenError {}

/// Result of a golden read.
pub type Result<T> = std::result::Result<T, GoldenError>;

/// The golden folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Golden {
    root: PathBuf,
}

impl Golden {
    /// The folder at `root` (not checked).
    pub fn at(root: impl Into<PathBuf>) -> Golden {
        Golden { root: root.into() }
    }

    /// `$LJ_SMART_GOLDEN`, else `$HOME/Documents/LJ/smart-golden-2026-12-15`; `None` when that
    /// folder has no `out/scenarios.jsonl` (tests then skip).
    pub fn locate() -> Option<Golden> {
        let root = match std::env::var_os(GOLDEN_ENV) {
            Some(p) if !p.is_empty() => PathBuf::from(p),
            _ => {
                let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))?;
                PathBuf::from(home).join(DEFAULT_RELATIVE)
            }
        };
        root.join("out")
            .join("scenarios.jsonl")
            .is_file()
            .then_some(Golden { root })
    }

    /// The folder.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// `relative` inside the folder; a path that is absolute or climbs out is an error.
    pub fn path(&self, relative: &str) -> Result<PathBuf> {
        let p = Path::new(relative);
        if relative.is_empty()
            || !p
                .components()
                .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
        {
            return Err(GoldenError::new(
                relative,
                "not a path inside the golden folder",
            ));
        }
        Ok(self.root.join(p))
    }
}
