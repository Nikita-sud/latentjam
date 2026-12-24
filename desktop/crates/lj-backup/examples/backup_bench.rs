// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Measures a backup of a large device: `backup_bench <phase> <folder> [listens] [playlist rows]`.
//! Phase `make` writes a data folder of that size into `<folder>/data` (30,000 songs with long
//! names that are not Latin), `export` backs it up to `<folder>/big.ljbackup`, `read` reads and
//! checks that file, `merge` and `replace` restore it into `<folder>/data`, `fresh` into an empty
//! folder. One phase a run: peak memory is read from outside (`/usr/bin/time -l`, `-v` on Linux).

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Instant;

use lj_backup::engine::pending_settings_of;
use lj_backup::{
    export_to_path, read_backup, restore_from_path, DesktopSettings, KnownTracks, RestoreMode,
    Sections, Snapshot,
};
use lj_history::{ListenEvent, ListenOrigin, ListenStart};
use lj_library::playlist::{PlaylistSerializer, PLAYLISTS_FILE_NAME};
use lj_library::{Playlist, TrackDescriptor, TrackId};

const TRACKS: usize = 30_000;
const PLAYLIST_ROWS: usize = 30_000;

fn id(track: usize) -> String {
    format!(
        "/Музыка/Исполнитель {}/Альбом {}/{track:05} Песня.flac",
        track % 700,
        track % 90
    )
}

fn library() -> KnownTracks {
    KnownTracks {
        tracks: (0..TRACKS)
            .map(|t| TrackDescriptor {
                id: TrackId(id(t)),
                title: Some(format!("Песня с длинным названием {t}")),
                artist: Some(format!("Исполнитель {}", t % 700)),
                album: Some(format!("Альбом {}", t % 90)),
                duration_ms: Some(200_000 + t as i64),
                ..Default::default()
            })
            .collect(),
        missing: Default::default(),
    }
}

/// The settings of a desktop never changed, read from a document of the defaults.
fn desktop() -> DesktopSettings {
    let mut settings = lj_backup::settings::BackupSettings::phone_defaults();
    settings.album_folders = Some(Default::default());
    settings.smart_enabled = Some(true);
    settings.learn_from_habits = Some(true);
    settings.adaptive_crossfade = Some(false);
    settings.custom_equalizer_presets = Some(Vec::new());
    let text = lj_backup::codec::encode(&Snapshot::empty(0, settings)).expect("settings");
    pending_settings_of(text.as_bytes()).expect("settings")
}

fn make(data: &Path, listens: usize, rows: usize) {
    std::fs::create_dir_all(data).expect("folder");
    let log = std::fs::File::create(data.join("listening_history.log")).expect("log");
    let mut log = std::io::BufWriter::new(log);
    for i in 0..listens {
        let event = ListenEvent::new(
            id(i % TRACKS),
            1_600_000_000_000 + i as i64 * 150_000,
            190_000,
            Some(200_000),
            i % 5 != 0,
            i % 11 == 0,
        )
        .with_shuffle_mode("SMART")
        .with_listened_ms(180_000)
        .with_origin(ListenOrigin::new(
            Some(ListenStart::AutoAdvance),
            Some(i as i32 % 40 + 1),
            Some("playlist:mix"),
        ));
        writeln!(log, "{}", event.serialize()).expect("log");
    }
    log.flush().expect("log");
    let lists = std::fs::File::create(data.join(PLAYLISTS_FILE_NAME)).expect("playlists");
    let mut lists = std::io::BufWriter::new(lists);
    let mut left = rows;
    let mut index = 0;
    while left > 0 {
        let size = left.min(PLAYLIST_ROWS);
        let tracks = (0..size).map(|t| id((t + index) % TRACKS)).collect();
        let list = Playlist::new(format!("list-{index}"), format!("Подборка {index}"), tracks);
        writeln!(lists, "{}", PlaylistSerializer::serialize(&list)).expect("playlists");
        left -= size;
        index += 1;
    }
    lists.flush().expect("playlists");
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let phase = args.get(1).map_or("", String::as_str);
    let folder = PathBuf::from(args.get(2).expect("a folder"));
    let number = |at: usize| args.get(at).and_then(|a| a.parse().ok()).unwrap_or(0);
    let data = folder.join("data");
    let file = folder.join("big.ljbackup");
    let started = Instant::now();
    let restore = |data: &Path, mode| {
        let report = restore_from_path(
            &file,
            data,
            &mut library(),
            &desktop(),
            mode,
            &Sections::default(),
        )
        .expect("restored");
        println!(
            "{} listens, {} playlists",
            report.listening_events_applied, report.playlists_applied
        );
    };
    match phase {
        "make" => make(&data, number(3), number(4)),
        "export" => {
            let report = export_to_path(&data, &mut library(), &desktop(), 5, &file);
            println!("{:?}", report.expect("exported"));
        }
        "read" => {
            let snapshot = read_backup(&file).expect("read");
            println!("{} listens", snapshot.listening_history.len());
        }
        "merge" => restore(&data, RestoreMode::Merge),
        "replace" => restore(&data, RestoreMode::Replace),
        "fresh" => {
            let empty = folder.join("fresh");
            std::fs::create_dir_all(&empty).expect("folder");
            restore(&empty, RestoreMode::Replace);
        }
        _ => panic!("make, export, read, merge, replace or fresh"),
    }
    println!("{phase}: {:.2} s", started.elapsed().as_secs_f64());
}
