// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use super::super::tests::temp_dir;
use super::super::{scan, scan_dated, CACHE_FILE};
use super::{Seen, FILE, KEEP_GONE_MS};
use crate::reach::ScanReach;
use crate::traits::TagReader;
use crate::{Result, TagInfo};

/// Times of scans, far from every file's own.
const SCAN_1: i64 = 2_000_000_000_000;
const SCAN_2: i64 = SCAN_1 + 1000;
const SCAN_3: i64 = SCAN_1 + 2000;

struct NoTags;
impl TagReader for NoTags {
    fn read(&self, _: &Path) -> Result<TagInfo> {
        Ok(TagInfo::default())
    }
}

struct Home {
    root: PathBuf,
    music: PathBuf,
}

impl Home {
    fn new(tag: &str) -> Home {
        let root = temp_dir(tag);
        let music = root.join("music");
        fs::create_dir_all(&music).unwrap();
        Home { root, music }
    }

    /// Writes a file changed at `at` (in seconds, for file systems that keep no more).
    fn put(&self, name: &str, bytes: &str, at: i64) {
        let p = self.music.join(name);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, bytes).unwrap();
        let f = fs::File::options().write(true).open(&p).unwrap();
        f.set_modified(UNIX_EPOCH + Duration::from_secs(at as u64))
            .unwrap();
    }

    fn scan(&self, now: fn() -> i64) -> Vec<(String, i64)> {
        self.scan_of(std::slice::from_ref(&self.music), now)
    }

    fn scan_of(&self, folders: &[PathBuf], now: fn() -> i64) -> Vec<(String, i64)> {
        let data = self.root.join("data");
        let cache = self.root.join("cache");
        scan_dated(folders, Some((&data, now)), &cache, &NoTags, &mut |_| {})
            .tracks
            .iter()
            .map(|t| (t.title.clone(), t.added_ms))
            .collect()
    }

    fn file(&self) -> PathBuf {
        self.root.join("data").join(FILE)
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn is(got: Vec<(String, i64)>, want: &[(&str, i64)]) {
    let got: Vec<(&str, i64)> = got.iter().map(|(n, d)| (n.as_str(), *d)).collect();
    assert_eq!(got, want);
}

#[test]
fn a_folders_first_songs_keep_the_files_dates_and_later_ones_take_the_scans() {
    let h = Home::new("added-first");
    h.put("a.mp3", "a", 100);
    h.put("b.mp3", "bb", 200);
    is(h.scan(|| SCAN_1), &[("a", 100_000), ("b", 200_000)]);
    h.put("c.mp3", "ccc", 50);
    is(
        h.scan(|| SCAN_2),
        &[("a", 100_000), ("b", 200_000), ("c", SCAN_2)],
    );
    // And it stays.
    is(
        h.scan(|| SCAN_3),
        &[("a", 100_000), ("b", 200_000), ("c", SCAN_2)],
    );
    // A second folder is new as a whole, a folder in one known is not.
    let other = h.root.join("other");
    fs::create_dir_all(&other).unwrap();
    fs::rename(h.music.join("a.mp3"), h.root.join("a.keep")).unwrap();
    h.put("../other/x.mp3", "xxxx", 300);
    h.put("in/y.mp3", "yyyyy", 400);
    is(
        h.scan_of(&[h.music.clone(), other, h.music.join("in")], || SCAN_3),
        &[("b", 200_000), ("c", SCAN_2), ("y", SCAN_3), ("x", 300_000)],
    );
}

/// The first scan of a folder may see a part of it only (a share that drops, a folder without
/// permission yet): what it did not see was there before too.
#[cfg(unix)]
#[test]
fn songs_the_first_scan_could_not_reach_keep_the_files_dates() {
    use std::os::unix::fs::PermissionsExt;
    let h = Home::new("added-part");
    h.put("a.mp3", "a", 100);
    h.put("in/b.mp3", "bb", 200);
    let inner = h.music.join("in");
    let mode = |m| fs::set_permissions(&inner, fs::Permissions::from_mode(m)).unwrap();
    mode(0o000);
    if fs::read_dir(&inner).is_ok() {
        mode(0o755);
        return; // root reads everything
    }
    is(h.scan(|| SCAN_1), &[("a", 100_000)]);
    // One added since, beside the folder that is still not read.
    h.put("c.mp3", "ccc", 50);
    is(h.scan(|| SCAN_2), &[("a", 100_000), ("c", SCAN_2)]);
    mode(0o755);
    let whole = [("a", 100_000), ("b", 200_000), ("c", SCAN_2)];
    let mut got = h.scan(|| SCAN_3);
    got.sort();
    is(got, &whole);
    // Read once, it is a folder like the others.
    h.put("in/d.mp3", "dddd", 60);
    let mut got = h.scan(|| SCAN_3);
    got.sort();
    is(got, &[whole[0], whole[1], whole[2], ("d", SCAN_3)]);
}

/// The update to the first version that keeps the dates: only the cache of the one before is
/// there. What the lists showed stays, for a drive that is away too.
#[test]
fn the_update_changes_no_date() {
    let h = Home::new("added-update");
    h.put("a.mp3", "a", 100);
    h.put("drive/b.mp3", "bb", 200);
    scan(
        std::slice::from_ref(&h.music),
        &h.root.join("cache"),
        &NoTags,
        &mut |_| {},
    );
    let cache = fs::read_to_string(h.root.join("cache").join(CACHE_FILE)).unwrap();
    assert!(
        !cache.contains("added_ms"),
        "as the version before wrote it"
    );
    fs::rename(h.music.join("drive/b.mp3"), h.root.join("b")).unwrap();
    is(h.scan(|| SCAN_1), &[("a", 100_000)]);
    fs::rename(h.root.join("b"), h.music.join("drive/b.mp3")).unwrap();
    h.put("a.mp3", "edited", 500);
    is(h.scan(|| SCAN_2), &[("a", 100_000), ("b", 200_000)]);
}

#[test]
fn edited_renamed_and_moved_songs_keep_their_date() {
    let h = Home::new("added-moves");
    h.put("a.mp3", "a", 100);
    h.scan(|| SCAN_1);
    h.put("new.mp3", "new", 100);
    h.put("same.mp3", "same bytes", 100);
    h.scan(|| SCAN_2);
    // An edited tag: another size and time.
    h.put("new.mp3", "new, edited", 900);
    is(
        h.scan(|| SCAN_3),
        &[("a", 100_000), ("new", SCAN_2), ("same", SCAN_2)],
    );
    // Renamed; and moved by a copy that sets a new time.
    fs::rename(h.music.join("new.mp3"), h.music.join("renamed.mp3")).unwrap();
    fs::remove_file(h.music.join("same.mp3")).unwrap();
    h.put("sub/same.mp3", "same bytes", 950);
    is(
        h.scan(|| SCAN_3),
        &[("a", 100_000), ("renamed", SCAN_2), ("same", SCAN_2)],
    );
    // A copy beside the song is a new song.
    h.put("copy.mp3", "a", 100);
    is(
        h.scan(|| SCAN_3),
        &[
            ("a", 100_000),
            ("copy", SCAN_3),
            ("renamed", SCAN_2),
            ("same", SCAN_2),
        ],
    );
    // The library's folder renamed: another folder, the same songs.
    let to = h.root.join("Music 2");
    fs::rename(&h.music, &to).unwrap();
    let after = h.scan_of(std::slice::from_ref(&to), || SCAN_3 + 5);
    let mut dates: Vec<i64> = after.iter().map(|t| t.1).collect();
    dates.sort_unstable();
    // `a` and its copy are the same bytes of the same time: each takes one of the two dates.
    assert_eq!(dates.len(), 4);
    assert!(dates.iter().all(|&d| d <= SCAN_3), "{after:?}");
}

#[test]
fn a_drive_and_a_folder_that_come_back_keep_their_dates() {
    let h = Home::new("added-away");
    h.put("a.mp3", "a", 100);
    h.scan(|| SCAN_1);
    h.put("b.mp3", "bb", 100);
    h.scan(|| SCAN_2);
    let all = [("a", 100_000), ("b", SCAN_2)];
    // Unplugged: the folder is not there, or is an empty mount point.
    let away = h.root.join("unplugged");
    fs::rename(&h.music, &away).unwrap();
    is(h.scan(|| SCAN_3), &[]);
    fs::create_dir(&h.music).unwrap();
    is(h.scan(|| SCAN_3), &[]);
    fs::remove_dir(&h.music).unwrap();
    fs::rename(&away, &h.music).unwrap();
    is(h.scan(|| SCAN_3), &all);
    // Off the list, for long, and back.
    is(h.scan_of(&[], || SCAN_3), &[]);
    is(h.scan_of(&[], || SCAN_3 + 2 * KEEP_GONE_MS), &[]);
    is(h.scan(|| SCAN_3 + 3 * KEEP_GONE_MS), &all);
}

#[test]
fn a_deleted_song_keeps_its_date_for_a_month() {
    let h = Home::new("added-trash");
    h.put("a.mp3", "a", 100);
    h.scan(|| SCAN_1);
    h.put("b.mp3", "bb", 100);
    h.scan(|| SCAN_2);
    fs::remove_file(h.music.join("b.mp3")).unwrap();
    h.scan(|| SCAN_3);
    h.put("b.mp3", "bb", 100);
    is(
        h.scan(|| SCAN_3 + KEEP_GONE_MS - 1),
        &[("a", 100_000), ("b", SCAN_2)],
    );
    fs::remove_file(h.music.join("b.mp3")).unwrap();
    h.scan(|| SCAN_3);
    h.scan(|| SCAN_3 + KEEP_GONE_MS);
    assert!(!fs::read_to_string(h.file())
        .unwrap()
        .to_lowercase()
        .contains("b.mp3"));
}

#[test]
fn a_lost_or_damaged_file_is_made_again_from_the_cache() {
    let h = Home::new("added-lost");
    h.put("a.mp3", "a", 100);
    h.scan(|| SCAN_1);
    h.put("b.mp3", "bb", 100);
    let all = [("a", 100_000), ("b", SCAN_2)];
    is(h.scan(|| SCAN_2), &all);

    fs::remove_file(h.file()).unwrap();
    is(h.scan(|| SCAN_3), &all);
    fs::write(h.file(), b"{\"version\":1,\"fol").unwrap();
    is(h.scan(|| SCAN_3), &all);
    let aside = h.root.join("data").join(format!("{FILE}.bad"));
    assert_eq!(fs::read(aside).unwrap(), b"{\"version\":1,\"fol");
    // The cache lost: the file has them all.
    fs::remove_dir_all(h.root.join("cache")).unwrap();
    is(h.scan(|| SCAN_3), &all);
}

#[test]
fn a_file_that_is_not_understood_or_not_read_is_left_as_it_is() {
    let h = Home::new("added-later");
    h.put("a.mp3", "a", 100);
    fs::create_dir_all(h.root.join("data")).unwrap();
    let later = r#"{"version":2,"folders":[],"songs":[]}"#;
    fs::write(h.file(), later).unwrap();
    is(h.scan(|| SCAN_1), &[("a", 100_000)]);
    assert_eq!(fs::read_to_string(h.file()).unwrap(), later);
    // Not a file at all: it cannot be read.
    fs::remove_file(h.file()).unwrap();
    fs::create_dir(h.file()).unwrap();
    is(h.scan(|| SCAN_1), &[("a", 100_000)]);
    assert!(h.file().is_dir());
}

#[test]
fn nothing_is_written_when_nothing_changed() {
    let h = Home::new("added-still");
    h.put("a.mp3", "a", 100);
    h.scan(|| SCAN_1);
    let old = UNIX_EPOCH + Duration::from_secs(1000);
    let f = fs::File::options().write(true).open(h.file()).unwrap();
    f.set_modified(old).unwrap();
    drop(f);
    h.scan(|| SCAN_2);
    assert_eq!(fs::metadata(h.file()).unwrap().modified().unwrap(), old);
}

/// `cargo test --release -p lj-core added_scale -- --ignored --nocapture`
#[test]
#[ignore]
fn added_scale() {
    let data = temp_dir("added-scale");
    let files = |tag: &str| -> Vec<Seen> {
        (0..100_000)
            .map(|i| Seen {
                key: format!(
                    "/Users/someone/Music/{tag} {}/Album {}/{i:06} A song.flac",
                    i / 100,
                    i / 10
                ),
                size: 30_000_000 + i,
                mtime_ms: 1_600_000_000_000 + i as i64,
                cached: None,
            })
            .collect()
    };
    for (what, tag) in [
        ("first", "Artist"),
        ("still", "Artist"),
        ("all moved", "Moved"),
    ] {
        let f = files(tag);
        let t = std::time::Instant::now();
        super::dates(&data, &f, Vec::new(), &ScanReach::everywhere(), SCAN_1);
        println!("{what}: {:?}", t.elapsed());
    }
    println!("{} bytes", fs::metadata(data.join(FILE)).unwrap().len());
    let _ = fs::remove_dir_all(data);
}
