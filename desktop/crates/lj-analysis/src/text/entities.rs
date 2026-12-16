// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The read-only MusicBrainz alias/relationship index (`MusicEntityIndex.kt`), layouts `LJENT2` and
//! `LJENT3`: names and aliases resolve to anonymous entity ids. Here it serves the artist
//! knowledge's facts (language, decade) for the trusted text.

use crate::bytes::SharedBytes;
use crate::unicode;

const HEADER_SIZE: usize = 24;
const BUCKETS: usize = 1 << 16;
const KEYS_OFFSET: usize = HEADER_SIZE + (BUCKETS + 1) * 4;
const KEY_SIZE: usize = 7;
const HASH_MASK: u64 = 0xffff_ffff_ffff;
const MAGIC: &[u8; 8] = b"LJENT2\0\0";
const MAGIC_COMPACT: &[u8; 8] = b"LJENT3\0\0";
const U24_LIMIT: u64 = 1 << 24;

/// A parsed entity index; reads its bytes in place.
#[derive(Debug, Clone)]
pub struct EntityIndex {
    bytes: SharedBytes,
    key_count: usize,
    value_count: usize,
    compact: bool,
    entity_count: u64,
}

fn u24(b: &[u8], at: usize) -> u32 {
    u32::from(b[at]) | (u32::from(b[at + 1]) << 8) | (u32::from(b[at + 2]) << 16)
}

fn u32le(b: &[u8], at: usize) -> u64 {
    u64::from(u24(b, at)) | (u64::from(b[at + 3]) << 24)
}

impl EntityIndex {
    /// `None` for a missing, corrupt or other-format asset (the Kotlin's `parse`).
    pub fn parse(bytes: impl Into<SharedBytes>) -> Option<EntityIndex> {
        let bytes = bytes.into();
        if bytes.len() >= KEYS_OFFSET && bytes[..8] == MAGIC_COMPACT[..] {
            return Self::parse_compact(bytes);
        }
        if bytes.len() < KEYS_OFFSET || bytes[..8] != MAGIC[..] {
            return None;
        }
        let key_count = u32le(&bytes, 8);
        let value_count = u32le(&bytes, 12);
        let entity_count = u32le(&bytes, 16);
        if value_count > U24_LIMIT || entity_count > U24_LIMIT {
            return None;
        }
        let values_offset = KEYS_OFFSET as u64 + key_count * KEY_SIZE as u64;
        if values_offset + value_count * 3 != bytes.len() as u64 {
            return None;
        }
        let keys = key_count as usize;
        let values = value_count as usize;
        let values_start = values_offset as usize;
        if u32le(&bytes, HEADER_SIZE) != 0 || u32le(&bytes, HEADER_SIZE + BUCKETS * 4) != key_count
        {
            return None;
        }
        for bucket in 0..BUCKETS {
            let first = u32le(&bytes, HEADER_SIZE + bucket * 4);
            let last = u32le(&bytes, HEADER_SIZE + (bucket + 1) * 4);
            if last < first || last > key_count {
                return None;
            }
            let mut previous: i64 = -1;
            for key in first as usize..last as usize {
                let hash = u32le(&bytes, KEYS_OFFSET + key * KEY_SIZE) as i64;
                if hash <= previous {
                    return None;
                }
                previous = hash;
            }
        }
        if keys == 0 {
            return (values == 0).then_some(EntityIndex {
                bytes,
                key_count: 0,
                value_count: 0,
                compact: false,
                entity_count: 0,
            });
        }
        if u24(&bytes, KEYS_OFFSET + 4) != 0 {
            return None;
        }
        for key in 0..keys {
            let start = u24(&bytes, KEYS_OFFSET + key * KEY_SIZE + 4) as usize;
            let end = if key + 1 < keys {
                u24(&bytes, KEYS_OFFSET + (key + 1) * KEY_SIZE + 4) as usize
            } else {
                values
            };
            if end <= start || end > values {
                return None;
            }
            let mut previous: i64 = -1;
            for index in start..end {
                let entity = i64::from(u24(&bytes, values_start + index * 3));
                if entity >= entity_count as i64 || entity <= previous {
                    return None;
                }
                previous = entity;
            }
        }
        Some(EntityIndex {
            bytes,
            key_count: keys,
            value_count: values,
            compact: false,
            entity_count: 0,
        })
    }

    fn parse_compact(bytes: SharedBytes) -> Option<EntityIndex> {
        let key_count = u32le(&bytes, 8);
        let value_count = u32le(&bytes, 12);
        let entity_count = u32le(&bytes, 16);
        if key_count > i32::MAX as u64 || value_count > i32::MAX as u64 || entity_count > U24_LIMIT
        {
            return None;
        }
        let stream = bytes.len() as u64 - KEYS_OFFSET as u64;
        if u32le(&bytes, HEADER_SIZE) != 0 || u32le(&bytes, HEADER_SIZE + BUCKETS * 4) != stream {
            return None;
        }
        let mut previous = 0;
        for bucket in 1..=BUCKETS {
            let start = u32le(&bytes, HEADER_SIZE + bucket * 4);
            if start < previous {
                return None;
            }
            previous = start;
        }
        Some(EntityIndex {
            bytes,
            key_count: key_count as usize,
            value_count: value_count as usize,
            compact: true,
            entity_count,
        })
    }

