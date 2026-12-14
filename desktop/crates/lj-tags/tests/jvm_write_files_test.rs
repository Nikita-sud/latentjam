// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: androidHostTest write/JvmWriteFilesTest.kt, against the Rust std_files.rs
// (`FileTargetFile` for Kotlin's `ChannelTargetFile`, `FileRecoveryDirectory`)
//
// Differences in the port:
// - Kotlin's `FileRecoveryDirectory(dir) { onSync }` takes a hook run at each sync; the Rust store
//   has none. Where a test counts or fails syncs, a delegating directory does it around the real
//   `sync`.
// - Kotlin's `ChannelTargetFile.isNoSpace(IOException(message))` reads the message; Rust tells
//   "no space" by `io::ErrorKind` (`is_storage_full`). The test builds the errors from the OS
//   codes behind each message (ENOSPC, EDQUOT) instead.
// - The Android two-channel shape (one descriptor, a read and a write channel, a close callback
//   run once) has no Rust counterpart: `FileTargetFile` owns one `File`, closed by `Drop`. Its
//   reads and writes are checked over a handle cloned from the descriptor, and the file after.
// - Names a store refuses: Kotlin throws IllegalArgumentException, Rust gives an error of kind
//   `InvalidInput`.
// - `root.usableSpace` has no std call: the saves pass `None` (unknown) as the volume's free space.
//
// Every test works in its own directory under /tmp, removed afterwards.

// The tests that take a directory permission away exist on Unix only; what only they use is unused elsewhere.
#![cfg_attr(not(unix), allow(unused_imports, dead_code))]

#[path = "write_e_support/mod.rs"]
mod support;

use std::cell::Cell;
use std::fs::{self, OpenOptions};
use std::io;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use lj_tags::tag_io::RandomAccessSource;
use lj_tags::write::Outcome;
use lj_tags::write::{
    is_storage_full, read, DurableWriter, FileRecoveryDirectory, FileTargetFile, RecoveryDirectory,
    TagRecovery, TargetFile, WriteResult,
};
use support::wrappers::{HookedDirectory, HookedFile};
use support::write_fixtures::{expected, in_place, rewrites};

/// A fresh directory under /tmp, deleted (permissions restored first) when dropped.
struct Root(PathBuf);

