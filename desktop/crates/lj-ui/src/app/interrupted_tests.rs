// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Settings' Finish and Forget over real files in a scratch folder, after a tag save killed at
//! every write it made to the track: in place, in place rolling itself back, and copied over. The
//! store's own steps are faulted in lj-tags (`forget_after_crash_test`); here the track is cut
//! off half-written, and whichever button is pressed the user must end with a whole song — the
//! track itself (original or edit, byte for byte) or a whole "(original)" copy beside it — never
//! only a torn file.

use std::cell::Cell;
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::Once;

use lj_tags::tag_io::RandomAccessSource;
use lj_tags::tag_model::TagEdits;
use lj_tags::write::{
    DurableWriter, FileRecoveryDirectory, FileTargetFile, JournalState, TagRecovery, TargetFile,
    WriteResult,
};

use super::interrupted::{self, Finished, Forgot};

#[derive(Debug)]
struct Killed;

fn quiet() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let default = panic::take_hook();
        panic::set_hook(Box::new(move |info| {
            if info.payload().downcast_ref::<Killed>().is_none() {
                default(info);
            }
        }));
    });
}

/// The track as the writer sees it: at the `die_at`-th write it writes the first half of the
/// bytes and the process dies. With `flip`, every write before the first force lands with its
/// first byte changed, so the patch fails its read-back and the writer rolls it back.
struct Cut {
    inner: FileTargetFile,
    writes: Cell<u32>,
    die_at: u32,
    flip: bool,
    forced: Cell<bool>,
}

impl RandomAccessSource for Cut {
    fn len(&self) -> u64 {
        self.inner.len()
    }
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        self.inner.read_at(offset, buf)
    }
}

impl TargetFile for Cut {
    fn write_at(&self, offset: u64, bytes: &[u8]) -> io::Result<()> {
        let n = self.writes.get() + 1;
        self.writes.set(n);
        let mut bytes = bytes.to_vec();
        if self.flip && !self.forced.get() && !bytes.is_empty() {
            bytes[0] ^= 0x55;
        }
        if n == self.die_at {
            self.inner.write_at(offset, &bytes[..bytes.len() / 2])?;
            panic::panic_any(Killed);
        }
        self.inner.write_at(offset, &bytes)
    }
    fn set_len(&self, length: u64) -> io::Result<()> {
        self.inner.set_len(length)
    }
    fn force(&self) -> io::Result<()> {
        self.forced.set(true);
        self.inner.force()
    }
}

fn syncsafe(n: usize) -> [u8; 4] {
    [
        ((n >> 21) & 0x7F) as u8,
        ((n >> 14) & 0x7F) as u8,
        ((n >> 7) & 0x7F) as u8,
        (n & 0x7F) as u8,
    ]
}

fn frame(id: &str, value: &str) -> Vec<u8> {
    let mut payload = vec![0u8];
    payload.extend_from_slice(value.as_bytes());
    let mut f = id.as_bytes().to_vec();
    f.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    f.extend_from_slice(&[0, 0]);
    f.extend(payload);
    f
}

/// An ID3v2.3 MP3 with `padding` zero bytes after its frames, then MPEG frames.
fn mp3(padding: usize) -> Vec<u8> {
    let mut body = frame("TIT2", "Old title");
    body.extend(frame("TPE1", "Someone"));
    body.extend(vec![0; padding]);
    let mut out = b"ID3\x03\x00\x00".to_vec();
    out.extend_from_slice(&syncsafe(body.len()));
    out.extend(body);
    for i in 0..60usize {
        out.extend_from_slice(&[0xFF, 0xFB, 0x90, 0x64]);
        out.extend((0..413).map(|k| ((i * 31 + k) % 251) as u8));
    }
    out
}

fn edits(title: &str) -> TagEdits {
    TagEdits {
        title: Some(title.to_string()),
        ..TagEdits::default()
    }
}

fn scratch(tag: &str) -> PathBuf {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let d = std::env::temp_dir().join(format!("lj-forget-{}-{n}-{tag}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join("music")).unwrap();
    d
}

const KEY: &str = "song";

fn track(root: &Path) -> PathBuf {
    root.join("music").join("song.mp3")
}

fn recovery(root: &Path) -> PathBuf {
    interrupted::recovery_dir(&root.join("data"))
}

fn ids() -> impl FnMut() -> String {
    let mut n = 0;
    move || {
        n += 1;
        format!("w{n}")
    }
}

/// The save, killed at its `die_at`-th write to the track (`None`: it ran to its end).
fn save(
    root: &Path,
    original: &[u8],
    e: &TagEdits,
    die_at: u32,
    flip: bool,
) -> Option<WriteResult> {
    fs::write(track(root), original).unwrap();
    fs::create_dir_all(recovery(root)).unwrap();
    let dir = FileRecoveryDirectory::new(recovery(root));
    let writer = DurableWriter::new(&dir, ids(), None);
    let target = Cut {
        inner: FileTargetFile::open(&track(root)).unwrap(),
        writes: Cell::new(0),
        die_at,
        flip,
        forced: Cell::new(false),
    };
    let path = track(root).to_string_lossy().into_owned();
    panic::catch_unwind(AssertUnwindSafe(|| {
        writer.write(KEY, &target, e, None, Some(&path))
    }))
    .ok()
}

fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let dest = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &dest);
        } else {
            fs::copy(entry.path(), dest).unwrap();
        }
    }
}

