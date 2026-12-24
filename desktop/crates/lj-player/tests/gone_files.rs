// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Files that are gone when the library is scanned again leave the queue, the kept one after a
//! restart too; those of a drive that is not there stay (`queueRetentionIds`). Real scans of
//! real files, real play; no sound device is opened.

mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use common::*;
use lj_player::{Command, RepeatMode, TrackDescriptor};

fn song(folder: &Path, title: &str) -> TrackDescriptor {
    std::fs::create_dir_all(folder).unwrap();
    let path = folder.join(format!("{title}.flac"));
    write_flac(&path, RATE, &level(3277, 2.0, RATE));
    TrackDescriptor {
        id: lj_core::track_key(&path),
        ..track(&path, title, 2_000)
    }
}

/// What the window tells the player when a scan of `folders` has ended.
fn rescan(folders: &[PathBuf], cache: &Path) -> Command {
    let scan = lj_core::library::scan(folders, cache, &lj_audio::OwnTagReader, &mut |_| {});
    Command::Rescanned {
        found: scan.tracks.into(),
        reach: Arc::new(scan.reach),
    }
}

fn titles(rig: &mut Rig) -> Vec<String> {
    let state = rig.core.publish_now();
    state.queue.iter().filter_map(|t| t.title.clone()).collect()
}

#[test]
fn files_gone_after_a_rescan_leave_the_queue_and_an_unplugged_drive_empties_nothing() {
    let dir = temp_dir("gone-files");
    let (disk, drive, cache) = (dir.join("disk"), dir.join("drive"), dir.join("cache"));
    let songs = [
        song(&disk, "a"),
        song(&disk, "b"),
        song(&disk, "c"),
        song(&drive, "d"),
    ];
    let outside = song(&dir.join("elsewhere"), "outside");
    let folders = [disk.clone(), drive.clone()];
    let data = dir.join("data");
    let mut rig = Rig::new(config(Some(data.clone())));
    rig.send(Command::PlayTracks {
        tracks: songs.to_vec(),
        index: 1,
    });
    rig.send(Command::AddToQueue(vec![outside]));
    rig.run_ms(300);
    rig.send(rescan(&folders, &cache));
    assert_eq!(titles(&mut rig), ["a", "b", "c", "d", "outside"]);

    // The drive goes: nothing of it is proven gone.
    std::fs::rename(&drive, dir.join("unplugged")).unwrap();
    rig.send(rescan(&folders, &cache));
    assert_eq!(titles(&mut rig), ["a", "b", "c", "d", "outside"]);
    // Nor does taking a folder off the list prove anything.
    rig.send(rescan(std::slice::from_ref(&drive), &cache));
    assert_eq!(titles(&mut rig), ["a", "b", "c", "d", "outside"]);

    // Deleted among files that are still there: the playing one plays to its end first.
    std::fs::remove_file(disk.join("b.flac")).unwrap();
    rig.send(rescan(&folders, &cache));
    rig.run_ms(300);
    assert_eq!(titles(&mut rig), ["a", "b", "c", "d", "outside"]);
    assert_eq!(playing(&mut rig), (Some("b".to_string()), true));
    rig.run_ms(2_000);
    assert_eq!(titles(&mut rig), ["a", "c", "d", "outside"]);
    let state = rig.core.publish_now().clone();
    assert_eq!(
        state.track.and_then(|t| t.title.clone()).as_deref(),
        Some("c")
    );
    assert!(state.playing);
    rig.send(Command::Shutdown);
    drop(rig);

    // The queue kept from last time, before anything plays.
    let mut rig = Rig::new(config(Some(data)));
    std::fs::remove_file(disk.join("a.flac")).unwrap();
    rig.send(rescan(&folders, &cache));
    assert_eq!(titles(&mut rig), ["c", "d", "outside"]);
    let state = rig.core.publish_now().clone();
    assert_eq!(
        state.track.and_then(|t| t.title.clone()).as_deref(),
        Some("c")
    );
    assert!(!state.playing);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A file opened from outside the library is in no scan, and stays wherever it lies.
#[test]
fn an_opened_file_stays_after_a_rescan() {
    let dir = temp_dir("gone-opened");
    let disk = dir.join("disk");
    let kept = song(&disk, "kept");
    let opened = song(&disk.join("sub"), "opened");
    let mut rig = Rig::new(config(None));
    let path = PathBuf::from(opened.audio_uri.unwrap());
    rig.send(Command::OpenFiles(vec![path.clone()]));
    rig.send(Command::AddToQueue(vec![kept]));
    rig.run_ms(300);
    let before = titles(&mut rig);
    std::fs::remove_file(path).unwrap();
    rig.send(rescan(&[disk], &dir.join("cache")));
    assert_eq!(titles(&mut rig), before);
    assert_eq!(before.len(), 2);
    let _ = std::fs::remove_dir_all(&dir);
}

fn playing(rig: &mut Rig) -> (Option<String>, bool) {
    let state = rig.core.publish_now();
    let title = state.track.as_ref().and_then(|t| t.title.clone());
    (title, state.playing)
}

/// The playing file is deleted: its song is heard out once, whatever repeats, and then leaves.
#[test]
fn a_deleted_file_that_plays_is_heard_out_once() {
    let dir = temp_dir("gone-playing");
    let disk = dir.join("disk");
    let cache = dir.join("cache");
    let folders = [disk.clone()];
    for repeat in [RepeatMode::Off, RepeatMode::All, RepeatMode::One] {
        let songs = [song(&disk, "a"), song(&disk, "b"), song(&disk, "c")];
        let mut rig = Rig::new(config(None));
        rig.send(Command::SetRepeat(repeat));
        // Twice in the queue: its other row is not played either.
        rig.send(Command::PlayTracks {
            tracks: [&songs[..2], &songs[..1], &songs[2..]].concat(),
            index: 0,
        });
        rig.run_ms(500);
        std::fs::remove_file(disk.join("a.flac")).unwrap();
        rig.send(rescan(&folders, &cache));
        rig.run_ms(1_000);
        assert_eq!(playing(&mut rig), (Some("a".into()), true), "{repeat:?}");
        rig.run_ms(1_000);
        assert_eq!(playing(&mut rig), (Some("b".into()), true), "{repeat:?}");
        assert_eq!(titles(&mut rig), ["b", "c"], "{repeat:?}");
        assert_eq!(rig.core.publish_now().last_error, None);
    }

    // The last song of the queue: the music ends with it.
    let songs = [song(&disk, "a"), song(&disk, "b")];
    let mut rig = Rig::new(config(None));
    rig.send(Command::PlayTracks {
        tracks: songs.to_vec(),
        index: 1,
    });
    rig.run_ms(500);
    std::fs::remove_file(disk.join("b.flac")).unwrap();
    rig.send(rescan(&folders, &cache));
    // Back from the trash before its end: it stays.
    song(&disk, "b");
    rig.send(rescan(&folders, &cache));
    std::fs::remove_file(disk.join("a.flac")).unwrap();
    rig.send(rescan(&folders, &cache));
    assert_eq!(titles(&mut rig), ["b"]);
    std::fs::remove_file(disk.join("b.flac")).unwrap();
    song(&disk, "c");
    rig.send(rescan(&folders, &cache));
    rig.run_ms(1_000);
    assert_eq!(playing(&mut rig), (Some("b".into()), true));
    rig.run_ms(1_500);
    assert_eq!(titles(&mut rig), Vec::<String>::new());
    assert!(!playing(&mut rig).1);
    let _ = std::fs::remove_dir_all(&dir);
}
