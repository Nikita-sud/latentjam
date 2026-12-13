// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Windows paths are UTF-16 that may hold unpaired surrogates: keep real characters, escape a lone
// surrogate as %uXXXX.

use std::ffi::{OsStr, OsString};
use std::os::windows::ffi::{OsStrExt, OsStringExt};

pub fn encode(s: &OsStr) -> String {
    let mut out = String::new();
    for r in char::decode_utf16(s.encode_wide()) {
        match r {
            Ok(c) => super::push_escaped_str(&mut out, c.encode_utf8(&mut [0; 4])),
            Err(e) => out.push_str(&format!("%u{:04X}", e.unpaired_surrogate())),
        }
    }
    out
}

pub fn decode(text: &str) -> Option<OsString> {
    let mut units: Vec<u16> = Vec::with_capacity(text.len());
    let mut rest = text;
    while let Some(pos) = rest.find('%') {
        units.extend(rest[..pos].encode_utf16());
        let tail = &rest[pos + 1..];
        if let Some(hex) = tail.strip_prefix('u') {
            units.push(u16::from_str_radix(hex.get(..4)?, 16).ok()?);
            rest = &hex[4..];
        } else {
            let b = u8::from_str_radix(tail.get(..2)?, 16).ok()?;
            units.push(u16::from(b));
            rest = &tail[2..];
        }
    }
    units.extend(rest.encode_utf16());
    Some(OsString::from_wide(&units))
}