/// The files in the music folder other than the track, by name.
fn beside(root: &Path) -> BTreeMap<String, Vec<u8>> {
    fs::read_dir(root.join("music"))
        .unwrap()
        .map(|e| e.unwrap())
        .filter(|e| e.path() != track(root))
        .map(|e| {
            (
                e.file_name().to_string_lossy().into_owned(),
                fs::read(e.path()).unwrap(),
            )
        })
        .collect()
}

fn open_records(root: &Path) -> usize {
    let dir = FileRecoveryDirectory::new(recovery(root));
    TagRecovery::new(&dir, None).pending().unwrap().len()
}

/// The three buttons over copies of what one crash left.
fn check(
    root: &Path,
    original: &[u8],
    edited: &[u8],
    place: &str,
    seen: &mut BTreeMap<String, u32>,
) {
    let whole = |b: &[u8]| b == original || b == edited;
    let dir = FileRecoveryDirectory::new(recovery(root));
    let pending = TagRecovery::new(&dir, None).pending().unwrap();
    if pending.is_empty() {
        assert!(
            whole(&fs::read(track(root)).unwrap()),
            "{place}: no record, torn"
        );
        return;
    }
    let read = interrupted::read(&recovery(root), false, &HashMap::new());
    let torn = !whole(&fs::read(track(root)).unwrap());
    for r in &pending {
        *seen
            .entry(format!(
                "{:?}, {}, {}",
                r.state,
                if torn { "torn" } else { "whole" },
                if read.whole.contains(KEY) {
                    "proven whole"
                } else {
                    "under repair"
                }
            ))
            .or_default() += 1;
    }
    // Settings never calls a torn file whole (and so never says it stays as it is).
    assert!(
        !(torn && read.whole.contains(KEY)),
        "{place}: a torn file was called whole"
    );
    if torn {
        assert!(
            pending.iter().any(|r| interrupted::may_be_torn(r.state)),
            "{place}: torn in {:?}",
            pending.iter().map(|r| r.state).collect::<Vec<_>>()
        );
    }

    // Finish now.
    let finish = root.with_extension("finish");
    copy_tree(root, &finish);
    let done = interrupted::finish(&recovery(&finish), &[(KEY.into(), track(&finish))]);
    if done[0].1 == Finished::Waiting && original == edited {
        // A byte of the patch storage did not keep as written, cut off before the writer read it
        // back: not to be told from another program's edit (lj-tags `PatchBackup::judge`), so
        // the file is left as found and its record open. Forget puts the original beside it.
        let found = fs::read(track(root)).unwrap();
        assert_eq!(fs::read(track(&finish)).unwrap(), found, "{place}: written");
        assert_eq!(open_records(&finish), 1, "{place}");
        let forgot = interrupted::forget(&recovery(&finish), KEY, Some(&track(&finish)));
        let copy = finish.join("music").join("song (original).mp3");
        assert_eq!(forgot, Forgot::Kept(copy.clone()), "{place}");
        assert_eq!(fs::read(&copy).unwrap(), original, "{place}");
        assert_eq!(fs::read(track(&finish)).unwrap(), found, "{place}");
        assert_eq!(open_records(&finish), 0, "{place}");
        *seen.entry("left for Forget".into()).or_default() += 1;
        fs::remove_dir_all(&finish).unwrap();
        return;
    }
    assert!(
        matches!(done[0].1, Finished::Recovered | Finished::Restored),
        "{place}: Finish {done:?}"
    );
    assert!(
        whole(&fs::read(track(&finish)).unwrap()),
        "{place}: Finish left it torn"
    );
    assert_eq!(open_records(&finish), 0, "{place}");
    fs::remove_dir_all(&finish).unwrap();

    // Forget at once: a file not proven whole is finished first.
    let forget = root.with_extension("forget");
    copy_tree(root, &forget);
    let forgot = interrupted::forget(&recovery(&forget), KEY, Some(&track(&forget)));
    let now = fs::read(track(&forget)).unwrap();
    if read.whole.contains(KEY) {
        assert_eq!(forgot, Forgot::Forgotten, "{place}");
        assert_eq!(
            now,
            fs::read(track(root)).unwrap(),
            "{place}: it stays as it is"
        );
    } else {
        assert!(matches!(forgot, Forgot::Finished(_)), "{place}: {forgot:?}");
    }
    assert!(whole(&now), "{place}: Forget left it torn");
    assert!(beside(&forget).is_empty(), "{place}");
    assert_eq!(open_records(&forget), 0, "{place}");
    fs::remove_dir_all(&forget).unwrap();

    // Forget of a file Finish cannot write: a whole copy goes beside it before anything is
    // deleted; the file itself is left as it is.
    let stuck = root.with_extension("stuck");
    copy_tree(root, &stuck);
    let before = fs::read(track(&stuck)).unwrap();
    fs::set_permissions(track(&stuck), fs::Permissions::from_mode(0o444)).unwrap();
    // A name already taken is never overwritten.
    let taken = stuck.join("music").join("song (original).mp3");
    fs::write(&taken, b"someone's own file").unwrap();
    let forgot = interrupted::forget(&recovery(&stuck), KEY, Some(&track(&stuck)));
    fs::set_permissions(track(&stuck), fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(fs::read(track(&stuck)).unwrap(), before, "{place}");
    let mut others = beside(&stuck);
    assert_eq!(
        others.remove("song (original).mp3").as_deref(),
        Some(&b"someone's own file"[..]),
        "{place}"
    );
    if read.whole.contains(KEY) {
        assert_eq!(forgot, Forgot::Forgotten, "{place}");
        assert!(others.is_empty(), "{place}");
    } else {
        let copy = stuck.join("music").join("song (original 2).mp3");
        assert_eq!(forgot, Forgot::Kept(copy.clone()), "{place}");
        assert_eq!(others.len(), 1, "{place}: {:?}", others.keys());
        let kept = &others["song (original 2).mp3"];
        assert!(whole(kept), "{place}: the copy is not whole");
        assert_eq!(
            kept.as_slice(),
            original,
            "{place}: the copy is not the original"
        );
        assert!(interrupted::forget_words(&forgot)
            .unwrap()
            .contains("song (original 2).mp3"));
    }
    assert_eq!(open_records(&stuck), 0, "{place}");
    fs::remove_dir_all(&stuck).unwrap();
}

fn every_write(original: Vec<u8>, title: &str, flip: bool) -> BTreeMap<String, u32> {
    quiet();
    let e = edits(title);
    // The edit, from a save nothing cuts off.
    let clean = scratch("clean");
    assert!(matches!(
        save(&clean, &original, &e, 0, flip),
        Some(WriteResult::Saved { .. } | WriteResult::Failed { .. })
    ));
    let edited = fs::read(track(&clean)).unwrap();
    assert_eq!(open_records(&clean), 0);
    fs::remove_dir_all(&clean).unwrap();
    assert!(flip == (edited == original));

    let mut seen = BTreeMap::new();
    let mut die_at = 1;
    loop {
        let root = scratch("cut");
        let result = save(&root, &original, &e, die_at, flip);
        if result.is_some() {
            fs::remove_dir_all(&root).unwrap();
            break;
        }
        check(
            &root,
            &original,
            &edited,
            &format!("{title}, flip {flip}, killed at track write {die_at}"),
            &mut seen,
        );
        fs::remove_dir_all(&root).unwrap();
        die_at += 1;
    }
    assert!(die_at > 1, "the save never wrote the track");
    seen
}

#[test]
fn a_patch_killed_at_any_write_leaves_a_whole_song_whichever_button_is_pressed() {
    let seen = every_write(mp3(256), "New", false);
    println!("{seen:#?}");
    assert!(
        seen.contains_key("PatchPrepared, torn, under repair"),
        "{seen:?}"
    );
}

#[test]
fn a_roll_back_killed_at_any_write_leaves_a_whole_song_whichever_button_is_pressed() {
    let seen = every_write(mp3(256), "New", true);
    println!("{seen:#?}");
    assert!(
        seen.contains_key("RollingBack, torn, under repair"),
        "{seen:?}"
    );
}

#[test]
fn a_copy_over_killed_at_any_write_leaves_a_whole_song_whichever_button_is_pressed() {
    let seen = every_write(mp3(0), &"A much longer title ".repeat(40), false);
    println!("{seen:#?}");
    assert!(
        seen.contains_key("Replacing, torn, under repair"),
        "{seen:?}"
    );
}

#[test]
fn a_file_not_there_is_not_forgotten_while_its_save_may_be_needed() {
    quiet();
    let root = scratch("gone");
    // Killed at the patch's first write: torn, with only the saved bytes to repair it from.
    assert!(save(&root, &mp3(256), &edits("New"), 1, false).is_none());
    let path = track(&root);
    let away = root.join("away.mp3");
    fs::rename(&path, &away).unwrap();
    assert_eq!(
        interrupted::forget(&recovery(&root), KEY, Some(&path)),
        Forgot::NotForgotten
    );
    assert_eq!(open_records(&root), 1);
    assert_eq!(
        interrupted::forget_words(&Forgot::NotForgotten).as_deref(),
        Some(crate::strings::interrupted_forget_refused())
    );
    // Back again, Finish repairs it.
    fs::rename(&away, &path).unwrap();
    let done = interrupted::finish(&recovery(&root), &[(KEY.into(), path.clone())]);
    assert_eq!(done[0].1, Finished::Restored);
    assert_eq!(fs::read(&path).unwrap(), mp3(256));
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_file_whose_bytes_prove_it_whole_is_said_to_stay_as_it_is() {
    quiet();
    let root = scratch("proven");
    let original = mp3(0);
    // Killed at the first write over the track: the record says Replacing.
    assert!(save(&root, &original, &edits(&"Long ".repeat(200)), 1, false).is_none());
    let dir = FileRecoveryDirectory::new(recovery(&root));
    let pending = TagRecovery::new(&dir, None).pending().unwrap();
    assert_eq!(pending[0].state, JournalState::Replacing);
    let read = interrupted::read(&recovery(&root), false, &HashMap::new());
    assert!(!read.whole.contains(KEY));
    // The track put back to its original: the record still says Replacing, but the bytes prove
    // the file whole, so Settings says it stays as it is and Forget changes nothing in it.
    fs::write(track(&root), &original).unwrap();
    let read = interrupted::read(&recovery(&root), false, &HashMap::new());
    assert!(read.whole.contains(KEY));
    assert_eq!(
        interrupted::forget(&recovery(&root), KEY, Some(&track(&root))),
        Forgot::Forgotten
    );
    assert_eq!(fs::read(track(&root)).unwrap(), original);
    assert!(beside(&root).is_empty());
    assert_eq!(open_records(&root), 0);
    fs::remove_dir_all(&root).unwrap();
}

/// A save of "New" killed at its first write to the track, and the bytes of the same save run to
/// its end: the edit.
fn cut_and_edited(tag: &str) -> (PathBuf, Vec<u8>, Vec<u8>) {
    quiet();
    let original = mp3(256);
    let clean = scratch(&format!("{tag}-clean"));
    assert!(matches!(
        save(&clean, &original, &edits("New"), 0, false),
        Some(WriteResult::Saved { .. })
    ));
    let edited = fs::read(track(&clean)).unwrap();
    fs::remove_dir_all(&clean).unwrap();
    let root = scratch(tag);
    assert!(save(&root, &original, &edits("New"), 1, false).is_none());
    (root, original, edited)
}

#[test]
fn finish_now_keeps_an_edit_whose_every_write_landed_before_its_done_mark() {
    let (root, _, edited) = cut_and_edited("landed");
    // The rest of the patch reached the file; only the record's `Done` is missing.
    fs::write(track(&root), &edited).unwrap();
    assert_eq!(open_records(&root), 1);
    let done = interrupted::finish(&recovery(&root), &[(KEY.into(), track(&root))]);
    assert_eq!(done[0].1, Finished::Recovered);
    assert_eq!(fs::read(track(&root)).unwrap(), edited);
    assert_eq!(open_records(&root), 0);
    assert_eq!(
        interrupted::finish_words(&done),
        Some(crate::strings::tag_recovery_done(1))
    );
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn finish_now_still_undoes_a_patch_cut_partway() {
    let (root, original, edited) = cut_and_edited("partway");
    assert_ne!(fs::read(track(&root)).unwrap(), edited);
    let done = interrupted::finish(&recovery(&root), &[(KEY.into(), track(&root))]);
    assert_eq!(done[0].1, Finished::Restored);
    assert_eq!(fs::read(track(&root)).unwrap(), original);
    assert_eq!(open_records(&root), 0);
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn finish_now_does_not_take_a_file_another_program_changed_in_our_ranges_for_the_edit() {
    let (root, original, edited) = cut_and_edited("theirs");
    // The edit landed whole, then another program put a byte of its own in the new title.
    let at = edited
        .windows(3)
        .position(|w| w == b"New")
        .expect("the new title");
    let mut theirs = edited.clone();
    theirs[at + 1] = (0..=255u8)
        .find(|b| *b != edited[at + 1] && *b != original[at + 1])
        .unwrap();
    fs::write(track(&root), &theirs).unwrap();
    let done = interrupted::finish(&recovery(&root), &[(KEY.into(), track(&root))]);
    // Left exactly as found, its record open for the user, as before.
    assert_eq!(done[0].1, Finished::Waiting);
    assert_eq!(fs::read(track(&root)).unwrap(), theirs);
    assert_eq!(open_records(&root), 1);
    fs::remove_dir_all(&root).unwrap();
}
