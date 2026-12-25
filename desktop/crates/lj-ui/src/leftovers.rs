// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The temporary files of writers that do not go through `lj_core::atomic_file::write`, left when
//! the program stopped between making one and renaming it: nothing else ever removes them. Swept
//! once at the start, beside the sweep of `atomic_file`'s own (`main`, off the window's thread).
//!
//! Only names these writers make, each in the one folder it writes, and only files no one has
//! written to for [`STALE_TEMP_AGE`] (a write keeps its file for the time of one save). A folder,
//! a link and any other name stay, so no file of the listener's is ever taken.

use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime};

use lj_core::atomic_file::{remove_old_temps, STALE_TEMP_AGE};

/// Removes the leftovers in the data folder `data` and the cache folder `cache`; how many went.
pub fn sweep_leftover_temps(data: &Path, cache: &Path) -> usize {
    sweep_older_than(data, cache, STALE_TEMP_AGE)
}

fn sweep_older_than(data: &Path, cache: &Path, age: Duration) -> usize {
    let me = std::process::id();
    // Exact names: the window's place (`place::save`), the loudness measured
    // (`lj_player::loudness`, its file's name as `.tmp`), the lyrics index
    // (`lj_search::lyrics_cache`).
    let loudness = Path::new(lj_player::loudness::FILE_NAME).with_extension("tmp");
    let mut removed = remove_old_temps(
        data,
        &[
            &format!("{}.tmp", crate::place::FILE),
            &loudness.to_string_lossy(),
        ],
        age,
    );
    removed += remove_old_temps(
        cache,
        &[&format!("{}.tmp", crate::app::search::LYRICS_INDEX_FILE)],
        age,
    );
    // The hidden tracks and the playlists as earlier builds wrote them: `.<name>.<process>.<n>.tmp`.
    removed += remove_where(data, age, |name| {
        [
            lj_library::hidden_tracks::HIDDEN_TRACKS_FILE_NAME,
            lj_library::playlist::PLAYLISTS_FILE_NAME,
        ]
        .iter()
        .any(|file| library_temp(name, file))
    });
    // A playlist's cover (`coverpick::store_playlist_cover`): `.<uuid>.jpg.tmp`.
    removed += remove_where(
        &data.join(crate::app::coverpick::PLAYLIST_COVER_DIRECTORY),
        age,
        |name| {
            name.strip_prefix('.')
                .and_then(|n| n.strip_suffix(".jpg.tmp"))
                .is_some_and(is_uuid)
        },
    );
    // The covers' thumbnails and notes (`covers::write_atomic`): `<16 hex>.tmp`,
    // `<16 hex>-<px>-<radius>.tmp`.
    removed += remove_where(&cache.join(crate::covers::DIR), age, cover_temp);
    // The thumbnails of earlier versions, all of them made again when they are wanted.
    for old in crate::covers::OLD_DIRS {
        let _ = fs::remove_dir_all(cache.join(old));
    }
    // The covers given to the system's player (`lj_platform`'s cover files, Linux):
    // `<16 hex>.<jpg|png>.part<process>`, none of this process.
    removed += remove_where(&cache.join("mpris-covers"), age, |name| {
        mpris_temp(name).is_some_and(|owner| owner != me)
    });
    removed
}

