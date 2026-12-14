// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Windows paths are UTF-16 that may hold unpaired surrogates. The rules themselves are in
// `wide.rs`, where every OS can test them; this file only converts.

use std::ffi::{OsStr, OsString};
use std::os::windows::ffi::{OsStrExt, OsStringExt};

use super::wide;

pub fn encode(s: &OsStr) -> String {
    wide::encode(s.encode_wide())
}

pub fn decode(text: &str) -> Option<OsString> {
    wide::decode(text).map(|units| OsString::from_wide(&units))
}

pub fn key(s: &OsStr) -> String {
    let units: Vec<u16> = s.encode_wide().collect();
    wide::encode(wide::key_units(&units))
}
