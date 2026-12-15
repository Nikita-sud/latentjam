// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The storage half of `LibraryLayout.kt` (`core/smart/.../smart/cluster`): how a layout is kept
//! in an `IndexStore` (one uniform vector width per snapshot, here two floats).
//!
//! Under the version [`cache_version`] each track is the entry
//! `"\u{0}lj-layout-track:<length>:<id>"` (the id's length in UTF-16 code units, as Kotlin's
//! `String.length`) with its `(x, y)`, and the content fingerprint is the entry
//! `"\u{0}lj-layout-meta:fingerprint"` holding the fingerprint as two finite floats (iOS drops
//! non-finite rows on decode; the finite-pattern codec keeps all 63 bits). The store itself (the
//! IndexStore file) is the caller's: [`layout_entries`] gives what to save, [`load_stored_layout`]
//! reads it back.

use std::collections::HashMap;
use std::fmt;

use super::library_layout::{
    cache_version, is_usable_layout_position, LayoutPoint, StoredLibraryLayout,
    EXPERIMENTAL_BACKEND, VERSION,
};

/// `STORED_TRACK_PREFIX`.
pub const STORED_TRACK_PREFIX: &str = "\u{0}lj-layout-track:";
/// `STORED_FINGERPRINT_KEY`.
pub const STORED_FINGERPRINT_KEY: &str = "\u{0}lj-layout-meta:fingerprint";
const POSITIVE_FINITE_PATTERN_COUNT: i64 = 0x7f80_0000;
const FINITE_PATTERN_COUNT: i64 = 0xff00_0000;
const FLOAT_SIGN_BIT: i64 = 0x8000_0000;
const UNSIGNED_INT_MASK: i64 = 0xffff_ffff;

/// A layout point that cannot be stored (the Kotlin `require` in `saveLayoutEntries`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NonFiniteLayoutPosition {
    pub track_id: String,
}

impl fmt::Display for NonFiniteLayoutPosition {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Layout position for {} must be finite", self.track_id)
    }
}

impl std::error::Error for NonFiniteLayoutPosition {}

/// `storedTrackKey`.
pub fn stored_track_key(track_id: &str) -> String {
    format!(
        "{STORED_TRACK_PREFIX}{}:{track_id}",
        track_id.encode_utf16().count()
    )
}

/// `realTrackIdOrNull`: the track id inside a stored key, or `None` for any other key.
pub fn real_track_id(stored_id: &str) -> Option<&str> {
    let rest = stored_id.strip_prefix(STORED_TRACK_PREFIX)?;
    let length_end = rest.find(':')?;
    let expected_length: i32 = rest[..length_end].parse().ok()?;
    if expected_length < 0 {
        return None;
    }
    let real = &rest[length_end + 1..];
    (real.encode_utf16().count() == expected_length as usize).then_some(real)
}

fn finite_float_for_code(code: i64) -> f32 {
    assert!((0..FINITE_PATTERN_COUNT).contains(&code));
    let raw_bits = if code < POSITIVE_FINITE_PATTERN_COUNT {
        code
    } else {
        FLOAT_SIGN_BIT + code - POSITIVE_FINITE_PATTERN_COUNT
    };
    let value = f32::from_bits(raw_bits as u32);
    assert!(value.is_finite());
    value
}

fn finite_code(value: f32) -> Option<i64> {
    if !value.is_finite() {
        return None;
    }
    let raw_bits = i64::from(value.to_bits()) & UNSIGNED_INT_MASK;
    Some(if raw_bits < FLOAT_SIGN_BIT {
        raw_bits
    } else {
        POSITIVE_FINITE_PATTERN_COUNT + raw_bits - FLOAT_SIGN_BIT
    })
}

/// `encodeFingerprint`: a non-negative fingerprint as two finite floats.
///
/// # Panics
/// When `fingerprint` is negative ("Library vector fingerprints must be non-negative").
pub fn encode_fingerprint(fingerprint: i64) -> [f32; 2] {
    assert!(
        fingerprint >= 0,
        "Library vector fingerprints must be non-negative"
    );
    [
        finite_float_for_code(fingerprint / FINITE_PATTERN_COUNT),
        finite_float_for_code(fingerprint % FINITE_PATTERN_COUNT),
    ]
}

