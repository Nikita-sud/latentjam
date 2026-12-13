// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Platforms with neither Unix nor Windows paths: only Unicode paths can be stored.

use std::ffi::{OsStr, OsString};

pub fn encode(s: &OsStr) -> String {
    let mut out = String::new();
    super::push_escaped_str(&mut out, &s.to_string_lossy());
    out
}

pub fn decode(text: &str) -> Option<OsString> {
    super::from_plain(&text.replace("%25", "%"))
}
