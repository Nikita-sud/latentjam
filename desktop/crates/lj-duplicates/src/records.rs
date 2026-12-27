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

/// A damaged byte costs the line it is in, not the record: the payloads' readers pass over what is
/// no line of theirs.
fn read(dir: &Path, name: &str) -> io::Result<Option<String>> {
    match fs::read(dir.join(name)) {
        Ok(bytes) => Ok(Some(String::from_utf8_lossy(&bytes).into_owned())),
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

/// The merged copies among the tracks `shown` that are not hidden: those the library shows again.
pub fn shown_again(
    dir: &Path,
    shown: &mut dyn Iterator<Item = &str>,
    hidden: &BTreeSet<String>,
) -> io::Result<HashSet<String>> {
    if read(dir, DUPLICATE_MERGES_FILE)?.is_none_or(|p| p.is_empty()) {
        return Ok(HashSet::new());
    }
    let map = merges(dir);
    let copies: HashSet<&str> = map.copies().collect();
    Ok(shown
        .filter(|id| copies.contains(id) && !hidden.contains(*id))
        .map(str::to_owned)
        .collect())
}

/// After a library read: drops the merge of every copy the library shows again
/// (`DuplicateMerges.forgetShownIn`). `shown`: the tracks whose files are known to be there. A copy
/// not among them stays merged (no file there, as for a copy whose file a merge just moved to the
/// Trash while the listing from before it still names it; or not looked at), and so does one
/// listed but hidden. No file is looked at here: the caller holds the data folder's lock.
pub fn forget_shown_in(
    dir: &Path,
    shown: &mut dyn Iterator<Item = &str>,
    hidden: &BTreeSet<String>,
) -> io::Result<()> {
    let listed = shown_again(dir, shown, hidden)?;
    if listed.is_empty() {
        return Ok(());
    }
    forget_merges(dir, &listed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_damaged_byte_costs_its_line_only() {
        let dir = std::env::temp_dir().join(format!("lj-records-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let ids = |a: &str, b: &str| [a.to_owned(), b.to_owned()];

        fs::write(dir.join(DUPLICATE_MERGES_FILE), b"m1|61|62\nm1|6\xff|65\n").unwrap();
        assert_eq!(merges(&dir).survivor("a"), "b");
        remember_merges(&dir, &[("c".into(), "d".into())]).unwrap();
        let map = merges(&dir);
        assert_eq!([map.survivor("a"), map.survivor("c")], ["b", "d"]);

        fs::write(
            dir.join(DUPLICATE_DISMISSALS_FILE),
            b"v2|61|62\nv2|6\xff|65\n",
        )
        .unwrap();
        remember_dismissal(&dir, &ids("c", "d")).unwrap();
        let said = dismissed(&dir);
        assert!(said.excludes("a", "b") && said.excludes("c", "d"));
        fs::remove_dir_all(&dir).unwrap();
    }
}