/// `decodeFingerprintOrNull`.
pub fn decode_fingerprint(vector: &[f32]) -> Option<i64> {
    if vector.len() != 2 {
        return None;
    }
    let high = finite_code(vector[0])?;
    let low = finite_code(vector[1])?;
    if high > i64::MAX / FINITE_PATTERN_COUNT {
        return None;
    }
    let prefix = high * FINITE_PATTERN_COUNT;
    if low > i64::MAX - prefix {
        return None;
    }
    Some(prefix + low)
}

/// `saveLayoutEntries`: the entries `IndexStore.saveLayout(points, fingerprint)` saves under
/// [`cache_version`], in the Kotlin `LinkedHashMap`'s order (a repeated id keeps its first slot
/// and its last position; the fingerprint entry last). `fingerprint = None` is the legacy
/// `saveLayout(points)`.
///
/// # Panics
/// When `fingerprint` is negative.
pub fn layout_entries(
    points: &[LayoutPoint],
    fingerprint: Option<i64>,
) -> Result<Vec<(String, [f32; 2])>, NonFiniteLayoutPosition> {
    let mut entries: Vec<(String, [f32; 2])> = Vec::with_capacity(points.len() + 1);
    let mut slot: HashMap<String, usize> = HashMap::with_capacity(points.len() + 1);
    let mut put = |entries: &mut Vec<(String, [f32; 2])>, key: String, value: [f32; 2]| {
        if let Some(&at) = slot.get(&key) {
            entries[at].1 = value;
        } else {
            slot.insert(key.clone(), entries.len());
            entries.push((key, value));
        }
    };
    for point in points {
        if !(point.x.is_finite() && point.y.is_finite()) {
            return Err(NonFiniteLayoutPosition {
                track_id: point.track_id.clone(),
            });
        }
        put(
            &mut entries,
            stored_track_key(&point.track_id),
            [point.x, point.y],
        );
    }
    if let Some(fingerprint) = fingerprint {
        put(
            &mut entries,
            STORED_FINGERPRINT_KEY.to_string(),
            encode_fingerprint(fingerprint),
        );
    }
    Ok(entries)
}

/// The decoding half of `loadStoredLayout` over the entries of one stored version: every valid
/// position (a warm start), and the fingerprint unless `legacy` (or malformed).
pub fn stored_layout_from_entries<'e>(
    entries: impl IntoIterator<Item = (&'e str, &'e [f32])>,
    legacy: bool,
) -> StoredLibraryLayout {
    let mut positions = HashMap::new();
    let mut fingerprint = None;
    for (stored_id, vector) in entries {
        if stored_id == STORED_FINGERPRINT_KEY {
            if !legacy {
                fingerprint = decode_fingerprint(vector);
            }
            continue;
        }
        let Some(real) = real_track_id(stored_id) else {
            continue;
        };
        if vector.len() == 2 {
            let position = [vector[0], vector[1]];
            if is_usable_layout_position(&position) {
                positions.insert(real.to_string(), position);
            }
        }
    }
    StoredLibraryLayout {
        positions,
        fingerprint,
    }
}

/// The entries of one IndexStore version: `(stored id, vector)`.
pub type StoredEntries = Vec<(String, Vec<f32>)>;

/// `IndexStore.loadStoredLayout()`: `load(version)` is the store's `load` (`None` for nothing
/// stored under that version). An old exact layout stays a warm start in an experimental build.
pub fn load_stored_layout(
    load: &mut dyn FnMut(&str) -> Option<StoredEntries>,
) -> StoredLibraryLayout {
    let current = load(cache_version()).unwrap_or_default();
    let legacy = current.is_empty() && EXPERIMENTAL_BACKEND;
    let stored = if legacy {
        load(VERSION).unwrap_or_default()
    } else {
        current
    };
    stored_layout_from_entries(
        stored.iter().map(|(id, v)| (id.as_str(), v.as_slice())),
        legacy,
    )
}

#[cfg(test)]
#[path = "library_layout_store_tests.rs"]
mod tests;