    /// The sorted entity ids a full name or a stored name token resolves to.
    pub fn resolve(&self, value: &str) -> Vec<i32> {
        let normalized = normalize(value);
        if normalized.is_empty() {
            return Vec::new();
        }
        let hash = fnv1a64(normalized.as_bytes()) & HASH_MASK;
        if self.compact {
            return self.resolve_compact(hash);
        }
        let b = &self.bytes;
        let bucket = (hash >> 32) as usize;
        let target = hash & 0xffff_ffff;
        let mut low = u32le(b, HEADER_SIZE + bucket * 4) as i64;
        let mut high = u32le(b, HEADER_SIZE + (bucket + 1) * 4) as i64 - 1;
        let values_offset = KEYS_OFFSET + self.key_count * KEY_SIZE;
        while low <= high {
            let middle = ((low + high) as u64 >> 1) as usize;
            let found = u32le(b, KEYS_OFFSET + middle * KEY_SIZE);
            if found < target {
                low = middle as i64 + 1;
            } else if found > target {
                high = middle as i64 - 1;
            } else {
                let start = self.first_value(middle);
                let end = if middle + 1 < self.key_count {
                    self.first_value(middle + 1)
                } else {
                    self.value_count
                };
                return (start..end)
                    .map(|i| u24(b, values_offset + i * 3) as i32)
                    .collect();
            }
        }
        Vec::new()
    }

    /// True when the grounded query names this artist or one of its groups.
    pub fn matches(&self, query: &str, library_artist: Option<&str>) -> bool {
        let Some(artist) = library_artist.filter(|a| !unicode::kotlin_is_blank(a)) else {
            return false;
        };
        let q = self.resolve(query);
        if q.is_empty() {
            return false;
        }
        let a = self.resolve(artist);
        let (mut i, mut j) = (0, 0);
        while i < q.len() && j < a.len() {
            match q[i].cmp(&a[j]) {
                std::cmp::Ordering::Less => i += 1,
                std::cmp::Ordering::Greater => j += 1,
                std::cmp::Ordering::Equal => return true,
            }
        }
        false
    }

    fn first_value(&self, key: usize) -> usize {
        u24(&self.bytes, KEYS_OFFSET + key * KEY_SIZE + 4) as usize
    }

    fn resolve_compact(&self, hash: u64) -> Vec<i32> {
        let b = &self.bytes;
        let bucket = (hash >> 32) as usize;
        let target = ((hash >> 8) & 0xff_ffff) as i64;
        let mut position = KEYS_OFFSET + u32le(b, HEADER_SIZE + bucket * 4) as usize;
        let end = KEYS_OFFSET + u32le(b, HEADER_SIZE + (bucket + 1) * 4) as usize;
        let mut previous: i64 = -1;
        let next = |position: &mut usize| -> Option<u32> {
            let mut result = 0u32;
            let mut shift = 0;
            while *position < end && shift <= 21 {
                let byte = u32::from(b[*position]);
                *position += 1;
                result |= (byte & 0x7f) << shift;
                if byte < 0x80 {
                    return Some(result);
                }
                shift += 7;
            }
            None
        };
        while position < end {
            if position + 3 > end {
                return Vec::new();
            }
            let found = i64::from(u24(b, position));
            position += 3;
            if found <= previous || found > target {
                return Vec::new();
            }
            previous = found;
            let Some(count) = next(&mut position) else {
                return Vec::new();
            };
            if count == 0 {
                return Vec::new();
            }
            if u64::from(count) > self.entity_count || count as usize > end - position {
                return Vec::new();
            }
            if found == target {
                let mut ids = Vec::with_capacity(count as usize);
                for index in 0..count as usize {
                    let Some(step) = next(&mut position) else {
                        return Vec::new();
                    };
                    let id = if index == 0 {
                        i64::from(step)
                    } else {
                        i64::from(ids[index - 1]) + i64::from(step)
                    };
                    if (index > 0 && step == 0) || id >= self.entity_count as i64 {
                        return Vec::new();
                    }
                    ids.push(id as i32);
                }
                return ids;
            }
            for _ in 0..count {
                if next(&mut position).is_none() {
                    return Vec::new();
                }
            }
        }
        Vec::new()
    }
}

/// A name reduced the way the pack builder reduces it: lowercased (Kotlin's full mapping), `ё`
/// folded to `е`, every run of non-alphanumeric characters (Python's `str.isalnum()`: L*, Nd, Nl,
/// No) collapsed to one space, trimmed.
pub fn normalize(value: &str) -> String {
    let lowered = value.to_lowercase().replace('ё', "е");
    let mut out = String::with_capacity(lowered.len());
    let mut previous_space = true;
    for c in lowered.chars() {
        if unicode::is_alphanumeric(c as u32) {
            out.push(c);
            previous_space = false;
        } else if !previous_space {
            out.push(' ');
            previous_space = true;
        }
    }
    unicode::kotlin_trim(&out).to_string()
}

/// FNV-1a 64 over bytes.
pub fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut result: u64 = 0xcbf2_9ce4_8422_2325;
    for &byte in bytes {
        result ^= u64::from(byte);
        result = result.wrapping_mul(0x100_0000_01b3);
    }
    result
}

#[cfg(test)]
pub(crate) mod tests;
