// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Settings → Local backup in the real window: the entries are there, an export writes a backup
//! that reads back, a phone's backup restores into the lists and the player with the phone's
//! message, and a file that is no backup changes nothing; a ListenBrainz export and a Last.fm CSV
//! add their listens with the phone's counts, and an import stopped while it reads writes none. Everything happens in temporary
//! folders with synthetic libraries; the window plays into nothing, at the pinned clock. The
//! system's choosers are left out (a test starts after them); the worker threads are the
//! window's own Tasks, run to their end and their messages handed back to the window.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use iced::advanced::layout::{Layout, Limits};
use iced::advanced::renderer::Headless;
use iced::advanced::widget::{Operation, Tree};
use iced::advanced::{clipboard, Shell};
use iced::{mouse, Pixels, Rectangle, Size};
use lj_core::{AppDirs, Track, TrackId};
use lj_player::{Player, PlayerConfig, PlayerCore};

use crate::app::backup::{self, Bk};
use crate::app::extra::{Dialog, PlRef, Section, X};
use crate::app::library::Lib;
use crate::app::{App, Message, Page};
use crate::strings as s;
use crate::Deps;

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("lj-transfer-shots-{}-{name}", std::process::id()));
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
    let mut config = lj_smart_service::ServiceConfig::new(dirs.data.clone());
    config.history = core.history().map(|h| h.shared_history());
    let smart = Arc::new(lj_smart_service::SmartService::start(config));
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

/// More tracks than For You leaves out as queued next, so no page runs short of them.
fn tracks() -> Vec<Track> {
    let count = lj_foryou::inputs::FOR_YOU_QUEUED_EXCLUSION + 8;
    (0..count)
        .map(|i| Track {
            id: TrackId(format!("d{i:02}")),
            path: PathBuf::from(format!("/music/d{i:02}.flac")),
            title: format!("Song {}", i + 1),
            artists: vec![format!("Artist {}", i % 5)],
            credit: None,
            album: Some(format!("Album {}", i / 4 + 1)),
            album_artist: None,
            track_number: Some(i as u32 % 4 + 1),
            disc_number: None,
            year: Some(2021),
            original_year: None,
            genre: None,
            duration_ms: 200_000 + i as u64 * 1_000,
            file_size: 1,
            mtime_ms: 0,
            added_ms: 0,
        })
        .collect()
}

/// The window over `root`, its library read, at the pinned clock, Settings → Local backup open.
fn window(root: &Path) -> App {
    let (mut a, _) = App::boot(deps(root));
    a.set_clock(super::smart_shots::stand_clock());
    let scanned: Arc<[Track]> = Arc::from(tracks());
    a.x.scanned = scanned.clone();
    let lib = Lib::build(scanned);
    let _ = a.update(Message::LibraryReady(a.scan_generation, Arc::new(lib)));
    a.size = Size::new(1280.0, 1600.0);
    let _ = a.update(Message::Go(Page::Settings));
    let _ = a.update(Message::X(X::Section(Section::Backup)));
    a
}

/// Every text the window shows, with where it lies.
struct Texts(Vec<(String, Rectangle)>);

impl Operation for Texts {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }

    fn text(&mut self, _id: Option<&iced::advanced::widget::Id>, bounds: Rectangle, text: &str) {
        self.0.push((text.to_string(), bounds));
    }
}

fn renderer() -> iced::Renderer {
    iced::advanced::graphics::text::font_system()
        .write()
        .expect("font system")
        .load_font(std::borrow::Cow::Borrowed(crate::ROBOTO));
    iced::futures::executor::block_on(<iced::Renderer as Headless>::new(
        crate::theme::REGULAR,
        Pixels(14.0),
        Some("tiny-skia"),
    ))
    .expect("the software renderer")
}

fn texts(r: &iced::Renderer, app: &App) -> Vec<(String, Rectangle)> {
    let mut root = app.view();
    let mut tree = Tree::new(&root);
    let node = root
        .as_widget_mut()
        .layout(&mut tree, r, &Limits::new(Size::ZERO, app.size));
    let mut found = Texts(Vec::new());
    root.as_widget_mut()
        .operate(&mut tree, Layout::new(&node), r, &mut found);
    found.0
}

