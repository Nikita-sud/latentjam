// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `EntityAliases.kt` (core/smart, `smart.text`).

use std::collections::HashMap;
use std::sync::Mutex;

use super::artist_sets::{key_hash, normalize, KnownArtists};

/// `known` in one key space with the name hashes [`super::artist_sets::parse`] gives unknown
/// parts (`EntityAliases`): a part `known` names as entity E keys as the name hash of the first
/// spelling seen for E. Spellings that normalise alike then always share a key, and two names of
/// one entity share one through the alias. Safe to call from any thread.
///
/// The keys depend on the order names are first seen, as on the phone: callers must ask in the
/// Kotlin code's order.
pub struct EntityAliases<K: KnownArtists> {
    known: K,
    alias: Mutex<HashMap<i64, i64>>,
}

impl<K: KnownArtists> EntityAliases<K> {
    /// Over the list `known`.
    pub fn new(known: K) -> EntityAliases<K> {
        EntityAliases {
            known,
            alias: Mutex::new(HashMap::new()),
        }
    }

    /// The list underneath.
    pub fn known(&self) -> &K {
        &self.known
    }
}

impl<K: KnownArtists> KnownArtists for EntityAliases<K> {
    fn canonical(&self, _match_key: i64) -> Option<i64> {
        None
    }

    fn canonical_of(&self, raw: &str) -> Option<i64> {
        let entity = self.known.canonical_of(raw)?;
        let mut alias = self.alias.lock().unwrap_or_else(|e| e.into_inner());
        Some(
            *alias
                .entry(entity)
                .or_insert_with(|| key_hash(&normalize(Some(raw)))),
        )
    }
}
