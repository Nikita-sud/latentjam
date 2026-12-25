// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! A restore's settings in the real window over temp folders: taken at once after a restore, and
//! at the next start when the program was stopped before it took them. Both end in the same
//! settings, the window's and the player's, on disk. Nothing plays; no music file exists.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use lj_backup::codec::{self, Snapshot};
use lj_backup::settings::{BackupSettings, ThemeMode, TrackColorMode, CUSTOM_ACCENT_PALETTE};
use lj_core::AppDirs;
use lj_player::{Player, PlayerConfig, PlayerCore};

use super::*;
use crate::app::extra::{Dialog, X};
use crate::Deps;

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("lj-ui-backup-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    crate::test_wait::gone_after_test(&dir);
    std::fs::create_dir_all(dir.join("data")).expect("data folder");
    std::fs::create_dir_all(dir.join("cache")).expect("cache folder");
    dir
}

/// The program's parts as `main` joins them, over a silent output and no analysis models.
fn deps(root: &Path) -> Deps {
    let dirs = AppDirs {
        data: root.join("data"),
        cache: root.join("cache"),
    };
    let mut core = PlayerCore::new(
        PlayerConfig {
            data_dir: Some(dirs.data.clone()),
            ..PlayerConfig::default()
        },
        Arc::new(lj_audio::AppDecoders),
        Box::new(lj_audio::NullOutput::new(None)),
    );
    let smart = Arc::new(lj_smart_service::SmartService::start(
        lj_smart_service::ServiceConfig::new(dirs.data.clone()),
    ));
    core.set_smart_planner(smart.planner());
    let player = Arc::new(Player::start(core));
    smart.connect(player.sender());
    let mut config = lj_app_analysis::Config::for_app(dirs.data.clone());
    config.models_dir = Some(root.join("models"));
    let analysis = Arc::new(lj_app_analysis::Analysis::start(config));
    Deps {
        dirs,
        tag_reader: Arc::new(lj_audio::OwnTagReader),
        player,
        analysis,
        smart,
        outside: Default::default(),
        writing: Default::default(),
    }
}

/// A backup whose settings differ from a new desktop's in the window's switches and the player's.
fn backup_file(root: &Path) -> PathBuf {
    let mut s = BackupSettings::phone_defaults();
    s.theme_mode = ThemeMode::Dark;
    s.remember_searches = false;
    s.album_folders = Some(BTreeSet::from(["0:/albums".to_owned()]));
    s.smart_queue_length = 40;
    s.artist_variety = 4;
    s.crossfade_seconds = 6;
    s.normalize_volume = true;
    s.adaptive_crossfade = Some(true);
    // "speaker" at -6 dB.
    s.output_levels = Some("737065616b6572:-600".to_owned());
    s.track_color_mode = TrackColorMode::Custom;
    s.appearance.custom_accent = CUSTOM_ACCENT_PALETTE[2];
    s.appearance.pure_black = true;
    let mut snapshot = Snapshot::empty(5_000, s);
    snapshot.recent_searches = vec!["weeknd".to_owned()];
    let path = root.join("backup.ljbackup");
    std::fs::write(&path, codec::encode(&snapshot).expect("a backup")).expect("written");
    path
}

/// Runs a Task the window gave to its end: the messages it produces.
fn finish(task: Task<Message>) -> Vec<Message> {
    use iced::futures::StreamExt as _;
    let Some(stream) = iced_runtime::task::into_stream(task) else {
        return Vec::new();
    };
    iced::futures::executor::block_on(
        stream
            .filter_map(|action| async move {
                match action {
                    iced_runtime::Action::Output(m) => Some(m),
                    _ => None,
                }
            })
            .collect(),
    )
}

/// Waits for the window's own thread to have done its part (no timing is asserted: a minute is
/// only there so that a broken run ends).
fn until(what: &str, done: impl Fn() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(60), "never: {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn pending(root: &Path) -> PathBuf {
    root.join("data").join(lj_backup::PENDING_SETTINGS_FILE)
}

/// The settings the window and the player keep on disk, read as the next start reads them.
fn on_disk(root: &Path) -> (crate::settings::Settings, (i32, bool, bool)) {
    assert!(crate::settings::Settings::wait_saved(&root.join("data")));
    let window = crate::settings::Settings::load(&root.join("data"));
    let d = deps(root);
    let s = d.player.state();
    d.player.shutdown();
    (
        window,
        (
            s.crossfade_seconds,
            s.normalize_volume,
            s.adaptive_crossfade,
        ),
    )
}