fn shows(r: &iced::Renderer, app: &App, words: &str) -> bool {
    texts(r, app).iter().any(|(t, _)| t == words)
}

/// The messages a click on the (last drawn) text `words` gives.
fn click_text(r: &iced::Renderer, app: &App, words: &str) -> Vec<Message> {
    let shown = texts(r, app);
    let at = shown
        .iter()
        .rev()
        .find(|(t, _)| t == words)
        .map(|(_, b)| b.center())
        .unwrap_or_else(|| panic!("{words:?} is not on the page: {shown:?}"));
    let mut root = app.view();
    let mut tree = Tree::new(&root);
    let node = root
        .as_widget_mut()
        .layout(&mut tree, r, &Limits::new(Size::ZERO, app.size));
    let viewport = Rectangle::with_size(app.size);
    let mut messages = Vec::new();
    for event in [
        iced::Event::Mouse(mouse::Event::CursorMoved { position: at }),
        iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
        iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
    ] {
        let mut shell = Shell::new(&mut messages);
        root.as_widget_mut().update(
            &mut tree,
            &event,
            Layout::new(&node),
            mouse::Cursor::Available(at),
            r,
            &mut clipboard::Null,
            &mut shell,
            &viewport,
        );
    }
    messages
}

/// Runs a Task the window gave to its end: the messages it produces.
pub(super) fn finish(task: iced::Task<Message>) -> Vec<Message> {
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

fn snack(app: &App) -> Option<&str> {
    app.x.snack.as_ref().map(|s| s.text.as_str())
}

fn wait(what: &str, done: impl Fn() -> bool) {
    crate::test_wait::wait_until(what, crate::test_wait::SLOW_MACHINE, done);
}

/// The data folder's files a backup reads or a restore may write, and their bytes.
fn files(dir: &Path) -> Vec<(&'static str, Option<Vec<u8>>)> {
    lj_backup::engine::FILES
        .iter()
        .map(|name| (*name, std::fs::read(dir.join(name)).ok()))
        .collect()
}

/// A phone's backup of three songs this library holds under other ids, and one it does not:
/// a playlist, two hearts, a listen, and a crossfade with volume normalization.
fn phone_backup() -> String {
    use lj_backup::codec::{self, BackupListen, BackupPlaylist, Snapshot, TrackReference};
    let mut settings = lj_backup::settings::BackupSettings::phone_defaults();
    settings.crossfade_seconds = 5;
    settings.normalize_volume = true;
    let mut snap = Snapshot::empty(1_797_000_000_000, settings);
    let reference = |id: &str, i: usize| TrackReference {
        original_id: id.into(),
        title: Some(format!("Song {}", i + 1).into()),
        artist: Some(format!("Artist {}", i % 5).into()),
        album: Some(format!("Album {}", i / 4 + 1).into()),
        duration_ms: Some(200_000 + i as i64 * 1_000),
    };
    snap.tracks = vec![
        reference("phone:1", 0),
        reference("phone:2", 1),
        reference("phone:3", 2),
        TrackReference {
            original_id: "phone:gone".into(),
            title: Some("Not here".into()),
            artist: Some("Nobody".into()),
            album: Some("Nowhere".into()),
            duration_ms: Some(123_000),
        },
    ];
    snap.playlists = vec![BackupPlaylist::new(
        "pl-1",
        "Road trip",
        1_796_000_000_000,
        vec!["phone:1", "phone:3", "phone:gone"],
    )];
    snap.favorite_track_reference_ids = vec!["phone:2".into(), "phone:1".into()];
    snap.listening_history = vec![BackupListen {
        track_reference_id: "phone:3".into(),
        started_at_ms: 1_796_500_000_000,
        played_ms: 180_000,
        track_duration_ms: Some(202_000),
        completed: true,
        skipped: false,
        shuffle_mode: Some("OFF".into()),
        listened_ms: Some(180_000),
        origin: None,
    }];
    codec::encode(&snap).unwrap()
}

/// Local backup is its own section of Settings, under Data and support beside Privacy and About
/// (the phone's root page), with Export backup and Import backup.
#[test]
fn local_backup_is_a_section_of_settings_with_export_and_import() {
    let root = scratch("entries");
    let r = renderer();
    let a = window(&root);
    assert!(shows(&r, &a, s::set_backup()));
    assert!(shows(&r, &a, s::backup_body()));
    assert!(shows(&r, &a, s::backup_destination()));
    let export = click_text(&r, &a, s::backup_export());
    assert!(
        matches!(export.as_slice(), [Message::Backup(Bk::Export)]),
        "{export:?}"
    );
    let import = click_text(&r, &a, s::backup_import());
    assert!(
        matches!(import.as_slice(), [Message::Backup(Bk::Import)]),
        "{import:?}"
    );
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

/// Export: the file named as the phone names it holds the lists and reads back as a backup.
#[test]
fn an_export_writes_a_backup_that_reads_back() {
    let root = scratch("export");
    let r = renderer();
    let mut a = window(&root);
    let ids = vec!["d01".to_string(), "d04".to_string()];
    a.x.stores.toggle_favorites(&ids).unwrap();
    let _ = a.update(Message::X(X::Crossfade(7)));
    let out = root.join("out");
    std::fs::create_dir_all(&out).unwrap();
    let path = out.join(lj_backup::suggested_file_name(a.clock.now_ms()));
    assert!(path
        .to_string_lossy()
        .ends_with("latentjam-backup-1797424200000.ljbackup"));

    let task = a.update(Message::Backup(Bk::ExportTo(Some(path.clone()))));
    assert!(a.backup.busy);
    // The buttons wait while it runs.
    assert!(click_text(&r, &a, s::backup_export()).is_empty());
    let done = finish(task);
    assert!(
        matches!(
            done.as_slice(),
            [Message::Backup(Bk::Exported(Ok((0, None))))]
        ),
        "{done:?}"
    );
    let _ = a.update(done.into_iter().next().unwrap());
    assert!(!a.backup.busy);
    assert_eq!(snack(&a), Some(s::backup_exported()));

    let snap = lj_backup::read_backup(&path).expect("a backup");
    assert_eq!(snap.favorite_track_reference_ids.len(), 2);
    assert_eq!(snap.settings.crossfade_seconds, 7);
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

/// Restore of a phone's backup: the question, Merge, then the playlist and hearts are the
/// library's tracks, the listen is in the player's log, the player takes the crossfade, and the
/// message counts the reference that matched nothing.
#[test]
fn a_phone_backup_restores_lists_history_and_settings_with_the_phones_message() {
    let root = scratch("restore");
    let r = renderer();
    let mut a = window(&root);
    let path = root.join("phone.ljbackup");
    std::fs::write(&path, phone_backup()).unwrap();

    let read = finish(a.update(Message::Backup(Bk::Picked(Some(vec![path.clone()])))));
    assert!(
        matches!(read.as_slice(), [Message::Backup(Bk::Read(_, Ok(())))]),
        "{read:?}"
    );
    let _ = a.update(read.into_iter().next().unwrap());
    assert!(matches!(a.x.dialog, Some(Dialog::Backup(_))));
    assert!(shows(&r, &a, s::backup_import_title()));
    for part in backup::Part::ALL {
        assert!(shows(&r, &a, part.label()), "{part:?}");
    }

    // Replace asks first, and Cancel there goes back to the question.
    let replace = click_text(&r, &a, s::backup_replace());
    assert!(matches!(
        replace.as_slice(),
        [Message::Backup(Bk::AskReplace)]
    ));
    let _ = a.update(replace.into_iter().next().unwrap());
    assert!(shows(&r, &a, s::backup_replace_warning()));
    let back = click_text(&r, &a, s::cancel());
    let _ = a.update(back.into_iter().next().unwrap());
    assert!(shows(&r, &a, s::backup_import_title()));

    // No section chosen: neither Merge nor Replace.
    for part in backup::Part::ALL {
        let _ = a.update(Message::Backup(Bk::Toggle(part)));
    }
    assert!(click_text(&r, &a, s::backup_merge()).is_empty());
    for part in backup::Part::ALL {
        let _ = a.update(Message::Backup(Bk::Toggle(part)));
    }

    let merge = click_text(&r, &a, s::backup_merge());
    assert!(matches!(merge.as_slice(), [Message::Backup(Bk::Merge)]));
    let task = a.update(merge.into_iter().next().unwrap());
    assert!(a.x.dialog.is_none() && a.backup.busy);
    let restored = finish(task);
    assert!(
        matches!(restored.as_slice(), [Message::Backup(Bk::Restored(_))]),
        "{restored:?}"
    );
    let _ = a.update(restored.into_iter().next().unwrap());
    assert!(!a.backup.busy);
    let playlist = &a.x.stores.playlist_list;
    assert_eq!(playlist.len(), 1, "{playlist:?}");
    assert_eq!(playlist[0].name, "Road trip");
    assert_eq!(playlist[0].track_ids, ["d00", "d02"]);
    assert_eq!(a.x.stores.favorite_list, ["d01", "d00"]);
    assert_eq!(snack(&a), Some(s::backup_restored_unmatched(1).as_str()));
    assert_eq!(a.ps.crossfade_seconds, 5);
    assert!(a.ps.normalize_volume);
    let player = a.deps.player.clone();
    wait("the player's crossfade", || {
        player.state().crossfade_seconds == 5 && player.state().normalize_volume
    });
    // The player read the restored log again: the phone's listen is the library's song.
    let history = player.shared_history().expect("the player's log");
    wait("the restored listen", || {
        history
            .all_events()
            .unwrap()
            .iter()
            .any(|e| e.track_id.as_str() == "d02")
    });
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

/// A file that is no backup: "not a valid backup", no question, and the data folder as it was.
#[test]
fn a_file_that_is_no_backup_changes_nothing() {
    let root = scratch("invalid");
    let mut a = window(&root);
    a.x.stores.toggle_favorites(&["d03".to_string()]).unwrap();
    // The window records the heart's time as it takes the change (a file a backup carries too).
    let _ = a.update(Message::Nothing);
    let before = files(&root.join("data"));
    let path = root.join("notes.ljbackup");
    std::fs::write(&path, "LATENTJAM-LOCAL-BACKUP\t99\nnonsense\n").unwrap();

    let read = finish(a.update(Message::Backup(Bk::Picked(Some(vec![path.clone()])))));
    assert!(
        matches!(
            read.as_slice(),
            [Message::Backup(Bk::Read(
                _,
                Err(lj_backup::RestoreMessage::Invalid)
            ))]
        ),
        "{read:?}"
    );
    let _ = a.update(read.into_iter().next().unwrap());
    assert!(a.x.dialog.is_none() && !a.backup.busy);
    assert_eq!(snack(&a), Some(s::backup_invalid()));
    // Restored all the same (a file changed after it was read): refused, nothing written.
    let restored = backup::restore_job(
        a.backup_job(),
        &path,
        lj_backup::RestoreMode::Replace,
        Default::default(),
    );
    assert!(!restored.outcome.reload_app);
    let _ = a.update(Message::Backup(Bk::Restored(Arc::new(restored))));
    assert_eq!(snack(&a), Some(s::backup_invalid()));
    assert_eq!(files(&root.join("data")), before);
    assert_eq!(a.x.stores.favorite_list, ["d03"]);
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

/// The listens of a file, as the player's log holds them: (track, start in seconds).
fn logged(app: &App) -> Vec<(String, i64)> {
    let history = app.deps.player.shared_history().expect("the player's log");
    let mut out: Vec<(String, i64)> = history
        .all_events()
        .unwrap()
        .iter()
        .map(|e| (e.track_id.as_str().to_owned(), e.started_at_ms / 1000))
        .collect();
    out.sort();
    out
}

/// Hands the messages of a finished import to the window.
fn take(a: &mut App, messages: Vec<Message>) {
    for m in messages {
        let _ = a.update(m);
    }
}

/// A ListenBrainz export (JSON Lines) and a Last.fm CSV, each picked, read on its thread and
/// folded into the player's log; the phone's summary counts them, and its "Turn on" switches on
/// "Learn from my habits".
#[test]
fn a_listenbrainz_export_and_a_last_fm_csv_add_listens_with_the_phones_counts() {
    use crate::app::listens::Ls;
    let root = scratch("listens");
    let r = renderer();
    let mut a = window(&root);
    // The card's caption, in capitals as every card's.
    assert!(shows(&r, &a, &s::history_import_section().to_uppercase()));
    assert!(shows(&r, &a, s::history_import_body()));
    let pick = click_text(&r, &a, s::history_import());
    assert!(
        matches!(pick.as_slice(), [Message::Listens(Ls::Pick)]),
        "{pick:?}"
    );

    let listens = root.join("listens.jsonl");
    std::fs::write(
        &listens,
        "{\"listened_at\": 1796000000, \"track_metadata\": {\"artist_name\": \"Artist 0\", \"track_name\": \"Song 1\", \"release_name\": \"Album 1\"}}\n\
         {\"listened_at\": 1796000600, \"track_metadata\": {\"artist_name\": \"Artist 1\", \"track_name\": \"Song 2\", \"release_name\": \"Album 1\"}}\n\
         {\"listened_at\": 1796001200, \"track_metadata\": {\"artist_name\": \"Nobody\", \"track_name\": \"Not here\"}}\n",
    )
    .unwrap();
    let task = a.update(Message::Listens(Ls::Picked(Some(vec![listens]))));
    assert_eq!(a.listens.progress, Some(0));
    // One at a time: the backup's buttons wait.
    assert!(shows(&r, &a, &s::history_import_progress(0)));
    assert!(click_text(&r, &a, s::backup_export()).is_empty());
    take(&mut a, finish(task));
    assert_eq!(a.listens.progress, None);
    let Some(Dialog::HistoryImported(summary)) = &a.x.dialog else {
        panic!("no summary: {:?}", a.x.dialog.is_some());
    };
    assert_eq!(summary.report.listens_read, 3);
    assert_eq!(summary.report.imported, 2);
    assert!(!summary.offer_habits, "the switch is on already");
    for line in [
        s::history_import_imported(2),
        s::history_import_songs(2),
        s::history_import_not_in_library(1),
        s::history_import_already_present(0),
    ] {
        assert!(shows(&r, &a, &line), "{line}");
    }
    assert!(!shows(&r, &a, s::history_import_habits_hint()));
    assert_eq!(
        logged(&a),
        [
            ("d00".to_string(), 1_796_000_000),
            ("d01".to_string(), 1_796_000_600)
        ]
    );
    let close = click_text(&r, &a, s::close());
    take(&mut a, close);
    assert!(a.x.dialog.is_none());

    // A Last.fm CSV: two new listens and one the log has from the export.
    let _ = a.update(Message::X(X::LearnHabits(false)));
    let csv = root.join("scrobbles.csv");
    std::fs::write(
        &csv,
        "uts,utc_time,artist,artist_mbid,album,album_mbid,track,track_mbid\r\n\
         1796002000,,Artist 2,,Album 1,,Song 3,\r\n\
         1796003000,,Artist 3,,Album 1,,Song 4,\r\n\
         1796000000,,Artist 0,,Album 1,,Song 1,\r\n",
    )
    .unwrap();
    let task = a.update(Message::Listens(Ls::Picked(Some(vec![csv]))));
    take(&mut a, finish(task));
    let Some(Dialog::HistoryImported(summary)) = &a.x.dialog else {
        panic!("no summary");
    };
    assert_eq!(summary.report.imported, 2);
    assert_eq!(summary.report.already_present, 1);
    assert!(summary.offer_habits);
    assert!(shows(&r, &a, &s::history_import_already_present(1)));
    assert!(shows(&r, &a, s::history_import_habits_hint()));
    assert_eq!(logged(&a).len(), 4);
    let on = click_text(&r, &a, s::history_import_habits_on());
    assert!(matches!(on.as_slice(), [Message::Listens(Ls::HabitsOn)]));
    take(&mut a, on);
    assert!(a.settings.learn_from_habits && a.x.dialog.is_none());

    // A file that is neither: the phone's words, and the log as it was.
    let other = root.join("notes.csv");
    std::fs::write(&other, "just some words\nwithout any listens\n").unwrap();
    let task = a.update(Message::Listens(Ls::Picked(Some(vec![other]))));
    take(&mut a, finish(task));
    assert!(a.x.dialog.is_none());
    assert_eq!(snack(&a), Some(s::history_import_invalid()));
    assert_eq!(logged(&a).len(), 4);
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

/// A file picked while the library is being read waits for its songs; Cancel lets it go.
#[test]
fn listens_picked_while_the_library_is_read_wait_for_it() {
    use crate::app::listens::Ls;
    let root = scratch("listens-wait");
    let mut a = window(&root);
    let songs = std::mem::replace(&mut a.x.scanned, Arc::from(Vec::new()));
    let listens = root.join("listens.jsonl");
    std::fs::write(
        &listens,
        "{\"listened_at\": 1796000000, \"track_metadata\": {\"artist_name\": \"Artist 0\", \"track_name\": \"Song 1\"}}\n",
    )
    .unwrap();
    let picked = || Message::Listens(Ls::Picked(Some(vec![listens.clone()])));
    a.scanning = Some(Default::default());
    let task = a.update(picked());
    assert!(finish(task).is_empty());
    assert!(a.listens.running());
    let _ = a.update(Message::Listens(Ls::Cancel));
    assert!(!a.listens.running());
    let _ = a.update(picked());
    assert!(a.listens.running() && snack(&a).is_none());

    a.x.scanned = songs.clone();
    let lib = Arc::new(Lib::build(songs));
    let task = a.update(Message::LibraryReady(a.scan_generation, lib));
    take(&mut a, finish(task));
    let Some(Dialog::HistoryImported(summary)) = &a.x.dialog else {
        panic!("no summary: {:?}", snack(&a));
    };
    assert_eq!(summary.report.imported, 1);
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

/// A backup asked for while the library is being read waits for its songs, and says so: written
/// at once it would name none of them, and restored at once it would find none of them here.
#[test]
fn a_backup_asked_for_while_the_library_is_read_waits_for_it() {
    let root = scratch("backup-wait");
    let r = renderer();
    let mut a = window(&root);
    a.x.stores.toggle_favorites(&["d01".to_string()]).unwrap();
    let songs = std::mem::replace(&mut a.x.scanned, Arc::from(Vec::new()));
    let read = |a: &mut App| {
        a.scanning = None;
        a.x.scanned = songs.clone();
        let lib = Arc::new(Lib::build(songs.clone()));
        let task = a.update(Message::LibraryReady(a.scan_generation, lib));
        take(a, finish(task));
    };

    let target = root.join("early.ljbackup");
    a.scanning = Some(Default::default());
    let task = a.update(Message::Backup(Bk::ExportTo(Some(target.clone()))));
    assert!(finish(task).is_empty());
    assert!(a.backup.busy && !target.exists());
    assert!(shows(&r, &a, s::reading_library()));
    // It can be let go meanwhile, and then nothing is written.
    let cancel = click_text(&r, &a, s::cancel());
    assert!(
        matches!(cancel.as_slice(), [Message::Backup(Bk::CancelWait)]),
        "{cancel:?}"
    );
    take(&mut a, cancel);
    assert!(!a.transfer_busy() && !shows(&r, &a, s::reading_library()));
    read(&mut a);
    assert!(!target.exists());

    a.x.scanned = Arc::from(Vec::new());
    a.scanning = Some(Default::default());
    let _ = a.update(Message::Backup(Bk::ExportTo(Some(target.clone()))));
    assert!(a.backup.busy);
    read(&mut a);
    assert!(!a.backup.busy);
    let written = lj_backup::read_backup(&target).expect("a backup");
    let named = written
        .tracks
        .iter()
        .any(|t| t.title.as_deref() == Some("Song 2"));
    assert!(named, "{:?}", written.tracks);

    let path = root.join("phone.ljbackup");
    std::fs::write(&path, phone_backup()).unwrap();
    a.x.scanned = Arc::from(Vec::new());
    a.scanning = Some(Default::default());
    let _ = a.update(Message::Backup(Bk::Read(path, Ok(()))));
    assert!(finish(a.update(Message::Backup(Bk::Merge))).is_empty());
    assert!(a.backup.busy && a.x.dialog.is_none());
    read(&mut a);
    assert!(!a.backup.busy);
    let playlist = &a.x.stores.playlist_list;
    assert_eq!(playlist.len(), 1, "{playlist:?}");
    assert_eq!(playlist[0].track_ids, ["d00", "d02"]);
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

/// A playlist exported while the library is being read is written once its songs are known, not
/// without them; one whose songs are all known is written at once.
#[test]
fn a_playlist_exported_while_the_library_is_read_keeps_its_songs() {
    use crate::app::m3u::{Asked, M3};
    let root = scratch("m3u-wait");
    let mut a = window(&root);
    let asked = Arc::new(Asked {
        name: "Mix".into(),
        ids: vec!["d01".into(), "d02".into()],
        relative: false,
    });
    let to = |path: &PathBuf| Message::M3u(M3::ExportTo(asked.clone(), Some(path.clone())));
    let (known, early) = (root.join("known.m3u8"), root.join("early.m3u8"));
    a.scanning = Some(Default::default());
    let task = a.update(to(&known));
    take(&mut a, finish(task));
    assert!(known.exists() && a.x.m3u_exports_waiting.is_empty());

    let songs = std::mem::replace(&mut a.x.scanned, Arc::from(Vec::new()));
    a.lib = Default::default();
    let _ = a.update(to(&early));
    // Below the words that the first one is saved.
    let words = snack(&a).and_then(|words| words.lines().last());
    assert_eq!(words, Some(s::reading_library()));
    assert!(!early.exists());
    a.x.scanned = songs.clone();
    let lib = Arc::new(Lib::build(songs));
    let task = a.update(Message::LibraryReady(a.scan_generation, lib));
    take(&mut a, finish(task));
    let same = |p: &PathBuf| std::fs::read_to_string(p).expect("a playlist file");
    assert!(same(&early).contains("d02.flac"));
    assert_eq!(same(&early), same(&known));
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

/// While the first scan runs nothing is said to be empty.
#[test]
fn pages_without_songs_yet_say_the_library_is_being_read() {
    let root = scratch("first-scan");
    let r = renderer();
    let mut a = window(&root);
    a.x.stores
        .create_playlist("Mix", &["d01".to_string()])
        .unwrap();
    let id = a.x.stores.playlist_list[0].id.clone();
    a.lib = Default::default();
    a.x.scanned = Arc::from(Vec::new());
    a.dups.asked = true;
    let _ = a.update(Message::X(X::Section(Section::Library)));
    for (page, empty) in [
        (Page::Playlist(PlRef::User(id)), s::playlist_empty()),
        (Page::Settings, s::dup_empty()),
    ] {
        let _ = a.update(Message::Go(page));
        a.scanning = Some(Default::default());
        let at = format!("{:?}", a.page);
        assert!(shows(&r, &a, s::reading_library()), "{at}");
        assert!(!shows(&r, &a, empty), "{at}");
        a.scanning = None;
        assert!(shows(&r, &a, empty), "{at}");
    }
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

/// Cancel while the import reads: nothing is written and nothing is said. The export comes
/// through a pipe that the test fills only after Cancel, so the stop always comes first.
#[cfg(unix)]
#[test]
fn an_import_cancelled_while_it_reads_writes_nothing() {
    use crate::app::listens::Ls;
    use std::io::Write as _;
    let root = scratch("cancel");
    let r = renderer();
    let mut a = window(&root);
    let pipe = root.join("export.jsonl");
    let made = std::process::Command::new("mkfifo")
        .arg(&pipe)
        .status()
        .expect("mkfifo");
    assert!(made.success());
    let task = a.update(Message::Listens(Ls::Picked(Some(vec![pipe.clone()]))));
    assert!(a.listens.running());
    let cancel = click_text(&r, &a, s::cancel());
    assert!(
        matches!(cancel.as_slice(), [Message::Listens(Ls::Cancel)]),
        "{cancel:?}"
    );
    take(&mut a, cancel);
    let mut writer = std::fs::OpenOptions::new().write(true).open(&pipe).unwrap();
    writer
        .write_all(
            b"{\"listened_at\": 1796000000, \"track_metadata\": {\"artist_name\": \"Artist 0\", \"track_name\": \"Song 1\"}}\n",
        )
        .unwrap();
    drop(writer);
    let done = finish(task);
    assert!(
        matches!(
            done.last(),
            Some(Message::Listens(Ls::Done(
                _,
                Err(crate::app::listens::Failure::Cancelled)
            )))
        ),
        "{done:?}"
    );
    take(&mut a, done);
    assert!(!a.listens.running());
    assert!(a.x.dialog.is_none() && a.x.snack.is_none());
    assert!(logged(&a).is_empty());
    assert!(shows(&r, &a, s::history_import()));
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}
