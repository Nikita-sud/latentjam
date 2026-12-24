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
use crate::app::extra::Dialog;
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
    let _ = a.take_restored_settings(d);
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