#[test]
fn a_restore_the_program_was_stopped_in_gives_the_settings_an_uninterrupted_one_gives() {
    // Not stopped: the restore as the window runs it, and its settings taken at once.
    let whole = scratch("whole");
    let path = backup_file(&whole);
    let (mut a, _) = App::boot(deps(&whole));
    a.x.dialog = Some(Dialog::Backup(Box::new(Ask {
        path: path.clone(),
        sections: Sections::default(),
        replace: false,
    })));
    let done = finish(a.update(Message::Backup(Bk::Merge)));
    assert!(
        matches!(done.as_slice(), [Message::Backup(Bk::Restored(r))] if r.settings.is_some()),
        "{done:?}"
    );
    for m in done {
        let _ = a.update(m);
    }
    assert_eq!(a.settings.theme, crate::settings::ThemePref::Dark);
    until("the note goes once the settings are saved", || {
        !pending(&whole).exists()
    });
    // Killed here, the program would find them: the player's file has them already.
    let file = whole.join("data").join(lj_player::persist::FILE_NAME);
    let saved = lj_player::persist::load(&file).expect("the player's file");
    assert_eq!(
        (
            saved.crossfade_seconds,
            saved.normalize_volume,
            saved.adaptive_crossfade
        ),
        (6, true, true)
    );
    let levels = lj_player::levels::for_backup(saved.output_levels.as_deref());
    assert_eq!(levels.as_deref(), Some("737065616b6572:-600"));
    assert_eq!(a.backup_settings().output_levels, None, "not told yet");
    a.deps.player.shutdown();
    drop(a);
    let expected = on_disk(&whole);
    assert_eq!(expected.1, (6, true, true));
    assert!(!expected.0.remember_searches);
    assert_eq!(expected.0.smart_queue_length, 40);

    // Stopped before the window took them: the files are restored (by the commit, or by
    // `recover` at the start for a commit cut off: `lj_backup`'s own test), the window never
    // heard of it. The next start takes them.
    let stopped = scratch("stopped");
    let path = backup_file(&stopped);
    let (mut a, _) = App::boot(deps(&stopped));
    let job = a.backup_job();
    a.deps.player.shutdown();
    drop(a);
    let r = restore_job(job, &path, RestoreMode::Merge, Sections::default());
    assert!(r.outcome.reload_app && r.settings.is_some());
    assert!(pending(&stopped).exists());
    // As `main` does before the window opens.
    lj_backup::device::recover(&stopped.join("data")).expect("nothing to finish");
    let (a, _) = App::boot(deps(&stopped));
    assert_eq!(a.settings.theme, crate::settings::ThemePref::Dark);
    until("the note goes once the settings are saved", || {
        !pending(&stopped).exists()
    });
    a.deps.player.shutdown();
    drop(a);
    assert_eq!(on_disk(&stopped), expected);

    // And the start after that takes nothing again: a setting changed since stays.
    let mut changed = crate::settings::Settings::load(&stopped.join("data"));
    changed.remember_searches = true;
    changed.save(&stopped.join("data"));
    assert!(crate::settings::Settings::wait_saved(&stopped.join("data")));
    let (a, _) = App::boot(deps(&stopped));
    assert!(a.settings.remember_searches);
    a.deps.player.shutdown();
    drop(a);
    let _ = std::fs::remove_dir_all(&whole);
    let _ = std::fs::remove_dir_all(&stopped);
}