fn hex16(s: &str) -> bool {
    s.len() == 16 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// `8-4-4-4-12` hex digits.
fn is_uuid(s: &str) -> bool {
    let parts: Vec<&str> = s.split('-').collect();
    parts.len() == 5
        && parts
            .iter()
            .zip([8, 4, 4, 4, 12])
            .all(|(p, n)| p.len() == n && p.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn library_temp(name: &str, file: &str) -> bool {
    let Some(rest) = name
        .strip_prefix('.')
        .and_then(|n| n.strip_prefix(file))
        .and_then(|n| n.strip_prefix('.'))
        .and_then(|n| n.strip_suffix(".tmp"))
    else {
        return false;
    };
    rest.split_once('.')
        .is_some_and(|(process, n)| digits(process) && digits(n))
}

fn cover_temp(name: &str) -> bool {
    let Some(stem) = name.strip_suffix(".tmp") else {
        return false;
    };
    let mut parts = stem.split('-');
    let key = parts.next().is_some_and(hex16);
    let rest: Vec<&str> = parts.collect();
    key && (rest.is_empty() || (rest.len() == 2 && rest.iter().all(|p| digits(p))))
}

/// The process that wrote the cover file `name`, if it is one of the system player's temporary.
fn mpris_temp(name: &str) -> Option<u32> {
    let (cover, process) = name.rsplit_once(".part")?;
    let (stem, ext) = cover.split_once('.')?;
    (hex16(stem) && matches!(ext, "jpg" | "png") && digits(process))
        .then(|| process.parse().ok())
        .flatten()
}

/// Removes the plain files in `dir` (not its folders) whose name `ours` takes, not written to
/// within `older_than`.
fn remove_where(dir: &Path, older_than: Duration, ours: impl Fn(&str) -> bool) -> usize {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let now = SystemTime::now();
    let mut removed = 0;
    for entry in entries.flatten() {
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if !ours(&name) {
            continue;
        }
        // Not followed: a link is not one of the files a write made.
        let Ok(md) = fs::symlink_metadata(entry.path()) else {
            continue;
        };
        let old = md
            .modified()
            .ok()
            .and_then(|at| now.duration_since(at).ok())
            .is_some_and(|age| age >= older_than);
        if md.is_file() && old && fs::remove_file(entry.path()).is_ok() {
            eprintln!(
                "[files] removed {}, left by a write that never finished",
                entry.path().display()
            );
            removed += 1;
        }
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn scratch(name: &str) -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("lj-ui-leftovers-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        root
    }

    fn put(path: &Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "x").unwrap();
    }

    #[test]
    fn only_the_writers_own_temporary_names_go_and_only_when_old() {
        let root = scratch("names");
        let (data, cache) = (root.join("data"), root.join("cache"));
        let covers = cache.join(crate::covers::DIR);
        let mpris = cache.join("mpris-covers");
        let playlist_covers = data.join(crate::app::coverpick::PLAYLIST_COVER_DIRECTORY);
        let other = std::process::id().wrapping_add(1);
        let gone = [
            covers.join("0123456789abcdef.tmp"),
            covers.join("0123456789abcdef-128-8.tmp"),
            cache.join("lyrics-search-v1.tmp"),
            mpris.join(format!("0123456789abcdef.jpg.part{other}")),
            data.join("window.txt.tmp"),
            data.join("track-loudness.tmp"),
            data.join(".hidden_tracks.txt.123.4.tmp"),
            data.join(".playlists.txt.123.0.tmp"),
            playlist_covers.join(".0123abcd-0123-4567-89ab-0123456789ab.jpg.tmp"),
        ];
        let stay = [
            covers.join("0123456789abcdef.rgba"),
            covers.join("0123456789abcdef.meta"),
            covers.join("my song.tmp"),
            covers.join("0123456789abcdef-x-8.tmp"),
            cache.join("notes.tmp"),
            mpris.join("0123456789abcdef.jpg"),
            mpris.join(format!("0123456789abcdef.jpg.part{}", std::process::id())),
            data.join("hidden_tracks.txt"),
            data.join(".hidden_tracks.txt.tmp"),
            data.join(".favorites.txt.123.4.tmp"),
            data.join("my.tmp"),
            playlist_covers.join("0123abcd-0123-4567-89ab-0123456789ab.jpg"),
            playlist_covers.join(".holiday.jpg.tmp"),
        ];
        for p in gone.iter().chain(&stay) {
            put(p);
        }
        // A folder of one of the names stays too.
        let folder = covers.join("fedcba9876543210.tmp");
        fs::create_dir_all(&folder).unwrap();
        // Fresh: a writer may be at it.
        assert_eq!(sweep_older_than(&data, &cache, STALE_TEMP_AGE), 0);
        assert!(gone.iter().all(|p| p.exists()));
        assert_eq!(sweep_older_than(&data, &cache, Duration::ZERO), gone.len());
        for p in &gone {
            assert!(!p.exists(), "{} stays", p.display());
        }
        for p in &stay {
            assert!(p.exists(), "{} went", p.display());
        }
        assert!(folder.is_dir());
        let _ = fs::remove_dir_all(&root);
    }
}
