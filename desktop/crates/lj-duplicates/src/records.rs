// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The finder's two records in the data folder: the "not duplicates" verdicts
//! (`duplicate_dismissals.txt`, `DuplicateDismissals.rememberIn`) and the merged copies
//! (`duplicate_merges.txt`, `DuplicateMerges.rememberIn` / `forgetShownIn`). Each change reads
//! the file, changes it and writes it back whole under one lock, as the phone's `updateLock`.

use std::collections::{BTreeSet, HashSet};
use std::fs;
use std::io;
use std::path::Path;
use std::sync::{Mutex, PoisonError};

use lj_backup::dismissals::{self, Exclusions};
use lj_backup::merges::{self, MergeMap, DUPLICATE_MERGES_FILE};
use lj_backup::DUPLICATE_DISMISSALS_FILE;
use lj_history::files::atomic_replace_text;

static UPDATE: Mutex<()> = Mutex::new(());

fn read(dir: &Path, name: &str) -> io::Result<Option<String>> {
    match fs::read_to_string(dir.join(name)) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn update(dir: &Path, name: &str, change: impl FnOnce(Option<&str>) -> String) -> io::Result<()> {
    let _held = UPDATE.lock().unwrap_or_else(PoisonError::into_inner);
    let before = read(dir, name)?;
    let after = change(before.as_deref());
    if before.as_deref() != Some(after.as_str()) {
        atomic_replace_text(&dir.join(name), &after)?;
    }
    Ok(())
}

/// The stored "not duplicates" verdicts; none where the file cannot be read.
pub fn dismissed(dir: &Path) -> Exclusions {
    dismissals::decode(
        read(dir, DUPLICATE_DISMISSALS_FILE)
            .ok()
            .flatten()
            .as_deref(),
    )
}

/// Stores the listener's "Not duplicates" on `group`.
pub fn remember_dismissal(dir: &Path, group: &[String]) -> io::Result<()> {
    update(dir, DUPLICATE_DISMISSALS_FILE, |p| {
        dismissals::remember(p, group)
    })
}

/// Drops the verdict on `group` again (the snackbar's Undo).
pub fn forget_dismissal(dir: &Path, group: &[String]) -> io::Result<()> {
    update(dir, DUPLICATE_DISMISSALS_FILE, |p| {
        dismissals::forget(p, group)
    })
}

/// The stored merges.
pub fn merges(dir: &Path) -> MergeMap {
    merges::decode(read(dir, DUPLICATE_MERGES_FILE).ok().flatten().as_deref())
}

/// Remembers each copy with the track that took its place.
pub fn remember_merges(dir: &Path, merged: &[(String, String)]) -> io::Result<()> {
    update(dir, DUPLICATE_MERGES_FILE, |p| merges::remember(p, merged))
}

/// Forgets the merges of `copies` (a merge undone: the copies are tracks of their own again).
pub fn forget_merges(dir: &Path, copies: &HashSet<String>) -> io::Result<()> {
    update(dir, DUPLICATE_MERGES_FILE, |p| merges::forget(p, copies))
}

/// After a library read: drops the merge of every copy the library shows again
/// (`DuplicateMerges.forgetShownIn`). A copy listed but hidden, or one `gone` names (the window:
/// no file there, as for a copy whose file a merge just moved to the Trash while the listing from
/// before it still names it), stays merged.
pub fn forget_shown_in(
    dir: &Path,
    shown: &mut dyn Iterator<Item = &str>,
    hidden: &BTreeSet<String>,
    gone: &dyn Fn(&[String]) -> HashSet<String>,
) -> io::Result<()> {
    if read(dir, DUPLICATE_MERGES_FILE)?.is_none_or(|p| p.is_empty()) {
        return Ok(());
    }
    let map = merges(dir);
    let copies: HashSet<&str> = map.copies().collect();
    let mut listed: HashSet<String> = shown
        .filter(|id| copies.contains(id) && !hidden.contains(*id))
        .map(str::to_owned)
        .collect();
    if listed.is_empty() {
        return Ok(());
    }
    let candidates: Vec<String> = listed.iter().cloned().collect();
    for id in gone(&candidates) {
        listed.remove(&id);
    }
    if listed.is_empty() {
        return Ok(());
    }
    forget_merges(dir, &listed)
}