impl Root {
    fn new(test: &str) -> Root {
        static N: AtomicU32 = AtomicU32::new(0);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = PathBuf::from(format!(
            "/tmp/lj-write-e-{test}-{}-{nanos}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).unwrap();
        Root(path)
    }

    fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Root {
    fn drop(&mut self) {
        // A test that took a permission away from the store gives it back before the removal.
        #[cfg(unix)]
        {
            let store = self.0.join("store");
            if store.is_dir() {
                let _ = fs::set_permissions(&store, fs::Permissions::from_mode(0o755));
            }
        }
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[cfg(unix)]
fn set_mode(path: &Path, f: impl Fn(u32) -> u32) {
    let mode = fs::metadata(path).unwrap().permissions().mode();
    fs::set_permissions(path, fs::Permissions::from_mode(f(mode))).unwrap();
}

#[cfg(unix)]
/// Java's `setReadable(false)` / `setReadable(true)` for the owner.
fn set_readable(path: &Path, readable: bool) {
    set_mode(path, |m| if readable { m | 0o400 } else { m & !0o400 });
}

#[cfg(unix)]
/// Java's `setWritable(false)` / `setWritable(true)` for the owner.
fn set_writable(path: &Path, writable: bool) {
    set_mode(path, |m| if writable { m | 0o200 } else { m & !0o200 });
}

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| s.to_string()).collect()
}

#[test]
fn a_channel_file_reads_writes_grows_and_shrinks() {
    let root = Root::new("channel");
    let path = root.join("t");
    fs::write(&path, [1, 2, 3, 4]).unwrap();
    let it = FileTargetFile::open(&path).unwrap();
    it.write_at(2, &[9, 9, 9]).unwrap();
    assert_eq!(5, it.len());
    it.set_len(3).unwrap();
    it.set_len(6).unwrap();
    it.force().unwrap();
    assert_eq!(Some(vec![1u8, 2, 9, 0, 0, 0]), read(&it, 0, 6).unwrap());
    assert_eq!(None, read(&it, 4, 3).unwrap());
}

#[test]
fn the_directory_creates_lists_and_deletes() {
    let root = Root::new("directory");
    let real = FileRecoveryDirectory::new(root.join("store"));
    let syncs = Cell::new(0);
    let directory = HookedDirectory::new(&real).on_sync(|d| {
        syncs.set(syncs.get() + 1);
        d.sync()
    });
    directory
        .create("a.patch")
        .unwrap()
        .write_at(0, &[1])
        .unwrap();
    assert_eq!(0, directory.create("a.patch").unwrap().len());
    assert_eq!(strings(&["a.patch"]), directory.names().unwrap());
    directory.sync().unwrap();
    directory.delete("a.patch").unwrap();
    assert!(directory.names().unwrap().is_empty());
    assert!(directory.open("a.patch").unwrap().is_none());
    assert_eq!(1, syncs.get());
    assert!(directory.free_bytes() > 0);
}

#[test]
fn a_real_file_is_saved_durably_in_place_and_by_rewrite() {
    let root = Root::new("real");
    let store = FileRecoveryDirectory::new(root.join("store"));
    let mut n = 0;
    let writer = DurableWriter::new(
        &store,
        move || {
            n += 1;
            format!("w{n}")
        },
        None,
    );
    for case in in_place().into_iter().chain(rewrites()) {
        let path = root.join("track");
        fs::write(&path, &case.original).unwrap();
        let result = {
            let target = FileTargetFile::open(&path).unwrap();
            writer.write(path.to_str().unwrap(), &target, &case.edits, None, None)
        };
        assert!(
            matches!(result, WriteResult::Saved { .. }),
            "{}: {result:?}",
            case.name
        );
        assert_eq!(expected(&case), fs::read(&path).unwrap(), "{}", case.name);
        assert!(store.names().unwrap().is_empty(), "{}", case.name);
    }
}

#[test]
fn the_store_refuses_names_that_escape_or_hide() {
    let root = Root::new("names");
    let directory = FileRecoveryDirectory::new(root.join("store"));
    let invalid = |e: io::Error| assert_eq!(io::ErrorKind::InvalidInput, e.kind(), "{e}");
    invalid(directory.create("../x").err().expect("refused"));
    invalid(directory.delete(".").unwrap_err());
    invalid(directory.delete("..").unwrap_err());
    invalid(directory.open(".hidden").err().expect("refused"));
    drop(directory.create("a-1_b.patch").unwrap());
    assert_eq!(strings(&["a-1_b.patch"]), directory.names().unwrap());
}

#[test]
fn no_space_is_recognised_in_every_message_the_os_gives() {
    // "No space left on device" / "ENOSPC" and "Disk quota exceeded" / "EDQUOT", as the OS gives
    // them: by the codes of the system the test runs on.
    #[cfg(target_os = "linux")]
    let codes = [28, 122]; // ENOSPC, EDQUOT
    #[cfg(all(unix, not(target_os = "linux")))]
    let codes = [28, 69]; // ENOSPC, EDQUOT on macOS and the BSDs
    #[cfg(windows)]
    let codes = [112, 39, 1295]; // ERROR_DISK_FULL, ERROR_HANDLE_DISK_FULL, ERROR_DISK_QUOTA_EXCEEDED
    for code in codes {
        let error = io::Error::from_raw_os_error(code);
        assert!(is_storage_full(&error), "{error}");
    }
    // "Input/output error" (EIO 5), and an error with no message.
    assert!(!is_storage_full(&io::Error::from_raw_os_error(5)));
    assert!(!is_storage_full(&io::Error::other("")));
}

#[test]
fn a_file_over_one_descriptor_with_separate_read_and_write_channels_works_as_on_android() {
    let root = Root::new("descriptor");
    let path = root.join("t");
    fs::write(&path, [1, 2, 3, 4]).unwrap();
    let access = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&path)
        .unwrap();
    // A second handle on the same open file description, as Android's two channels share one.
    let target = FileTargetFile::new(access.try_clone().unwrap()).unwrap();
    target.write_at(2, &[9, 9, 9]).unwrap();
    assert_eq!(5, target.len());
    assert_eq!(Some(vec![1u8, 2, 9, 9, 9]), read(&target, 0, 5).unwrap());
    target.set_len(3).unwrap();
    target.set_len(6).unwrap();
    target.force().unwrap();
    assert_eq!(Some(vec![1u8, 2, 9, 0, 0, 0]), read(&target, 0, 6).unwrap());
    assert_eq!(None, read(&target, 4, 3).unwrap());
    drop(target);
    drop(access);
    assert_eq!(vec![1u8, 2, 9, 0, 0, 0], fs::read(&path).unwrap());
}

#[test]
fn a_hidden_file_in_the_store_is_not_listed_and_does_not_stop_a_sweep() {
    let root = Root::new("hidden");
    let store = root.join("store");
    fs::create_dir_all(&store).unwrap();
    fs::write(store.join(".nfs0000123"), [1]).unwrap();
    let directory = FileRecoveryDirectory::new(&store);
    drop(directory.create("stale1.patch").unwrap());
    drop(directory.create("stale2.staged").unwrap());
    assert_eq!(
        strings(&["stale1.patch", "stale2.staged"]),
        directory.names().unwrap()
    );
    TagRecovery::new(&directory, None).sweep();
    assert!(directory.names().unwrap().is_empty());
    assert!(store.join(".nfs0000123").exists());
}

// Taking a permission away from a directory is how these tests make the store fail; Windows has
// no such switch for the owner of a directory.
#[cfg(unix)]
#[test]
fn a_store_that_cannot_be_listed_fails_instead_of_reading_as_empty() {
    let root = Root::new("unlistable");
    let store = root.join("store");
    let directory = FileRecoveryDirectory::new(&store);
    // No store yet: nothing was ever saved, so nothing is open.
    assert_eq!(Vec::<String>::new(), directory.names().unwrap());
    drop(directory.create("w1.patch").unwrap());
    set_readable(&store, false);
    let listed = directory.names();
    set_readable(&store, true);
    assert!(listed.is_err(), "{listed:?}");
}

// Taking a permission away from a directory is how these tests make the store fail; Windows has
// no such switch for the owner of a directory.
#[cfg(unix)]
#[test]
fn a_save_over_an_interrupted_one_fails_when_the_store_cannot_be_listed() {
    let case = in_place().remove(0);
    let root = Root::new("interrupted");
    let store = root.join("store");
    let directory = FileRecoveryDirectory::new(&store);
    let path = root.join("track");
    let key = path.to_str().unwrap().to_string();
    fs::write(&path, &case.original).unwrap();
    let cut = {
        let dying = HookedFile::new(FileTargetFile::open(&path).unwrap())
            .on_force(|_| Err(io::Error::other("process died")));
        DurableWriter::new(&directory, || "w1".to_string(), None).write(
            &key,
            &dying,
            &case.edits,
            None,
            None,
        )
    };
    assert!(matches!(cut, WriteResult::RecoveryPending(_)), "{cut:?}");
    let half = fs::read(&path).unwrap();
    let kept = directory.names().unwrap();
    // Unreadable but still writable: a listing read as empty would let the save patch the
    // half-written file.
    set_readable(&store, false);
    let result = {
        let target = FileTargetFile::open(&path).unwrap();
        DurableWriter::new(&directory, || "w2".to_string(), None).write(
            &key,
            &target,
            &case.edits,
            None,
            None,
        )
    };
    TagRecovery::new(&directory, None).sweep();
    set_readable(&store, true);
    assert!(matches!(result, WriteResult::Failed { .. }), "{result:?}");
    assert_eq!(half, fs::read(&path).unwrap());
    assert_eq!(kept, directory.names().unwrap());
    let recovery = TagRecovery::new(&directory, None);
    let pending = recovery.pending().unwrap();
    assert_eq!(1, pending.len());
    let outcome = recovery.recover(&pending[0], &FileTargetFile::open(&path).unwrap());
    assert_eq!(Outcome::RolledBack, outcome);
    assert_eq!(case.original, fs::read(&path).unwrap());
}

// Taking a permission away from a directory is how these tests make the store fail; Windows has
// no such switch for the owner of a directory.
#[cfg(unix)]
#[test]
fn a_store_file_that_will_not_be_deleted_says_so() {
    let root = Root::new("undeletable");
    let store = root.join("store");
    let directory = FileRecoveryDirectory::new(&store);
    drop(directory.create("w1.journal").unwrap());
    directory.delete("w2.patch").unwrap(); // Not there: nothing to do.
    fs::create_dir_all(store.join("w3.staged")).unwrap();
    fs::write(store.join("w3.staged/inside"), [1]).unwrap();
    assert!(directory.delete("w3.staged").is_err());
    set_writable(&store, false);
    let deleted = directory.delete("w1.journal");
    set_writable(&store, true);
    assert!(deleted.is_err(), "{deleted:?}");
    assert_eq!(
        strings(&["w1.journal", "w3.staged"]),
        directory.names().unwrap()
    );
}

// Taking a permission away from a directory is how these tests make the store fail; Windows has
// no such switch for the owner of a directory.
#[cfg(unix)]
#[test]
fn a_save_that_cannot_start_on_a_store_that_will_not_delete_keeps_its_record_with_its_saved_bytes()
{
    let case = in_place().remove(0);
    let root = Root::new("nodelete");
    let store = root.join("store");
    let real = FileRecoveryDirectory::new(&store);
    let syncs = Cell::new(0);
    // The journal's first sync fails, and from then on nothing in the store can be deleted.
    let directory = HookedDirectory::new(&real).on_sync(|d| {
        syncs.set(syncs.get() + 1);
        if syncs.get() == 2 {
            set_writable(&store, false);
            return Err(io::Error::other("EIO"));
        }
        d.sync()
    });
    let path = root.join("track");
    let key = path.to_str().unwrap().to_string();
    fs::write(&path, &case.original).unwrap();
    let result = {
        let target = FileTargetFile::open(&path).unwrap();
        DurableWriter::new(&directory, || "w1".to_string(), None).write(
            &key,
            &target,
            &case.edits,
            None,
            None,
        )
    };
    set_writable(&store, true);
    assert!(matches!(result, WriteResult::Failed { .. }), "{result:?}");
    assert_eq!(case.original, fs::read(&path).unwrap());
    // The record was never removed, so its saved bytes were not either: it can still be finished.
    assert_eq!(
        strings(&["w1.journal", "w1.patch"]),
        directory.names().unwrap()
    );
    let recovery = TagRecovery::new(&directory, None);
    let pending = recovery.pending().unwrap();
    assert_eq!(1, pending.len());
    let outcome = recovery.recover(&pending[0], &FileTargetFile::open(&path).unwrap());
    assert_eq!(Outcome::RolledBack, outcome);
    assert_eq!(case.original, fs::read(&path).unwrap());
    assert!(directory.names().unwrap().is_empty());
}

#[test]
fn a_sweep_goes_on_past_a_file_that_will_not_be_deleted_and_still_syncs() {
    let root = Root::new("sweep");
    let real = FileRecoveryDirectory::new(root.join("store"));
    let syncs = Cell::new(0);
    let directory = HookedDirectory::new(&real)
        .on_delete(|d, name| {
            if name == "a.patch" {
                return Err(io::Error::other("busy"));
            }
            d.delete(name)
        })
        .on_sync(|d| {
            syncs.set(syncs.get() + 1);
            d.sync()
        });
    for name in ["a.patch", "b.patch", "c.staged"] {
        drop(real.create(name).unwrap());
    }
    TagRecovery::new(&directory, None).sweep();
    assert_eq!(strings(&["a.patch"]), real.names().unwrap());
    assert_eq!(1, syncs.get());
}

#[test]
fn a_store_file_that_is_missing_opens_as_absent_without_being_created() {
    let root = Root::new("missing");
    let store = root.join("store");
    fs::create_dir_all(&store).unwrap();
    let directory = FileRecoveryDirectory::new(&store);
    assert!(directory.open("w1.journal").unwrap().is_none());
    assert!(
        !store.join("w1.journal").exists(),
        "a probe must never create the file it looks for"
    );
}

#[test]
fn a_store_entry_that_cannot_be_opened_fails_instead_of_reading_as_absent() {
    let root = Root::new("unopenable");
    let store = root.join("store");
    // A directory under a journal's name: the open fails, and not with ENOENT.
    fs::create_dir_all(store.join("w1.journal")).unwrap();
    let directory = FileRecoveryDirectory::new(&store);
    assert!(directory.open("w1.journal").is_err());
}