/// Settings changed between the start of a merge and its answer stay beside the backup's.
#[test]
fn settings_changed_while_a_merge_runs_stay_beside_the_backups() {
    use crate::app::extra::X;
    use lj_backup::eq_presets::{self, CustomEqualizerPreset};
    use lj_library::PlaylistSort;
    let preset = |name: &str| CustomEqualizerPreset::new(name, vec![100; 10], 0);
    let order = (PlaylistSort::Title, SongSortDirection::Ascending);
    let root = scratch("meanwhile");
    // It says nothing of SMART and of Smart crossfade.
    let mut s = BackupSettings::phone_defaults();
    s.theme_mode = ThemeMode::Dark;
    s.crossfade_seconds = 6;
    s.album_folders = Some(BTreeSet::from(["0:/file".to_owned()]));
    s.custom_equalizer_presets = Some(vec![preset("File")]);
    let mut orders = lj_library::PlaylistSortOrders::default();
    orders.set_playlist("file", order);
    s.playlist_orders = Some(orders);
    let path = root.join("backup.ljbackup");
    let text = codec::encode(&Snapshot::empty(5_000, s)).expect("a backup");
    std::fs::write(&path, text).expect("written");

    let (mut a, _) = App::boot(deps(&root));
    let (smart, adaptive) = (a.settings.smart_enabled, a.ps.adaptive_crossfade);
    a.x.dialog = Some(Dialog::Backup(Box::new(Ask {
        path,
        sections: Sections::default(),
        replace: false,
    })));
    // The restore has ended; its answer has not reached the window.
    let answer = finish(a.update(Message::Backup(Bk::Merge)));
    let _ = a.update(Message::X(X::MarkAlbum("0:/since".to_owned(), true)));
    let _ = a.update(Message::X(X::AdaptiveCrossfade(!adaptive)));
    a.settings.smart_enabled = !smart;
    a.settings.equalizer_presets = eq_presets::encode(&[preset("Since")]);
    a.settings.playlist_orders.set_playlist("since", order);
    assert_eq!(answer.len(), 1, "{answer:?}");
    for m in answer {
        let _ = a.update(m);
    }

    let now = a.backup_settings();
    assert_eq!(now.theme, ThemeMode::Dark);
    assert_eq!(now.crossfade_seconds, 6);
    assert_eq!(
        now.album_folders,
        BTreeSet::from(["0:/file".to_owned(), "0:/since".to_owned()])
    );
    assert_eq!(
        now.custom_equalizer_presets,
        [preset("Since"), preset("File")]
    );
    assert_eq!(now.playlist_orders.playlist("file"), order);
    assert_eq!(now.playlist_orders.playlist("since"), order);
    assert_eq!(now.smart_enabled, !smart);
    assert_eq!(now.adaptive_crossfade, !adaptive);
    // The note is still known as the one of this restore.
    until("the note goes once the settings are saved", || {
        !pending(&root).exists()
    });
    a.deps.player.shutdown();
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

/// ⌘1…9 follow the restored page order; the menu bar names it.
#[cfg(target_os = "macos")]
#[test]
fn the_menu_bar_names_the_restored_page_order() {
    use crate::app::page_order::{menu_titles, order, MENU};
    let root = scratch("menu");
    let (mut a, _) = App::boot(deps(&root));
    let before = menu_titles(&a.settings);
    let mut d = a.backup_settings();
    d.page_layout = d.page_layout.move_page(order(&a.settings)[0], 1);
    a.apply_backup_settings(&d);
    let now = menu_titles(&a.settings);
    assert_ne!(now, before);
    assert_eq!(MENU.with(|m| m.borrow().clone()), Some(now));
    a.deps.player.shutdown();
}

#[test]
fn a_history_too_long_for_a_backup_is_told_with_its_numbers() {
    let told = message_text(
        RestoreMessage::TooManyListens {
            held: 1_234_567,
            max: 1_000_000,
        },
        0,
    );
    assert!(told.starts_with(s::backup_failed()), "{told}");
    assert!(
        told.contains("1234567") && told.contains("1000000"),
        "{told}"
    );
}

struct NoTags;

impl lj_core::TagReader for NoTags {
    fn read(&self, _: &Path) -> lj_core::Result<lj_core::TagInfo> {
        Ok(lj_core::TagInfo::default())
    }
}

/// The folders as they are now, scanned and taken by the window.
fn rescan(a: &mut App, root: &Path, folders: &[PathBuf]) {
    let cache = root.join("cache");
    let scan = lj_core::library::scan(folders, &cache, &NoTags, &mut |_| {});
    let _ = a.update(Message::ScanFinished(
        a.scan_generation,
        Arc::from(scan.tracks),
        Arc::new(scan.stats),
        Arc::new(scan.reach),
    ));
}

/// A replace drops the songs the scan saw deleted and says how many, and keeps the ones it cannot
/// be sure of: on a drive that is away, or with a save that was interrupted.
#[test]
fn a_replace_brings_no_deleted_song_back_and_keeps_the_ones_that_may_only_be_away() {
    use lj_tags::write::{JournalRecord, JournalState};
    let root = scratch("gone");
    let (music, drive) = (root.join("music"), root.join("drive"));
    std::fs::create_dir_all(&music).unwrap();
    std::fs::create_dir_all(&drive).unwrap();
    let song = |name: &str| music.join(name);
    let (here, deleted, torn) = (song("here.mp3"), song("deleted.mp3"), song("torn.mp3"));
    let away = drive.join("away.mp3");
    for file in [&here, &deleted, &torn, &away] {
        std::fs::write(file, b"x").unwrap();
    }
    let id = |p: &Path| lj_core::track_key(p).0;
    let (mut a, _) = App::boot(deps(&root));
    // Not this test's business: no analysis process.
    a.deps.analysis.set_enabled(false);
    let folders = [music.clone(), drive.clone()];
    rescan(&mut a, &root, &folders);
    assert_eq!(a.x.scanned.len(), 4);
    let all = [&here, &deleted, &torn, &away].map(|p| id(p));
    a.x.stores.toggle_favorites(&all).unwrap();
    let backup = root.join("backup.ljbackup");
    export_job(a.backup_job(), 1_000, &backup).unwrap();

    std::fs::remove_file(&deleted).unwrap();
    std::fs::remove_file(&torn).unwrap();
    std::fs::remove_dir_all(&drive).unwrap();
    let ids = all.each_ref().map(|i| TrackId(i.clone()));
    let gone = |a: &mut App| a.backup_job().library.missing_track_ids(&ids).unwrap();
    // The scan before saw them all; a window that has not scanned yet knows nothing either.
    a.x.scanned_once = false;
    assert!(gone(&mut a).is_empty());
    rescan(&mut a, &root, &folders);
    let state = JournalState::Replacing;
    a.interrupted.records = vec![JournalRecord::new("w", &id(&torn), state, 1, 1)];
    assert_eq!(gone(&mut a), HashSet::from([TrackId(id(&deleted))]));
    // Back since the scan: not gone.
    std::fs::write(&deleted, b"x").unwrap();
    assert!(gone(&mut a).is_empty());
    std::fs::remove_file(&deleted).unwrap();

    let restored = restore_job(
        a.backup_job(),
        &backup,
        RestoreMode::Replace,
        Sections::default(),
    );
    assert!(restored.outcome.reload_app);
    assert_eq!(restored.outcome.unmatched_track_references, 1);
    let hearts = crate::app::data::Stores::open(&root.join("data")).favorite_set;
    assert_eq!(hearts, HashSet::from([&here, &torn, &away].map(|p| id(p))));

    // With no song found the library may only be out of sight.
    a.x.scanned = Arc::from(Vec::new());
    assert!(gone(&mut a).is_empty());
    a.deps.player.shutdown();
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

/// Merging duplicates began while the chooser was open: no backup is written, and it is said. A
/// backup read while a dialog with work in it is open is asked about once that closes.
#[test]
fn a_file_chosen_at_a_busy_moment_is_not_dropped_without_a_word() {
    let root = scratch("busy-moment");
    let (mut a, _) = App::boot(deps(&root));
    let path = backup_file(&root);
    let said = |a: &mut App| a.x.snack.take().map(|snack| snack.text);
    said(&mut a);
    a.dups.busy = true;
    let target = root.join("new.ljbackup");
    for m in [
        Bk::ExportTo(Some(target.clone())),
        Bk::Picked(Some(vec![path.clone()])),
    ] {
        assert!(finish(a.update(Message::Backup(m))).is_empty());
        assert_eq!(said(&mut a).as_deref(), Some(s::lists_busy()));
    }
    assert!(!target.exists() && !a.backup.busy);
    let _ = a.update(Message::Backup(Bk::Read(path.clone(), Ok(()))));
    let _ = a.update(Message::Backup(Bk::Merge));
    assert_eq!(said(&mut a).as_deref(), Some(s::lists_busy()));
    assert!(matches!(a.x.dialog, Some(Dialog::Backup(_))), "still asked");
    a.x.dialog = None;
    a.dups.busy = false;

    let _ = a.update(Message::X(X::NewPlaylist(Arc::from(Vec::new()))));
    assert!(matches!(a.x.dialog, Some(Dialog::Name { .. })));
    let _ = a.update(Message::Backup(Bk::Read(path, Ok(()))));
    assert!(matches!(a.x.dialog, Some(Dialog::Name { .. })));
    let _ = a.update(Message::X(X::Cancel));
    assert!(matches!(a.x.dialog, Some(Dialog::Backup(_))));
    a.deps.player.shutdown();
    let _ = std::fs::remove_dir_all(&root);
}
