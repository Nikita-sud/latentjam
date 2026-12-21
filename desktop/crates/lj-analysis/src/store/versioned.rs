// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! One snapshot file per model version (`<base>.<version>.bin`) beside the legacy single file
//! (`<base>.bin`): a port of the phone's `VersionedIndexStore.kt`. A version's load adopts the legacy
//! file when it holds that version; the first successful save of any version deletes the legacy
//! file.

use std::collections::HashMap;

use super::{IndexStore, LoadResult, RowSink, RowSource, SaveError, Snapshot};
use crate::unicode::{category, Category};

/// Opens the store of one file name.
pub type StoreFactory = Box<dyn FnMut(&str) -> Box<dyn IndexStore + Send> + Send>;

/// The versioned store.
pub struct VersionedStore {
    base_name: String,
    store: StoreFactory,
    stores: HashMap<String, Box<dyn IndexStore + Send>>,
    legacy: Option<Box<dyn IndexStore + Send>>,
    legacy_retired: bool,
}

/// `<base>.<version>.bin`, the version reduced to file-name characters: Kotlin's
/// `Char.isLetterOrDigit()` (L* and Nd, per UTF-16 unit, so a character above the BMP becomes two
/// underscores), `-`, `_` and `.` stay, anything else becomes `_`.
pub fn file_name_for(base_name: &str, model_version: &str) -> String {
    let mut out = String::with_capacity(base_name.len() + model_version.len() + 5);
    out.push_str(base_name);
    out.push('.');
    for c in model_version.chars() {
        let cp = c as u32;
        let keep = cp <= 0xFFFF
            && (matches!(c, '-' | '_' | '.')
                || matches!(
                    category(cp),
                    Category::Lu
                        | Category::Ll
                        | Category::Lt
                        | Category::Lm
                        | Category::Lo
                        | Category::Nd
                ));
        if keep {
            out.push(c);
        } else {
            for _ in 0..c.len_utf16() {
                out.push('_');
            }
        }
    }
    out.push_str(".bin");
    out
}

impl VersionedStore {
    /// Stores named after `base_name`, each opened by `store`.
    pub fn new(base_name: &str, store: StoreFactory) -> VersionedStore {
        VersionedStore {
            base_name: base_name.to_string(),
            store,
            stores: HashMap::new(),
            legacy: None,
            legacy_retired: false,
        }
    }

    fn for_version(&mut self, version: &str) -> &mut (dyn IndexStore + Send) {
        if !self.stores.contains_key(version) {
            let s = (self.store)(&file_name_for(&self.base_name, version));
            self.stores.insert(version.to_string(), s);
        }
        self.stores.get_mut(version).unwrap().as_mut()
    }

    fn legacy(&mut self) -> &mut (dyn IndexStore + Send) {
        if self.legacy.is_none() {
            let name = format!("{}.bin", self.base_name);
            self.legacy = Some((self.store)(&name));
        }
        self.legacy.as_deref_mut().unwrap()
    }

    fn retire_legacy(&mut self) {
        if self.legacy_retired {
            return;
        }
        self.legacy_retired = true;
        let _ = self.legacy().clear();
    }
}

impl IndexStore for VersionedStore {
    fn load_snapshot(&mut self, version: &str) -> Result<Option<Snapshot>, super::RestoreFailure> {
        match self.for_version(version).load_snapshot(version)? {
            Some(s) => Ok(Some(s)),
            None => self.legacy().load_snapshot(version),
        }
    }

    /// The legacy file is read only when the version's own file delivered nothing.
    fn load_rows(&mut self, version: &str, row: &mut RowSink<'_>) -> LoadResult {
        let mut delivered = 0usize;
        let own = self
            .for_version(version)
            .load_rows(version, &mut |id, vector, identity| {
                delivered += 1;
                row(id, vector, identity);
            })?;
        if own.is_some() || delivered > 0 {
            return Ok(own);
        }
        self.legacy().load_rows(version, row)
    }

    fn stored_rows(&mut self, version: &str, dim: usize) -> usize {
        match self.for_version(version).stored_rows(version, dim) {
            0 => self.legacy().stored_rows(version, dim),
            rows => rows,
        }
    }

    fn save_snapshot(&mut self, version: &str, snapshot: &Snapshot) -> Result<(), SaveError> {
        self.save_rows(version, &snapshot.rows, &snapshot.failed)
    }

    fn save_rows(
        &mut self,
        version: &str,
        rows: &dyn RowSource,
        failed: &[(String, String)],
    ) -> Result<(), SaveError> {
        self.for_version(version).save_rows(version, rows, failed)?;
        self.retire_legacy();
        Ok(())
    }

    /// Deletes the snapshots of the versions this store has used, and the legacy file.
    fn clear(&mut self) -> std::io::Result<()> {
        for s in self.stores.values_mut() {
            s.clear()?;
        }
        self.legacy().clear()
    }
}
