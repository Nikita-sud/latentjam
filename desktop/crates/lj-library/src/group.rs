// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin's `groupBy` and `LinkedHashMap`: keys in the order they first came, values in input order.

use std::collections::HashMap;
use std::hash::Hash;

/// Kotlin's `Iterable.groupBy(keySelector)`.
pub(crate) fn group_by<K, V>(
    items: impl IntoIterator<Item = V>,
    key: impl Fn(&V) -> K,
) -> Vec<(K, Vec<V>)>
where
    K: Hash + Eq + Clone,
{
    let mut index: HashMap<K, usize> = HashMap::new();
    let mut groups: Vec<(K, Vec<V>)> = Vec::new();
    for item in items {
        let k = key(&item);
        match index.get(&k) {
            Some(&at) => groups[at].1.push(item),
            None => {
                index.insert(k.clone(), groups.len());
                groups.push((k, vec![item]));
            }
        }
    }
    groups
}

/// A `LinkedHashMap` whose `put` keeps a key's first place and replaces its value.
pub(crate) struct LinkedMap<K, V> {
    index: HashMap<K, usize>,
    entries: Vec<(K, V)>,
}

impl<K: Hash + Eq + Clone, V> LinkedMap<K, V> {
    pub(crate) fn new() -> Self {
        LinkedMap {
            index: HashMap::new(),
            entries: Vec::new(),
        }
    }

    pub(crate) fn put(&mut self, key: K, value: V) {
        match self.index.get(&key) {
            Some(&at) => self.entries[at].1 = value,
            None => {
                self.index.insert(key.clone(), self.entries.len());
                self.entries.push((key, value));
            }
        }
    }

    /// Kotlin's `getOrPut`.
    pub(crate) fn get_or_insert_with(&mut self, key: K, make: impl FnOnce() -> V) -> &mut V {
        let at = match self.index.get(&key) {
            Some(&at) => at,
            None => {
                self.index.insert(key.clone(), self.entries.len());
                self.entries.push((key, make()));
                self.entries.len() - 1
            }
        };
        &mut self.entries[at].1
    }

    pub(crate) fn into_entries(self) -> Vec<(K, V)> {
        self.entries
    }
}
