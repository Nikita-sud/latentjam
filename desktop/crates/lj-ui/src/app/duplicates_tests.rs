// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Settings → Library → Audio duplicates in the real window over a synthetic library in a temp
//! folder: "Find duplicates", the group card, the merge question, the merge and its Undo, and
//! "Not duplicates". The tasks the window starts are run to their end here; the finder's own
//! thread is stood in for by the function it runs (`scan_job`). No music file exists but small
//! ones some tests write into their temp folder (the Trash tests move them into a fake Trash there).
//! Nothing plays; the clock is pinned.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use iced::advanced::layout::{Layout, Limits};
use iced::advanced::renderer::Headless;
use iced::advanced::widget::{Operation, Tree};
use iced::advanced::{clipboard, Shell};
use iced::{mouse, Pixels, Point, Rectangle, Size};
use lj_core::{AppDirs, Track};
use lj_player::{Player, PlayerConfig, PlayerCore};

use super::*;
use crate::app::extra::{Section, X};
use crate::app::library::Lib;
use crate::app::Page;
use crate::Deps;

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("lj-duplicates-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    crate::test_wait::gone_after_test(&dir);
    std::fs::create_dir_all(dir.join("data")).expect("data folder");
    std::fs::create_dir_all(dir.join("cache")).expect("cache folder");
    std::fs::create_dir_all(dir.join("vectors")).expect("vectors folder");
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

/// `name` in the folder `sub` of the library's folder under `root`, spelled as a scan of that
/// folder spells it on this system.
fn in_music(root: &Path, sub: &str, name: &str) -> PathBuf {
    root.join("music").join(sub).join(name)
}

/// Two copies of one song (a FLAC and an MP3 in two folders), then more tracks than For You
/// leaves out as queued next. The files are names only.
fn tracks(root: &Path) -> Vec<Track> {
    let song = |n: usize, path: PathBuf, title: String| Track {
        // As a scan names it: on Windows a track's id is its path without case.
        id: lj_core::track_key(&path),
        path,
        title,
        artists: vec![format!("Artist {}", n % 5)],
        credit: None,
        album: Some(format!("Album {}", n / 4 + 1)),
        album_artist: None,
        track_number: Some(n as u32 % 4 + 1),
        disc_number: None,
        year: Some(2021),
        original_year: None,
        genre: None,
        duration_ms: 200_000 + n as u64 * 7_000,
        file_size: 30_000_000,
        mtime_ms: 0,
        added_ms: 0,
    };
    let mut out = vec![
        song(0, in_music(root, "a", "song.flac"), "Echo".into()),
        song(0, in_music(root, "b", "song.mp3"), "Echo".into()),
    ];
    out[1].file_size = 8_000_000;
    for i in 1..lj_foryou::inputs::FOR_YOU_QUEUED_EXCLUSION + 8 {
        out.push(song(
            i,
            in_music(root, "c", &format!("t{i:02}.flac")),
            format!("Song {i}"),
        ));
    }
    out
}

/// SMART's stored sound rows for `tracks`: the two copies the same row, every other track one
/// of its own (a basis direction, so no two are alike).
fn write_vectors(dir: &Path, tracks: &[Track]) {
    use lj_analysis::store::{Snapshot, StoredRow};
    let dim = lj_smart::snapshot::AUDIO_DIM;
    let rows = tracks
        .iter()
        .enumerate()
        .map(|(i, t)| {
            let mut v = vec![0.0f32; dim];
            v[i.max(1)] = 1.0;
            StoredRow {
                id: t.id.0.clone(),
                vector: v,
                identity: None,
            }
        })
        .collect();
    lj_analysis::library::Stores::in_dir(dir)
        .audio
        .save_snapshot(
            lj_smart::chain::engine_config::AUDIO_MODEL_VERSION,
            &Snapshot {
                rows,
                failed: Vec::new(),
            },
        )
        .expect("stored rows");
}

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

fn click(r: &iced::Renderer, app: &App, at: Point) -> Vec<Message> {
    click_in(r, app.view(), app.size, at)
}

/// A click at `at` in `root`, laid out in `size`.
fn click_in(
    r: &iced::Renderer,
    mut root: iced::Element<'_, Message>,
    size: Size,
    at: Point,
) -> Vec<Message> {
    let mut tree = Tree::new(&root);
    let node = root
        .as_widget_mut()
        .layout(&mut tree, r, &Limits::new(Size::ZERO, size));
    let viewport = Rectangle::with_size(size);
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

/// Runs a Task the window gave to its end (the thread it started): the messages it produces.
fn finish(task: iced::Task<Message>) -> Vec<Message> {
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

fn shows(r: &iced::Renderer, app: &App, words: &str) -> bool {
    texts(r, app).iter().any(|(t, _)| t == words)
}

/// Clicks the last text `words` shown (a dialog's button is drawn over the page) and answers
/// what the click gives.
fn press(r: &iced::Renderer, app: &App, words: &str) -> Vec<Message> {
    let shown = texts(r, app);
    let at = shown
        .iter()
        .rev()
        .find(|(t, _)| t == words)
        .map(|(_, b)| b.center())
        .unwrap_or_else(|| panic!("{words:?} is not on the page: {shown:?}"));
    click(r, app, at)
}

/// The window over the library, at Settings → Library, tall enough to show the whole section.
fn window(root: &Path) -> App {
    let (mut a, _) = App::boot(deps(root));
    a.set_clock(crate::app::clock::Clock::pinned(
        1_797_424_200_000,
        lj_platform::LocalZone::utc_fallback(),
    ));
    let lib = Lib::build(Arc::from(tracks(root)));
    let _ = a.update(Message::LibraryReady(a.scan_generation, Arc::new(lib)));
    a.size = Size::new(1280.0, 3200.0);
    let _ = a.update(Message::Go(Page::Settings));
    let _ = a.update(Message::X(X::Section(Section::Library)));
    a
}

/// "Find duplicates" as the window runs it, the stored rows read from `vectors`.
fn find(r: &iced::Renderer, a: &mut App, vectors: &Path) {
    let messages = press(r, a, s::dup_find());
    assert!(
        matches!(messages.as_slice(), [Message::Duplicates(Dp::Find)]),
        "{messages:?}"
    );
    for m in messages {
        let _ = a.update(m);
    }
    assert!(shows(r, a, s::dup_scanning()));
    let mut job = a.scan_job_now();
    job.dir = vectors.to_path_buf();
    let found = scan_job(job, &AtomicBool::new(false), &mut |_| {}).map(Arc::new);
    let _ = a.update(dp(Dp::Found(a.dups.run, found)));
}

fn extra_copies(n: usize) -> String {
    crate::i18n::fmt(crate::i18n::tmpl::dup_extra(), &[&n])
}

#[test]
fn a_merge_hides_the_copy_moves_its_heart_and_playlist_row_and_undo_puts_them_back() {
    let root = scratch("merge");
    let data = root.join("data");
    let tracks = tracks(&root);
    write_song_files(&tracks);
    let (flac, mp3) = (tracks[0].id.0.clone(), tracks[1].id.0.clone());
    // The MP3 is the one hearted and in a playlist.
    favorites_in(&data)
        .add_all(&[lj_history::TrackId::new(&mp3)])
        .expect("heart");
    playlists_in(&data)
        .create("Mix", &[lj_library::TrackId::new(&mp3)])
        .expect("playlist");
    // When the MP3 was hearted.
    let times_file = data.join(names::FAVORITE_TIMES);
    lj_history::favorite_times::FavoriteTimes::new(LinesFile::new(times_file.clone())).update(
        &[lj_history::TrackId::new(&mp3)],
        &[],
        5_000,
    );
    let times_before = std::fs::read(&times_file).expect("the heart times");
    write_vectors(&root.join("vectors"), &tracks);
    let r = renderer();
    let mut a = window(&root);
    assert!(shows(&r, &a, &s::dup_title().to_uppercase()));

    find(&r, &mut a, &root.join("vectors"));
    assert_eq!(a.dups.groups.len(), 1, "one group of two copies");
    let group = a.dups.groups[0].clone();
    // The FLAC is recommended: lossless first.
    assert_eq!(group.recommended.track.id.0, flac);
    // The titles and paths are clipped runs (no text to read here); the labels are.
    assert!(shows(&r, &a, s::dup_keep_recommended()));
    assert!(shows(&r, &a, s::dup_recommended()));
    assert!(shows(&r, &a, &extra_copies(1)));

    // "Keep selected copy" asks first.
    for m in press(&r, &a, s::dup_keep_selected()) {
        let _ = a.update(m);
    }
    let merges = match &a.x.dialog {
        Some(Dialog::Duplicates(ask)) => ask.merges.clone(),
        _ => panic!("no question"),
    };
    assert_eq!(merges.len(), 1);
    assert_eq!(merges[0].1, flac);
    assert!(shows(&r, &a, s::dup_hide_files()));

    // The question's button, then the merge as its thread runs it.
    let messages = press(&r, &a, s::dup_keep_selected());
    assert!(
        matches!(messages.as_slice(), [Message::Duplicates(Dp::Merge)]),
        "{messages:?}"
    );
    let task = a.update(dp(Dp::Merge));
    assert!(a.dups.busy && a.x.dialog.is_none());
    let done = finish(task);
    assert!(
        matches!(done.as_slice(), [Message::Duplicates(Dp::Merged(m))] if m.ok),
        "{done:?}"
    );
    for m in done {
        let _ = a.update(m);
    }
    assert!(a.dups.groups.is_empty() && !a.dups.busy);
    assert!(a.x.stores.hidden_set.contains(&mp3));
    assert!(a.x.stores.favorite_set.contains(&flac));
    assert!(!a.x.stores.favorite_set.contains(&mp3));
    assert_eq!(a.x.stores.playlist_list[0].track_ids, vec![flac.clone()]);
    assert_eq!(records::merges(&data).survivor_of(&mp3, &|_| false), flac);
    // The FLAC took the MP3's heart time.
    let at = |id: &str| {
        a.hearts
            .times
            .all()
            .get(&lj_history::TrackId::new(id))
            .copied()
    };
    assert_eq!((at(&flac), at(&mp3)), (Some(5_000), None));
    let snack = a.x.snack.as_ref().expect("a snackbar");
    assert_eq!(snack.text, s::dup_merged());
    let Some(Undo::Duplicates(Undone::Merge(journal, None))) = snack.undo.clone() else {
        panic!("the snackbar has no Undo of the merge");
    };

    // Undo, as the snackbar's button and then its thread run it.
    assert!(!journal.is_empty());
    let task = a.update(Message::X(X::SnackAction));
    assert!(a.dups.busy);
    let done = finish(task);
    assert!(
        matches!(done.as_slice(), [Message::Duplicates(Dp::Undone(true))]),
        "{done:?}"
    );
    for m in done {
        let _ = a.update(m);
    }
    assert!(!a.dups.busy);
    assert!(!a.x.stores.hidden_set.contains(&mp3));
    assert!(a.x.stores.favorite_set.contains(&mp3));
    assert!(!a.x.stores.favorite_set.contains(&flac));
    assert_eq!(a.x.stores.playlist_list[0].track_ids, vec![mp3.clone()]);
    assert_eq!(records::merges(&data).survivor_of(&mp3, &|_| false), mp3);
    // The heart times as they were, the file byte for byte.
    assert_eq!(std::fs::read(&times_file).unwrap(), times_before);
    // The music files are as they were.
    for t in &tracks[..2] {
        let sound = std::fs::read_to_string(&t.path).unwrap();
        assert_eq!(sound, format!("the sound of {}", t.id.0));
    }
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn not_duplicates_is_remembered_and_undo_forgets_it() {
    let root = scratch("dismiss");
    let data = root.join("data");
    let tracks = tracks(&root);
    write_vectors(&root.join("vectors"), &tracks);
    let r = renderer();
    let mut a = window(&root);
    find(&r, &mut a, &root.join("vectors"));
    assert_eq!(a.dups.groups.len(), 1);
    let ids = a.dups.groups[0].ids();

    let messages = press(&r, &a, s::dup_not_duplicates());
    assert!(
        matches!(messages.as_slice(), [Message::Duplicates(Dp::Dismiss(_))]),
        "{messages:?}"
    );
    let task = a.update(messages.into_iter().next().expect("a message"));
    assert!(a.dups.busy);
    for m in finish(task) {
        let _ = a.update(m);
    }
    assert!(!a.dups.busy);
    assert!(a.dups.groups.is_empty());
    assert!(records::dismissed(&data).excludes_all(&ids));
    let snack = a.x.snack.as_ref().expect("a snackbar");
    assert_eq!(snack.text, s::dup_dismissed());
    assert!(matches!(
        snack.undo,
        Some(Undo::Duplicates(Undone::Dismiss(_)))
    ));
    // The verdict holds for the next look, which reads the data folder's records.
    let vectors = root.join("vectors");
    let mut job = a.scan_job_now();
    job.dir = vectors.clone();
    std::fs::copy(
        data.join(lj_backup::DUPLICATE_DISMISSALS_FILE),
        vectors.join(lj_backup::DUPLICATE_DISMISSALS_FILE),
    )
    .expect("the verdicts");
    let again = scan_job(job, &AtomicBool::new(false), &mut |_| {}).expect("scan");
    assert!(
        again.groups.is_empty(),
        "a group said not to be duplicates stays apart"
    );

    let task = a.update(Message::X(X::SnackAction));
    assert!(a.dups.busy);
    let done = finish(task);
    assert!(
        matches!(done.as_slice(), [Message::Duplicates(Dp::Undone(true))]),
        "{done:?}"
    );
    for m in done {
        let _ = a.update(m);
    }
    assert!(!a.dups.busy);
    assert!(!records::dismissed(&data).excludes_all(&ids));
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn the_card_is_there_only_with_smart_on() {
    let root = scratch("smart-off");
    let r = renderer();
    let mut a = window(&root);
    assert!(shows(&r, &a, s::dup_find()));
    a.settings.smart_enabled = false;
    assert!(!shows(&r, &a, s::dup_find()));
    assert!(!shows(&r, &a, &s::dup_title().to_uppercase()));
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

/// The trash test's window: the two copies' files written in the library's folder (by `make`),
/// the fake Trash a folder of the test's own that takes a file unless `refuse`, the group found
/// and the question asked with the Trash chosen, and the merge's thread run: what it answered,
/// not yet given to the window.
fn trash_asked(
    root: &Path,
    refuse: bool,
    make: &dyn Fn(&[Track]),
) -> (iced::Renderer, App, Vec<Track>, Vec<Message>) {
    let data = root.join("data");
    let tracks = tracks(root);
    make(&tracks);
    let mp3 = tracks[1].id.0.clone();
    favorites_in(&data)
        .add_all(&[lj_history::TrackId::new(&mp3)])
        .expect("heart");
    playlists_in(&data)
        .create("Mix", &[lj_library::TrackId::new(&mp3)])
        .expect("playlist");
    write_vectors(&root.join("vectors"), &tracks);
    let r = renderer();
    let mut a = window(root);
    a.library
        .add_folder(root.join("music"))
        .expect("the library's folder");
    let bin = root.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    a.x.delete.trash = Arc::new(move |p: &Path| {
        if refuse {
            return Err(std::io::Error::other("this Trash is full"));
        }
        std::fs::rename(p, bin.join(p.file_name().unwrap()))
    });
    find(&r, &mut a, &root.join("vectors"));
    for m in press(&r, &a, s::dup_keep_selected()) {
        let _ = a.update(m);
    }
    // Hiding is chosen when the question opens; the Trash is offered beside it.
    assert!(
        matches!(&a.x.dialog, Some(Dialog::Duplicates(ask)) if ask.can_delete && !ask.delete_files)
    );
    for m in press(&r, &a, trash_button()) {
        let _ = a.update(m);
    }
    assert!(matches!(&a.x.dialog, Some(Dialog::Duplicates(ask)) if ask.delete_files));
    let messages = press(&r, &a, s::dup_keep_selected());
    let mut done = Vec::new();
    for m in messages {
        done.extend(finish(a.update(m)));
    }
    (r, a, tracks, done)
}

/// [`trash_asked`], the merge's answer given to the window.
fn trash_window(
    root: &Path,
    refuse: bool,
    make: &dyn Fn(&[Track]),
) -> (iced::Renderer, App, Vec<Track>) {
    let (r, mut a, tracks, done) = trash_asked(root, refuse, make);
    for m in done {
        let _ = a.update(m);
    }
    (r, a, tracks)
}

/// The messages `task` gives until `enough` says so (a snackbar's timer is not waited for).
fn until(task: iced::Task<Message>, enough: &dyn Fn(&[Message]) -> bool) -> Vec<Message> {
    use iced::futures::StreamExt as _;
    let Some(mut stream) = iced_runtime::task::into_stream(task) else {
        return Vec::new();
    };
    iced::futures::executor::block_on(async {
        let mut out = Vec::new();
        while !enough(&out) {
            match stream.next().await {
                Some(iced_runtime::Action::Output(m)) => out.push(m),
                Some(_) => {}
                None => break,
            }
        }
        out
    })
}

/// Gives the window `m`, and runs what that starts to its end, giving it each answer in turn.
fn settle(a: &mut App, m: Message) {
    let task = a.update(m);
    for m in finish(task) {
        settle(a, m);
    }
}

fn write_copies(tracks: &[Track]) {
    for t in &tracks[..2] {
        std::fs::create_dir_all(t.path.parent().unwrap()).unwrap();
        std::fs::write(&t.path, "a copy").unwrap();
    }
}

/// The button that sends the other files away, as this system names the place: the Recycle Bin
/// on Windows, the Trash elsewhere.
fn trash_button() -> &'static str {
    if cfg!(windows) {
        s::dup_bin_files()
    } else {
        s::dup_trash_files()
    }
}

/// The words of a merge's result, as this system names the place.
fn result_words() -> &'static str {
    if cfg!(windows) {
        crate::i18n::tmpl::dup_result_bin()
    } else {
        crate::i18n::tmpl::dup_result_trash()
    }
}

/// The words for files the place did not take, as this system names it.
fn kept_words() -> &'static str {
    if cfg!(windows) {
        crate::i18n::tmpl::dup_kept_bin()
    } else {
        crate::i18n::tmpl::dup_kept_trash()
    }
}

fn note(merged: usize, went: usize, extra: &[String]) -> String {
    let mut words = vec![crate::i18n::fmt(result_words(), &[&merged, &went])];
    words.extend(extra.iter().cloned());
    words.join(" ")
}

/// Runs the snackbar's Undo to its end; whether it wrote everything.
fn undo(a: &mut App) -> bool {
    let done = finish(a.update(Message::X(X::SnackAction)));
    let ok = matches!(done.as_slice(), [Message::Duplicates(Dp::Undone(true))]);
    for m in done {
        let _ = a.update(m);
    }
    ok
}

#[test]
fn moving_the_other_copy_to_the_trash_moves_its_heart_first_and_offers_no_undo() {
    let root = scratch("trash");
    let data = root.join("data");
    let (_r, a, tracks) = trash_window(&root, false, &write_copies);
    let (flac, mp3) = (tracks[0].id.0.clone(), tracks[1].id.0.clone());
    assert!(!tracks[1].path.exists(), "the MP3 went");
    assert_eq!(
        std::fs::read(root.join("bin").join("song.mp3")).unwrap(),
        b"a copy"
    );
    assert!(tracks[0].path.exists(), "the kept FLAC stays");
    // Not hidden: the scan takes it away. Its heart, row and the record went to the FLAC.
    assert!(!a.x.stores.hidden_set.contains(&mp3));
    assert!(a.x.stores.favorite_set.contains(&flac));
    assert_eq!(a.x.stores.playlist_list[0].track_ids, vec![flac.clone()]);
    assert_eq!(records::merges(&data).survivor_of(&mp3, &|_| false), flac);
    assert!(a.dups.groups.is_empty());
    let snack = a.x.snack.as_ref().expect("a snackbar");
    assert_eq!(snack.text, note(1, 1, &[]));
    assert!(snack.undo.is_none(), "no Undo for a file in the Trash");
    assert!(a.scanning.is_some(), "the library is read again");
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

/// The library read again right after the merge is built from the scan from before it, which
/// still lists the file that went to the Trash: the copy is shown for that moment, and where it
/// went is not forgotten for it. Nor after the scan that takes it away. Put back from the Trash
/// and found again by a scan, it is a track of its own again.
#[test]
fn where_a_trashed_copy_went_outlives_the_library_read_before_the_scan() {
    let root = scratch("trash-record");
    let data = root.join("data");
    let (_r, mut a, tracks, done) = trash_asked(&root, false, &write_copies);
    let (flac, mp3) = (tracks[0].id.0.clone(), tracks[1].id.0.clone());
    // The library as the last scan found it, as at any start.
    a.x.scanned = a.lib.core.clone();
    let [merged]: [Message; 1] = done.try_into().expect("one answer");
    let survivor = |copy: &str| records::merges(&data).survivor_of(copy, &|_| false);
    assert_eq!(survivor(&mp3), flac);
    // The window's answer: the library read again and the folders scanned again, at once.
    let task = a.update(merged);
    let has = |ms: &[Message], f: fn(&Message) -> bool| ms.iter().any(f);
    let mut got = until(task, &|ms| {
        has(ms, |m| matches!(m, Message::LibraryReady(..)))
            && has(ms, |m| matches!(m, Message::ScanFinished(..)))
    });
    // The read of the old listing ends first, as it does: it is quick, a scan is not.
    got.sort_by_key(|m| matches!(m, Message::ScanFinished(..)));
    let mut got = got.into_iter();
    for m in got.by_ref() {
        let ready = matches!(m, Message::LibraryReady(..));
        settle(&mut a, m);
        if ready {
            break;
        }
    }
    assert!(
        a.lib.core.iter().any(|t| t.id.0 == mp3),
        "the old listing shows the copy"
    );
    assert_eq!(survivor(&mp3), flac, "where it went is remembered");
    for m in got {
        settle(&mut a, m);
    }
    assert!(a.scanning.is_none());
    assert!(
        !a.lib.core.iter().any(|t| t.id.0 == mp3),
        "the scan took it away"
    );
    assert_eq!(survivor(&mp3), flac);

    // Put back from the Trash: the next scan finds it, a track of its own.
    std::fs::rename(root.join("bin").join("song.mp3"), &tracks[1].path).unwrap();
    for m in finish(a.start_scan()) {
        settle(&mut a, m);
    }
    assert!(a.lib.core.iter().any(|t| t.id.0 == mp3), "found again");
    assert_eq!(survivor(&mp3), mp3);
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_file_the_trash_refuses_is_hidden_as_without_the_trash_and_undo_puts_everything_back() {
    let root = scratch("trash-refused");
    let data = root.join("data");
    let (_r, mut a, tracks) = trash_window(&root, true, &write_copies);
    let (flac, mp3) = (tracks[0].id.0.clone(), tracks[1].id.0.clone());
    assert!(tracks[1].path.exists(), "the refused file stays");
    // As the plain merge: hidden, its heart and row on the kept copy.
    assert!(a.x.stores.hidden_set.contains(&mp3));
    assert!(a.x.stores.favorite_set.contains(&flac));
    assert_eq!(a.x.stores.playlist_list[0].track_ids, vec![flac.clone()]);
    let snack = a.x.snack.as_ref().expect("a snackbar");
    let refused = crate::i18n::fmt(kept_words(), &[&1usize]);
    assert_eq!(snack.text, note(1, 0, &[refused]));
    assert!(matches!(
        snack.undo,
        Some(Undo::Duplicates(Undone::Merge(_, None)))
    ));
    assert!(undo(&mut a));
    assert!(!a.x.stores.hidden_set.contains(&mp3));
    assert!(a.x.stores.favorite_set.contains(&mp3));
    assert!(!a.x.stores.favorite_set.contains(&flac));
    assert_eq!(a.x.stores.playlist_list[0].track_ids, vec![mp3.clone()]);
    assert_eq!(records::merges(&data).survivor_of(&mp3, &|_| false), mp3);
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn the_file_a_kept_link_points_at_is_not_trashed_but_hidden_with_an_undo() {
    // The kept FLAC is a link to the MP3's file: trashing the MP3 would leave it pointing at
    // nothing.
    let root = scratch("trash-link");
    if !super::super::delete::links_can_be_made(&root) {
        let _ = std::fs::remove_dir_all(&root);
        return;
    }
    let (_r, mut a, tracks) = trash_window(&root, false, &|tracks| {
        write_copies(tracks);
        std::fs::remove_file(&tracks[0].path).unwrap();
        super::super::delete::link_to_file(&tracks[1].path, &tracks[0].path);
    });
    let (flac, mp3) = (tracks[0].id.0.clone(), tracks[1].id.0.clone());
    assert!(
        !root.join("bin").read_dir().unwrap().any(|_| true),
        "nothing in the Trash"
    );
    assert_eq!(
        std::fs::read(&tracks[0].path).unwrap(),
        b"a copy",
        "the kept link plays"
    );
    assert!(a.x.stores.hidden_set.contains(&mp3));
    assert!(a.x.stores.favorite_set.contains(&flac));
    let snack = a.x.snack.as_ref().expect("a snackbar");
    let same = crate::i18n::fmt(crate::i18n::tmpl::dup_kept_same(), &[&1usize]);
    assert_eq!(snack.text, note(1, 0, &[same]));
    assert!(undo(&mut a));
    assert!(!a.x.stores.hidden_set.contains(&mp3));
    assert!(a.x.stores.favorite_set.contains(&mp3));
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

// ----- The merge's own thread, with the data folder's lock and a Trash that stops -----

fn descriptor(path: &Path) -> lj_library::TrackDescriptor {
    lj_library::TrackDescriptor {
        id: lj_library::TrackId(id(path)),
        title: Some("Echo".into()),
        audio_uri: Some(path.to_string_lossy().into_owned()),
        ..Default::default()
    }
}

/// One group per pair: the first kept, the second the copy that goes.
fn groups_of(pairs: &[(PathBuf, PathBuf)]) -> Vec<(DuplicateGroup, String)> {
    pairs
        .iter()
        .map(|(kept, copy)| {
            let group = describe_duplicate_group(
                &[descriptor(kept), descriptor(copy)],
                &|_| 0,
                &HashSet::new(),
                &HashMap::new(),
            );
            (group, id(kept))
        })
        .collect()
}

/// The id of the track at `p`, as a scan gives it (on Windows the path without case).
fn id(p: &Path) -> String {
    lj_core::track_key(p).0
}

fn played(id: &str, at: i64) -> lj_history::ListenEvent {
    lj_history::ListenEvent::new(
        lj_history::TrackId::new(id),
        at,
        60_000,
        Some(200_000),
        false,
        false,
    )
}

fn log_in(dir: &Path) -> Arc<ListeningHistory<FileHistoryStore>> {
    Arc::new(ListeningHistory::new(FileHistoryStore::in_directory(dir)))
}

/// The log on disk, as (track, start) in its order.
fn listens_on_disk(dir: &Path) -> Vec<(String, i64)> {
    log_in(dir)
        .all_events()
        .expect("the log")
        .iter()
        .map(|e| (e.track_id.as_str().to_owned(), e.started_at_ms))
        .collect()
}

fn hearts_on_disk(dir: &Path) -> Vec<String> {
    favorites_in(dir)
        .all()
        .expect("the hearts")
        .iter()
        .map(|i| i.as_str().to_owned())
        .collect()
}

fn mix_on_disk(dir: &Path) -> Vec<String> {
    playlists_in(dir).all().expect("the playlists")[0]
        .track_ids
        .clone()
}

fn hidden_on_disk(dir: &Path) -> Vec<String> {
    HiddenTracks::in_dir(dir)
        .load()
        .expect("the hidden tracks")
        .into_iter()
        .collect()
}

/// A log written in a folder of its own: its bytes, as a backup restore would write them.
fn log_bytes(root: &Path, events: &[lj_history::ListenEvent]) -> Vec<u8> {
    let elsewhere = root.join("elsewhere");
    let _ = std::fs::remove_dir_all(&elsewhere);
    std::fs::create_dir_all(&elsewhere).unwrap();
    let log = log_in(&elsewhere);
    for e in events {
        log.record(e.clone()).unwrap();
    }
    std::fs::read(elsewhere.join(names::LISTENING_HISTORY)).expect("the log written")
}

/// The file of a kept track, which a merge into it reads.
fn write_kept(path: &Path) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, "a sound").unwrap();
}

fn plain_job(
    data: &Path,
    history: &Arc<ListeningHistory<FileHistoryStore>>,
    merges: Vec<(DuplicateGroup, String)>,
) -> MergeJob {
    let keep = (merges.iter())
        .filter_map(|(g, kept)| {
            let copy = g.copies.iter().find(|c| c.track.id.0 == *kept)?;
            Some((kept.clone(), PathBuf::from(copy.track.audio_uri.clone()?)))
        })
        .collect();
    MergeJob {
        dir: data.to_path_buf(),
        history: Arc::clone(history),
        merges,
        hearts: Arc::new(super::super::hearts::HeartTimes::new(
            super::super::hearts::Noted::new(LinesFile::new(data.join(names::FAVORITE_TIMES))),
        )),
        keep,
        delete: None,
        before: None,
    }
}

#[test]
fn a_restore_cannot_commit_in_the_middle_of_a_merge() {
    let root = scratch("merge-vs-restore");
    let data = root.join("data");
    let (flac, mp3) = (
        in_music(&root, "a", "song.flac"),
        in_music(&root, "b", "song.mp3"),
    );
    write_kept(&flac);
    favorites_in(&data)
        .add_all(&[lj_history::TrackId::new(id(&mp3))])
        .unwrap();
    playlists_in(&data)
        .create("Mix", &[lj_library::TrackId::new(id(&mp3))])
        .unwrap();
    let history = log_in(&data);
    history.record(played(&id(&mp3), 1_000)).unwrap();
    history.record(played(&id(&flac), 2_000)).unwrap();
    let restored = log_bytes(&root, &[played("another song", 9_000)]);

    // Inside the merge, after its lists and before its log, a restore reads the files and tries
    // to commit a log of its own, on a thread of its own as the window runs one.
    let restore: Arc<std::sync::Mutex<Option<std::thread::JoinHandle<_>>>> = Default::default();
    let mut job = plain_job(&data, &history, groups_of(&[(flac.clone(), mp3.clone())]));
    job.before = Some(Arc::new({
        let (data, restore, restored) = (data.clone(), restore.clone(), restored.clone());
        move |step| {
            if step != Step::Log {
                return true;
            }
            // The merge holds the data folder's lock here, as a restore's renames need it.
            assert!(lj_backup::device::data_lock_held());
            let mut slot = restore.lock().unwrap();
            if slot.is_some() {
                return true;
            }
            let read = lj_backup::device::read_files(&data).unwrap();
            let into = data.clone();
            let restored = restored.clone();
            let thread = std::thread::spawn(move || {
                lj_backup::device::commit(
                    &into,
                    &read,
                    &[(names::LISTENING_HISTORY, restored)],
                    &mut |a, b| std::fs::rename(a, b),
                )
            });
            // Whenever it gets to its renames, it is after the merge: the merge holds the lock
            // they need until its last write.
            *slot = Some(thread);
            true
        }
    }));
    let merged = merge_job(job);
    assert!(merged.ok);
    let commit = restore
        .lock()
        .unwrap()
        .take()
        .expect("the restore ran")
        .join()
        .unwrap();
    // It waited for the whole merge, then found the log no longer the one it read.
    assert!(
        matches!(commit, Err(lj_backup::device::CommitError::Changed)),
        "{commit:?}"
    );
    assert_eq!(
        listens_on_disk(&data),
        vec![(id(&flac), 1_000), (id(&flac), 2_000)]
    );
    assert_eq!(hearts_on_disk(&data), vec![id(&flac)]);
    assert_eq!(mix_on_disk(&data), vec![id(&flac)]);
    assert_eq!(hidden_on_disk(&data), vec![id(&mp3)]);
    // Computed again from what is there now (as `restore_snapshot` does), it commits whole.
    let read = lj_backup::device::read_files(&data).unwrap();
    lj_backup::device::commit(
        &data,
        &read,
        &[(names::LISTENING_HISTORY, restored)],
        &mut |a, b| std::fs::rename(a, b),
    )
    .expect("the restore");
    assert_eq!(
        listens_on_disk(&data),
        vec![("another song".to_owned(), 9_000)]
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_merge_after_a_restore_the_player_has_not_read_yet_merges_the_restored_log() {
    let root = scratch("restore-then-merge");
    let data = root.join("data");
    let (flac, mp3) = (
        in_music(&root, "a", "song.flac"),
        in_music(&root, "b", "song.mp3"),
    );
    write_kept(&flac);
    let history = log_in(&data);
    history.record(played(&id(&mp3), 1_000)).unwrap();
    // The player's copy of the log is read; then a restore replaces the file under it.
    assert_eq!(history.all_events().unwrap().len(), 1);
    let restored = log_bytes(&root, &[played(&id(&mp3), 9_000), played("another", 9_500)]);
    let read = lj_backup::device::read_files(&data).unwrap();
    lj_backup::device::commit(
        &data,
        &read,
        &[(names::LISTENING_HISTORY, restored)],
        &mut |a, b| std::fs::rename(a, b),
    )
    .unwrap();
    let merged = merge_job(plain_job(
        &data,
        &history,
        groups_of(&[(flac.clone(), mp3.clone())]),
    ));
    assert!(merged.ok);
    // The restored log, merged; not the copy from before the restore written over it.
    assert_eq!(
        listens_on_disk(&data),
        vec![(id(&flac), 9_000), ("another".to_owned(), 9_500)]
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// Three groups, each a kept FLAC and an MP3 copy whose file is in the library's folder, the
/// copies hearted, in one playlist and played.
struct Three {
    root: PathBuf,
    data: PathBuf,
    music: PathBuf,
    bin: PathBuf,
    pairs: Vec<(PathBuf, PathBuf)>,
    copies: Vec<String>,
    kepts: Vec<String>,
    history: Arc<ListeningHistory<FileHistoryStore>>,
    hearts_before: Vec<String>,
    mix_before: Vec<String>,
    listens_before: Vec<(String, i64)>,
}

impl Three {
    fn new(name: &str) -> Three {
        let root = scratch(name);
        let data = root.join("data");
        let music = root.join("music");
        let bin = root.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let pairs: Vec<(PathBuf, PathBuf)> = (0..3)
            .map(|i| {
                (
                    music.join("a").join(format!("song{i}.flac")),
                    music.join("b").join(format!("song{i}.mp3")),
                )
            })
            .collect();
        for (kept, copy) in &pairs {
            for p in [kept, copy] {
                std::fs::create_dir_all(p.parent().unwrap()).unwrap();
                std::fs::write(p, format!("the sound of {}", id(p))).unwrap();
            }
        }
        let copies: Vec<String> = pairs.iter().map(|(_, c)| id(c)).collect();
        let kepts: Vec<String> = pairs.iter().map(|(k, _)| id(k)).collect();
        favorites_in(&data)
            .add_all(
                &copies
                    .iter()
                    .map(lj_history::TrackId::new)
                    .collect::<Vec<_>>(),
            )
            .unwrap();
        playlists_in(&data)
            .create(
                "Mix",
                &copies
                    .iter()
                    .map(lj_library::TrackId::new)
                    .collect::<Vec<_>>(),
            )
            .unwrap();
        let history = log_in(&data);
        for (i, c) in copies.iter().enumerate() {
            history.record(played(c, 1_000 * (i as i64 + 1))).unwrap();
            history
                .record(played(&kepts[i], 10_000 * (i as i64 + 1)))
                .unwrap();
        }
        Three {
            hearts_before: hearts_on_disk(&data),
            mix_before: mix_on_disk(&data),
            listens_before: listens_on_disk(&data),
            root,
            data,
            music,
            bin,
            pairs,
            copies,
            kepts,
            history,
        }
    }

    /// The merge of the three with the Trash `trash` and the test's `before`.
    fn job(&self, trash: super::super::delete::Trash) -> MergeJob {
        let mut job = plain_job(&self.data, &self.history, groups_of(&self.pairs));
        job.delete = Some(DeleteJob {
            paths: self.pairs.iter().map(|(_, c)| (id(c), c.clone())).collect(),
            folders: vec![self.music.clone()],
            staying: self.pairs.iter().map(|(k, _)| k.clone()).collect(),
            trash,
        });
        job
    }

    /// What a stop of the program now would leave: every heart, row and listen of the copies
    /// already the kept tracks', each copy hidden and remembered with its kept track, and each
    /// file whole, where it was or in the Trash.
    fn safe_to_stop_here(data: &Path, pairs: &[(PathBuf, PathBuf)], bin: &Path) {
        let copies: Vec<String> = pairs.iter().map(|(_, c)| id(c)).collect();
        let kepts: Vec<String> = pairs.iter().map(|(k, _)| id(k)).collect();
        let mut hearts = hearts_on_disk(data);
        hearts.sort();
        let mut sorted = kepts.clone();
        sorted.sort();
        assert_eq!(hearts, sorted);
        assert_eq!(mix_on_disk(data), kepts);
        assert!(listens_on_disk(data)
            .iter()
            .all(|(track, _)| !copies.contains(track)));
        let hidden = hidden_on_disk(data);
        for (i, copy) in copies.iter().enumerate() {
            assert!(hidden.contains(copy), "{copy} hidden");
            assert_eq!(
                records::merges(data).survivor_of(copy, &|_| false),
                kepts[i]
            );
        }
        for (_, copy) in pairs {
            let at = if copy.exists() {
                copy.clone()
            } else {
                bin.join(copy.file_name().unwrap())
            };
            assert_eq!(
                std::fs::read_to_string(&at).unwrap(),
                format!("the sound of {}", id(copy))
            );
        }
    }
}

/// [`Three`]; the Trash refuses the `nth` file it is asked for (from 1), and with `after` every
/// one after it too. At each file the Trash is asked for, and after the last, a stop of the
/// program would lose nothing (`safe_to_stop_here`).
fn trash_stops(name: &str, nth: usize, after: bool) {
    let three = Three::new(name);
    let (root, data, bin, pairs) = (
        three.root.clone(),
        three.data.clone(),
        three.bin.clone(),
        three.pairs.clone(),
    );
    let (copies, kepts, history) = (
        three.copies.clone(),
        three.kepts.clone(),
        Arc::clone(&three.history),
    );
    let (hearts_before, listens_before) =
        (three.hearts_before.clone(), three.listens_before.clone());
    let asked = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let trash: super::super::delete::Trash = Arc::new({
        let (asked, bin, data, pairs) = (asked.clone(), bin.clone(), data.clone(), pairs.clone());
        move |p: &Path| {
            Three::safe_to_stop_here(&data, &pairs, &bin);
            let n = asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
            if n == nth || (after && n > nth) {
                return Err(std::io::Error::other("the Trash stopped taking files"));
            }
            std::fs::rename(p, bin.join(p.file_name().unwrap()))
        }
    });
    let mut job = three.job(trash);
    let last_part = Arc::new(AtomicBool::new(false));
    job.before = Some(Arc::new({
        let (bin, data, pairs, last_part) =
            (bin.clone(), data.clone(), pairs.clone(), last_part.clone());
        move |step| {
            if step == Step::Unhide {
                Three::safe_to_stop_here(&data, &pairs, &bin);
                last_part.store(true, std::sync::atomic::Ordering::SeqCst);
            }
            true
        }
    }));
    let m = merge_job(job);
    assert!(last_part.load(std::sync::atomic::Ordering::SeqCst));
    assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 3);
    let report = m.deleted.clone().expect("the Trash was asked");
    let refused: Vec<usize> = (0..3)
        .filter(|i| *i + 1 == nth || (after && *i + 1 > nth))
        .collect();
    let went: Vec<usize> = (0..3).filter(|i| !refused.contains(i)).collect();
    assert!(m.ok, "the merge went through");
    assert_eq!(m.merged, 3);
    assert_eq!(report.failed, refused.len());
    assert_eq!(
        report.deleted,
        went.iter().map(|i| copies[*i].clone()).collect::<Vec<_>>()
    );

    // No file of the listener's is lost: each copy in its place or in the Trash, whole; the kept
    // ones where they were.
    for (i, (kept, copy)) in pairs.iter().enumerate() {
        assert_eq!(
            std::fs::read_to_string(kept).unwrap(),
            format!("the sound of {}", id(kept))
        );
        let at = if went.contains(&i) {
            assert!(!copy.exists());
            bin.join(copy.file_name().unwrap())
        } else {
            copy.clone()
        };
        assert_eq!(
            std::fs::read_to_string(&at).unwrap(),
            format!("the sound of {}", id(copy))
        );
    }
    // Every heart, row and listen is on the kept copies, none lost or doubled; only the copies
    // whose files stayed are hidden.
    assert_eq!(hearts_on_disk(&data).len(), hearts_before.len());
    let mut hearts = hearts_on_disk(&data);
    hearts.sort();
    let mut all_kept = kepts.clone();
    all_kept.sort();
    assert_eq!(hearts, all_kept);
    assert_eq!(mix_on_disk(&data), kepts);
    let listens = listens_on_disk(&data);
    assert_eq!(listens.len(), listens_before.len());
    for (track, at) in &listens_before {
        let i = copies.iter().position(|c| c == track);
        let on = i.map_or(track.clone(), |i| kepts[i].clone());
        assert!(listens.contains(&(on, *at)), "{track} at {at}");
    }
    assert_eq!(
        hidden_on_disk(&data),
        refused
            .iter()
            .map(|i| copies[*i].clone())
            .collect::<Vec<_>>()
    );
    for (i, copy) in copies.iter().enumerate() {
        assert_eq!(
            records::merges(&data).survivor_of(copy, &|_| false),
            kepts[i],
            "where {copy} went is remembered"
        );
    }

    // Undo puts back what stayed: the refused copies have their hearts, rows and listens again
    // and are shown; those in the Trash stay merged into their kept copy.
    assert!(!m.journal.is_empty());
    let hearts_times = super::super::hearts::HeartTimes::new(super::super::hearts::Noted::new(
        LinesFile::new(data.join(names::FAVORITE_TIMES)),
    ));
    assert!(undo_job(
        &data,
        &history,
        &hearts_times,
        &m.journal,
        m.pending
    ));
    let owner = |i: usize| {
        if refused.contains(&i) {
            copies[i].clone()
        } else {
            kepts[i].clone()
        }
    };
    // A refused copy has its heart again; a kept copy whose copy went keeps the one it took.
    let mut expected_hearts: Vec<String> = (0..3).map(owner).collect();
    expected_hearts.sort();
    let mut hearts = hearts_on_disk(&data);
    hearts.sort();
    assert_eq!(hearts, expected_hearts);
    assert_eq!(mix_on_disk(&data), (0..3).map(owner).collect::<Vec<_>>());
    let listens = listens_on_disk(&data);
    assert_eq!(listens.len(), listens_before.len());
    for (i, c) in copies.iter().enumerate() {
        let at = 1_000 * (i as i64 + 1);
        assert!(listens.contains(&(owner(i), at)), "{c}'s listen");
        assert!(listens.contains(&(kepts[i].clone(), 10_000 * (i as i64 + 1))));
    }
    assert!(hidden_on_disk(&data).is_empty());
    for i in &refused {
        assert_eq!(
            records::merges(&data).survivor_of(&copies[*i], &|_| false),
            copies[*i],
            "a copy put back is a track of its own again"
        );
    }
    for i in &went {
        assert_eq!(
            records::merges(&data).survivor_of(&copies[*i], &|_| false),
            kepts[*i]
        );
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn the_trash_refusing_the_second_file_costs_that_file_only_and_undo_puts_it_back() {
    trash_stops("trash-second", 2, false);
}

#[test]
fn the_trash_stopping_at_the_second_file_keeps_the_rest_and_undo_puts_them_back() {
    trash_stops("trash-stops", 2, true);
}

#[test]
fn the_trash_refusing_the_first_file_leaves_the_others_gone_and_merged() {
    trash_stops("trash-first", 1, false);
}

// ----- A kept file that is not there, or cannot be read: its copies stay -----

/// The Trash of `three`: its own folder.
fn into_bin(three: &Three) -> super::super::delete::Trash {
    let bin = three.bin.clone();
    Arc::new(move |p: &Path| std::fs::rename(p, bin.join(p.file_name().unwrap())))
}

/// What `three`'s copies are now: `true` for one in its place, `false` for one in the Trash, each
/// whole.
fn in_place(three: &Three) -> Vec<bool> {
    (three.pairs.iter())
        .map(|(_, copy)| {
            let binned = three.bin.join(copy.file_name().unwrap());
            assert!(copy.exists() != binned.exists(), "{}", copy.display());
            let at = if copy.exists() { copy } else { &binned };
            assert_eq!(
                std::fs::read_to_string(at).unwrap(),
                format!("the sound of {}", id(copy))
            );
            copy.exists()
        })
        .collect()
}

/// [`Three`] merged with the Trash after `spoil` did something to the second kept file: that
/// group keeps its files, rows, hearts and listens, and is counted; the other two go on. Merged
/// alone, it changes nothing at all.
fn kept_unread(name: &str, spoil: &dyn Fn(&Path)) {
    let three = Three::new(name);
    let data = &three.data;
    spoil(&three.pairs[1].0);

    let stores = stores_on_disk(data);
    let mut alone = three.job(into_bin(&three));
    alone.merges = groups_of(&three.pairs[1..2]);
    let m = merge_job(alone);
    assert_eq!(in_place(&three), [true, true, true]);
    assert_eq!(stores_on_disk(data), stores, "no store changed");
    assert!(m.ok && m.merged == 0 && m.keys.is_empty() && m.pending.is_none());
    assert!(m.journal.is_empty(), "nothing to undo");
    let report = m.deleted.as_ref().unwrap();
    assert_eq!((report.unread, report.deleted.len()), (1, 0));
    let unread = crate::i18n::fmt(crate::i18n::tmpl::dup_kept_unread(), &[&1usize]);
    assert_eq!(trash_merge_note(&m, report), unread, "nothing was merged");

    let m = merge_job(three.job(into_bin(&three)));
    assert_eq!(in_place(&three), [false, true, false]);
    for i in [0, 2] {
        assert_eq!(
            std::fs::read_to_string(&three.pairs[i].0).unwrap(),
            format!("the sound of {}", three.kepts[i])
        );
    }
    let owners = [
        three.kepts[0].clone(),
        three.copies[1].clone(),
        three.kepts[2].clone(),
    ];
    assert_eq!(mix_on_disk(data), owners);
    let hearts: HashSet<String> = hearts_on_disk(data).into_iter().collect();
    assert_eq!(hearts, owners.iter().cloned().collect::<HashSet<_>>());
    let listens = listens_on_disk(data);
    for (i, owner) in owners.iter().enumerate() {
        assert!(listens.contains(&(owner.clone(), 1_000 * (i as i64 + 1))));
    }
    assert!(hidden_on_disk(data).is_empty());
    assert!(!pending::exists(data));
    assert!(m.ok && m.merged == 2);
    let keys: Vec<String> = groups_of(&three.pairs).iter().map(|g| g.0.key()).collect();
    assert_eq!(m.keys, [keys[0].clone(), keys[2].clone()]);
    let report = m.deleted.as_ref().unwrap();
    assert_eq!((report.unread, report.failed), (1, 0));
    assert_eq!(trash_merge_note(&m, report), note(2, 2, &[unread]));
    let _ = std::fs::remove_dir_all(&three.root);
}

#[test]
fn the_copies_of_a_kept_file_that_is_gone_stay() {
    kept_unread("kept-file-gone", &|kept| {
        std::fs::remove_file(kept).unwrap();
    });
}

#[test]
fn the_copies_of_an_empty_kept_file_stay() {
    kept_unread("kept-file-empty", &|kept| {
        std::fs::write(kept, "").unwrap();
    });
}

#[test]
fn the_copies_of_a_kept_file_that_is_now_a_folder_stay() {
    kept_unread("kept-file-folder", &|kept| {
        std::fs::remove_file(kept).unwrap();
        std::fs::create_dir(kept).unwrap();
        std::fs::write(kept.join("inside"), "something").unwrap();
    });
}

#[test]
fn the_copies_of_a_kept_link_to_nothing_stay() {
    let root = scratch("kept-link-probe");
    if super::super::delete::links_can_be_made(&root) {
        kept_unread("kept-file-broken-link", &|kept| {
            std::fs::remove_file(kept).unwrap();
            super::super::delete::link_to_file(&kept.with_extension("away"), kept);
        });
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn the_copies_of_a_kept_file_without_permission_to_read_stay() {
    use std::os::unix::fs::PermissionsExt as _;
    let root = scratch("kept-permission-probe");
    let probe = root.join("probe");
    std::fs::write(&probe, "x").unwrap();
    std::fs::set_permissions(&probe, std::fs::Permissions::from_mode(0o000)).unwrap();
    if std::fs::read(&probe).is_ok() {
        eprintln!("[test] run as root, permissions stop no read: this test is left out");
    } else {
        kept_unread("kept-file-no-permission", &|kept| {
            std::fs::set_permissions(kept, std::fs::Permissions::from_mode(0o000)).unwrap();
        });
    }
    let _ = std::fs::remove_dir_all(&root);
}

/// Windows: another program holds the kept file and lets no one read it.
#[cfg(windows)]
#[test]
fn the_copies_of_a_kept_file_held_from_reading_stay() {
    use std::os::windows::fs::OpenOptionsExt as _;
    let held = std::cell::RefCell::new(None);
    kept_unread("kept-file-held", &|kept| {
        let file = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(kept)
            .unwrap();
        *held.borrow_mut() = Some(file);
    });
}

/// The drive of the kept files goes away after the first copy went: the others stay, hidden, and
/// Undo gives them back what was theirs.
#[test]
fn a_drive_that_goes_away_among_the_files_keeps_the_copies_left() {
    let three = Three::new("kept-drive-away");
    let data = &three.data;
    let (drive, away) = (three.music.join("a"), three.root.join("away"));
    let bin = into_bin(&three);
    let trash: super::super::delete::Trash = Arc::new({
        let (drive, away) = (drive.clone(), away.clone());
        move |p: &Path| {
            bin(p)?;
            if drive.exists() {
                std::fs::rename(&drive, &away)?;
            }
            Ok(())
        }
    });
    let m = merge_job(three.job(trash));
    assert_eq!(in_place(&three), [false, true, true]);
    std::fs::rename(&away, &drive).unwrap();
    for (kept, _) in &three.pairs {
        assert!(kept.is_file());
    }
    let report = m.deleted.as_ref().unwrap();
    assert_eq!((report.unread, report.deleted.len()), (2, 1));
    let unread = crate::i18n::fmt(crate::i18n::tmpl::dup_kept_unread(), &[&2usize]);
    assert_eq!(trash_merge_note(&m, report), note(3, 1, &[unread]));
    let hidden: HashSet<String> = hidden_on_disk(data).into_iter().collect();
    assert_eq!(
        hidden,
        three.copies[1..].iter().cloned().collect::<HashSet<_>>()
    );
    assert!(undo_job(
        data,
        &three.history,
        &hearts_in(data),
        &m.journal,
        m.pending
    ));
    assert!(hidden_on_disk(data).is_empty());
    assert_eq!(
        mix_on_disk(data),
        [
            three.kepts[0].clone(),
            three.copies[1].clone(),
            three.copies[2].clone()
        ]
    );
    let _ = std::fs::remove_dir_all(&three.root);
}

/// Without the Trash: a group whose kept file is gone or empty is left as it is and counted, the
/// others are merged; when none is, nothing says "merged" and no store changes.
#[test]
fn a_merge_without_the_trash_leaves_out_a_kept_file_that_cannot_be_read() {
    let three = plain_three("plain-kept-unread");
    let data = &three.data;
    std::fs::remove_file(&three.pairs[0].0).unwrap();
    std::fs::write(&three.pairs[1].0, "").unwrap();
    let unread = |n: usize| crate::i18n::fmt(crate::i18n::tmpl::dup_kept_unread(), &[&n]);
    let groups = groups_of(&three.pairs);

    let before = stores_on_disk(data);
    let m = merge_job(plain_job(data, &three.history, groups[..2].to_vec()));
    assert!(m.ok && m.merged == 0 && m.keys.is_empty() && m.journal.is_empty());
    assert_eq!(stores_on_disk(data), before);
    assert!(!pending::exists(data));
    assert_eq!(merged_words(&m), unread(2));

    let m = merge_job(plain_job(data, &three.history, groups.clone()));
    assert!(m.ok && m.merged == 1);
    assert_eq!(m.keys, [groups[2].0.key()]);
    assert_eq!(hidden_on_disk(data), [three.copies[2].clone()]);
    assert_eq!(
        merged_words(&m),
        format!("{} {}", s::dup_merged(), unread(2))
    );
    let _ = std::fs::remove_dir_all(&three.root);
}

/// The question names the Trash by the copies' places alone: no file is looked at on the
/// window's thread. The merge's own thread looks, and leaves the group as it is.
#[test]
fn the_question_does_not_ask_the_drive() {
    let root = scratch("ask-no-drive");
    write_vectors(&root.join("vectors"), &tracks(&root));
    let r = renderer();
    let mut a = window(&root);
    // The library's folder is on a drive that is gone.
    a.library.add_folder(root.join("music")).unwrap();
    find(&r, &mut a, &root.join("vectors"));
    let _ = a.update(dp(Dp::AskKeepAll));
    assert!(matches!(&a.x.dialog, Some(Dialog::Duplicates(ask)) if ask.can_delete));
    let _ = a.update(dp(Dp::DeleteFiles(true)));
    let done = finish(a.update(dp(Dp::Merge)));
    let [Message::Duplicates(Dp::Merged(m))] = done.as_slice() else {
        panic!("{done:?}");
    };
    let report = m.deleted.as_ref().expect("the Trash was chosen");
    assert_eq!((m.merged, report.unread), (0, 1));
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

/// A copy named inside the library's folder that lies elsewhere, through a link to a folder, is
/// merged and hidden, and its file stays.
#[test]
fn a_copy_behind_a_link_out_of_the_library_is_hidden_and_not_trashed() {
    let three = Three::new("copy-elsewhere");
    if super::super::delete::links_can_be_made(&three.root) {
        let (b, elsewhere) = (three.music.join("b"), three.root.join("elsewhere"));
        std::fs::rename(&b, &elsewhere).unwrap();
        super::super::delete::link_to_folder(&elsewhere, &b);
        let m = merge_job(three.job(into_bin(&three)));
        assert_eq!(in_place(&three), [true, true, true]);
        assert_eq!(m.deleted.as_ref().unwrap().failed, 3);
        assert_eq!(hidden_on_disk(&three.data).len(), 3);
        assert!(!m.journal.is_empty(), "with an Undo");
    }
    let _ = std::fs::remove_dir_all(&three.root);
}

/// While a backup or an import of listens runs, a merge is refused with words: before the
/// question, at its button (the question stays) and at the snackbar's Undo (it stays too).
#[test]
fn a_merge_and_its_undo_wait_for_a_backup_and_say_so() {
    let root = scratch("merge-while-busy");
    let tracks = tracks(&root);
    write_song_files(&tracks);
    write_vectors(&root.join("vectors"), &tracks);
    let r = renderer();
    let mut a = window(&root);
    find(&r, &mut a, &root.join("vectors"));
    let says = |a: &App, words: &str| {
        let asked = matches!(&a.x.dialog, Some(Dialog::Duplicates(ask))
            if ask.error.as_deref() == Some(words));
        asked && shows(&r, a, words)
    };
    let told = |a: &App| a.x.snack.as_ref().map(|s| s.text.clone());

    a.backup.busy = true;
    let _ = a.update(dp(Dp::AskKeepAll));
    assert!(a.x.dialog.is_none());
    assert_eq!(told(&a).as_deref(), Some(s::transfer_busy()));
    a.x.snack = None;

    a.backup.busy = false;
    let _ = a.update(dp(Dp::AskKeepAll));
    a.backup.busy = true;
    let _ = a.update(dp(Dp::Merge));
    // Said in the question: a snackbar would lie under it.
    assert!(a.x.snack.is_none());
    assert!(matches!(a.x.dialog, Some(Dialog::Duplicates(_))));
    assert!(says(&a, s::transfer_busy()));
    // Another merge is named as what it is.
    a.dups.busy = true;
    let _ = a.update(dp(Dp::Merge));
    assert!(says(&a, s::lists_busy()));
    a.dups.busy = false;

    a.backup.busy = false;
    for m in finish(a.update(dp(Dp::Merge))) {
        let _ = a.update(m);
    }
    assert_eq!(told(&a).as_deref(), Some(s::dup_merged()));
    a.backup.busy = true;
    for _ in 0..2 {
        let _ = a.update(Message::X(X::SnackAction));
        assert_eq!(
            told(&a),
            Some(format!("{}\n{}", s::dup_merged(), s::transfer_busy()))
        );
    }
    a.backup.busy = false;
    assert!(undo(&mut a));
    assert!(a.x.stores.hidden_set.is_empty());
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

/// The kept file is the copy's own, by a link or by another name of it: it stays, hidden.
fn kept_is_the_copy(name: &str, make: &dyn Fn(&Path, &Path)) {
    let three = Three::new(name);
    let (kept, copy) = &three.pairs[1];
    std::fs::remove_file(kept).unwrap();
    make(copy, kept);
    let m = merge_job(three.job(into_bin(&three)));
    assert_eq!(in_place(&three), [false, true, false]);
    assert_eq!(std::fs::read(kept).unwrap(), std::fs::read(copy).unwrap());
    let report = m.deleted.as_ref().unwrap();
    assert_eq!(report.shared, [three.copies[1].clone()]);
    assert_eq!(report.unread, 0);
    assert_eq!(hidden_on_disk(&three.data), [three.copies[1].clone()]);
    let _ = std::fs::remove_dir_all(&three.root);
}

#[test]
fn a_copy_the_kept_file_links_to_stays() {
    let root = scratch("kept-link-to-copy-probe");
    if super::super::delete::links_can_be_made(&root) {
        kept_is_the_copy("kept-link-to-copy", &|copy, kept| {
            super::super::delete::link_to_file(copy, kept);
        });
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_copy_that_is_another_name_of_the_kept_file_stays() {
    kept_is_the_copy("kept-hard-link", &|copy, kept| {
        std::fs::hard_link(copy, kept).unwrap();
    });
}

/// A group left alone keeps its copy, and that copy is a link to the copy of another group: the
/// file it plays stays too.
#[test]
fn a_file_the_copy_of_a_group_left_alone_plays_stays() {
    let three = Three::new("kept-gone-copy-link");
    if super::super::delete::links_can_be_made(&three.root) {
        let (file, link) = (&three.pairs[0].1, &three.pairs[1].1);
        std::fs::remove_file(link).unwrap();
        super::super::delete::link_to_file(file, link);
        std::fs::remove_file(&three.pairs[1].0).unwrap();
        let m = merge_job(three.job(into_bin(&three)));
        assert_eq!(
            std::fs::read_to_string(link).unwrap(),
            format!("the sound of {}", three.copies[0])
        );
        assert!(file.is_file());
        let report = m.deleted.as_ref().unwrap();
        assert_eq!(report.shared, [three.copies[0].clone()]);
        assert_eq!(report.deleted, [three.copies[2].clone()]);
        assert_eq!(report.unread, 1);
    }
    let _ = std::fs::remove_dir_all(&three.root);
}

/// A merge the last run left part-way is not finished into a kept file that cannot be read.
#[test]
fn a_merge_into_a_file_that_cannot_be_read_is_not_finished() {
    let three = plain_three("finish-kept-empty");
    let data = &three.data;
    let record = PendingMerge::of(&groups_of(&three.pairs), 1);
    pending::write(data, &record).unwrap();
    std::fs::write(&three.pairs[2].0, "").unwrap();
    let before = stores_on_disk(data);
    assert_eq!(
        finish_interrupted_merge(data, &log_in(data), &hearts_in(data)),
        Leftover::SetAside
    );
    kept_aside(data, 3);
    assert_eq!(stores_on_disk(data), before);
    assert_eq!(in_place(&three), [true, true, true]);
    let _ = std::fs::remove_dir_all(&three.root);
}

/// In the window: the copy whose kept file is gone stays shown with its heart and row, the group
/// stays on the page, and the snackbar says why, with no Undo as nothing changed.
#[test]
fn the_window_says_a_copy_stayed_as_the_kept_file_could_not_be_read() {
    let root = scratch("window-kept-gone");
    let (_r, a, tracks) = trash_window(&root, false, &|tracks| {
        write_copies(tracks);
        std::fs::remove_file(&tracks[0].path).unwrap();
    });
    let mp3 = tracks[1].id.0.clone();
    assert_eq!(std::fs::read(&tracks[1].path).unwrap(), b"a copy");
    assert!(!root.join("bin").read_dir().unwrap().any(|_| true));
    assert!(!a.x.stores.hidden_set.contains(&mp3));
    assert!(a.x.stores.favorite_set.contains(&mp3));
    assert_eq!(a.x.stores.playlist_list[0].track_ids, vec![mp3]);
    assert_eq!(a.dups.groups.len(), 1);
    assert!(!a.dups.busy && !a.x.stores.held);
    let snack = a.x.snack.as_ref().expect("a snackbar");
    let unread = crate::i18n::fmt(crate::i18n::tmpl::dup_kept_unread(), &[&1usize]);
    assert_eq!(snack.text, unread);
    assert!(snack.undo.is_none());
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

/// A window over the two copies, the MP3 hearted and in a playlist, with the merge asked for and
/// its task (not yet run).
fn merge_asked(root: &Path) -> (App, iced::Task<Message>, String, String) {
    let data = root.join("data");
    let tracks = tracks(root);
    write_song_files(&tracks);
    let (flac, mp3) = (tracks[0].id.0.clone(), tracks[1].id.0.clone());
    favorites_in(&data)
        .add_all(&[lj_history::TrackId::new(&mp3)])
        .expect("heart");
    playlists_in(&data)
        .create("Mix", &[lj_library::TrackId::new(&mp3)])
        .expect("playlist");
    write_vectors(&root.join("vectors"), &tracks);
    let r = renderer();
    let mut a = window(root);
    find(&r, &mut a, &root.join("vectors"));
    assert_eq!(a.dups.groups.len(), 1, "one group of two copies");
    let _ = a.update(dp(Dp::AskKeepAll));
    assert!(matches!(a.x.dialog, Some(Dialog::Duplicates(_))));
    let task = a.update(dp(Dp::Merge));
    assert!(a.dups.busy);
    (a, task, flac, mp3)
}

/// A heart and a playlist row asked for in the window after the merge wrote its files, before the
/// window heard of it, are refused while the merge holds the lists; given anyway, they are
/// written over the merged lists, not from the window's copy of the lists before the merge
/// (which would give the MP3 its heart and row back and take the FLAC's).
#[test]
fn a_heart_given_while_a_merge_ends_keeps_the_merge() {
    let root = scratch("heart-after-merge");
    let (mut a, task, flac, mp3) = merge_asked(&root);
    let other = tracks(&root)[2].id.0.clone();
    let done = finish(task);
    assert!(
        matches!(done.as_slice(), [Message::Duplicates(Dp::Merged(m))] if m.ok),
        "{done:?}"
    );
    // The merge is on disk; the window has not had its message yet. A heart asked for now is
    // refused, and said so: the lists are held until the window hears of the merge.
    assert!(a.x.stores.held);
    let refused =
        a.x.stores
            .toggle_favorites(std::slice::from_ref(&other))
            .unwrap_err();
    assert_eq!(refused.kind(), std::io::ErrorKind::ResourceBusy);
    assert!(a.x.stores.refused);
    let _ = a.update(Message::Nothing);
    assert!(!a.x.stores.refused);
    assert_eq!(
        a.x.snack.as_ref().map(|s| s.text.as_str()),
        Some(s::lists_busy())
    );
    // Were they not held, the window's copy from before the merge would not be written over
    // the merged files: it reads them again first.
    a.x.stores.held = false;
    a.x.stores
        .toggle_favorites(std::slice::from_ref(&other))
        .expect("heart");
    let pl = a.x.stores.playlist_list[0].id.clone();
    a.x.stores
        .add_to_playlist(&pl, std::slice::from_ref(&other))
        .expect("row");
    a.settle_lists();
    for m in done {
        let _ = a.update(m);
    }
    let data = root.join("data");
    let hearts: Vec<String> = favorites_in(&data)
        .all()
        .unwrap()
        .iter()
        .map(|t| t.as_str().to_owned())
        .collect();
    assert!(
        hearts.contains(&flac) && hearts.contains(&other) && !hearts.contains(&mp3),
        "{hearts:?}"
    );
    let rows = playlists_in(&data).all().unwrap()[0].track_ids.clone();
    assert_eq!(rows, vec![flac.clone(), other.clone()]);
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

/// Hidden tracks that could not be read do not make the merged copy "shown again": where it went
/// is not forgotten.
#[test]
fn hidden_tracks_that_could_not_be_read_forget_no_merge() {
    let root = scratch("hidden-unread");
    let (mut a, task, flac, mp3) = merge_asked(&root);
    for m in finish(task) {
        let _ = a.update(m);
    }
    let data = root.join("data");
    assert_eq!(records::merges(&data).survivor_of(&mp3, &|_| false), flac);
    let record = data.join(lj_backup::merges::DUPLICATE_MERGES_FILE);
    let before = std::fs::read(&record).unwrap();
    // The hidden tracks' file cannot be read (a folder in its place) when the lists are read.
    let hidden = data.join(lj_library::hidden_tracks::HIDDEN_TRACKS_FILE_NAME);
    std::fs::remove_file(&hidden).unwrap();
    std::fs::create_dir_all(&hidden).unwrap();
    a.x.stores = super::super::data::Stores::open(&data);
    // The library as it shows with nothing hidden: the MP3 among the tracks.
    a.lib = Arc::new(Lib::build(Arc::from(tracks(&root))));
    for m in finish(a.duplicates_after_library()) {
        let _ = a.update(m);
    }
    assert_eq!(std::fs::read(&record).unwrap(), before);
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

/// [`Three`] with the Trash chosen; the merge's `nth` write of `step` (from 1; a list's is one a
/// group, the log's one for all) is
/// refused: a playlist or the hearts changed under it ("Playlist changed…", "Favorites
/// changed…"), or the log cannot be written. No file is asked for, every file stays where it
/// is, what was merged is said and has its Undo, and the Undo puts it all back.
fn a_merge_that_stops(name: &str, step: Step, nth: usize) {
    let three = Three::new(name);
    let data = three.data.clone();
    let asked = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let trash: super::super::delete::Trash = Arc::new({
        let asked = asked.clone();
        move |_: &Path| {
            asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Err(std::io::Error::other("not asked"))
        }
    });
    let log_file = data.join(names::LISTENING_HISTORY);
    let log_away = data.join("history moved away by the test");
    let mut job = three.job(trash);
    let seen = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    job.before = Some(Arc::new({
        let (seen, log_file, log_away) = (seen.clone(), log_file.clone(), log_away.clone());
        move |at| {
            if at != step || seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1 != nth {
                return true;
            }
            if at == Step::Log {
                // A folder full in the log's place: the rewrite cannot be put there.
                std::fs::rename(&log_file, &log_away).unwrap();
                std::fs::create_dir_all(&log_file).unwrap();
                std::fs::write(log_file.join("in the way"), "x").unwrap();
                return true;
            }
            // The list as the merge read it is no longer the list (an edit made meanwhile): its
            // compare-and-swap refuses.
            false
        }
    }));
    let m = merge_job(job);
    if step == Step::Log {
        std::fs::remove_dir_all(&log_file).unwrap();
        std::fs::rename(&log_away, &log_file).unwrap();
    }
    let groups_merged = nth - 1;
    assert_eq!(
        asked.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "no file asked for"
    );
    assert!(!m.ok);
    assert_eq!(m.merged, groups_merged);
    let report = m.deleted.clone().expect("the Trash was chosen");
    assert_eq!(report, super::super::delete::Report::default());
    assert_eq!(
        trash_merge_note(&m, &report),
        format!(
            "{} {}",
            s::dup_stopped(),
            crate::i18n::fmt(result_words(), &[&groups_merged, &0usize])
        )
    );
    for (kept, copy) in three.pairs.iter() {
        for p in [kept, copy] {
            assert_eq!(
                std::fs::read_to_string(p).unwrap(),
                format!("the sound of {}", id(p))
            );
        }
    }
    assert!(
        !three.bin.read_dir().unwrap().any(|_| true),
        "nothing in the Trash"
    );
    // The groups before the stop are merged and remembered; from it on, the copies keep their
    // listens. No copy is hidden: a merge that stops hides nothing.
    let listens = listens_on_disk(&data);
    for (i, copy) in three.copies.iter().enumerate() {
        let on = if i < groups_merged {
            &three.kepts[i]
        } else {
            copy
        };
        assert!(
            listens.contains(&(on.clone(), 1_000 * (i as i64 + 1))),
            "{copy}"
        );
        assert_eq!(&records::merges(&data).survivor_of(copy, &|_| false), on);
    }
    assert!(hidden_on_disk(&data).is_empty());
    // A merge that changed something keeps its record, for the next start to finish it; one
    // that changed nothing has none.
    assert_eq!(m.pending.is_some(), !m.journal.is_empty());
    assert_eq!(pending::exists(&data), !m.journal.is_empty());

    // Its Undo puts back what it changed; a list changed under it keeps the change.
    assert_eq!(m.journal.is_empty(), step != Step::Log && nth == 1);
    let hearts_times = super::super::hearts::HeartTimes::new(super::super::hearts::Noted::new(
        LinesFile::new(data.join(names::FAVORITE_TIMES)),
    ));
    assert!(undo_job(
        &data,
        &three.history,
        &hearts_times,
        &m.journal,
        m.pending
    ));
    assert_eq!(listens_on_disk(&data), three.listens_before);
    assert_eq!(hearts_on_disk(&data), three.hearts_before);
    assert_eq!(mix_on_disk(&data), three.mix_before);
    for copy in &three.copies {
        assert_eq!(&records::merges(&data).survivor_of(copy, &|_| false), copy);
    }
    // Undone, there is nothing left to finish.
    assert!(!pending::exists(&data));
    let _ = std::fs::remove_dir_all(&three.root);
}

#[test]
fn a_playlist_changed_under_the_second_group_moves_no_file() {
    a_merge_that_stops("stop-playlist", Step::Playlist, 2);
}

#[test]
fn a_playlist_changed_under_the_first_group_moves_no_file_and_changes_nothing() {
    a_merge_that_stops("stop-playlist-first", Step::Playlist, 1);
}

#[test]
fn hearts_changed_under_the_second_group_move_no_file() {
    a_merge_that_stops("stop-hearts", Step::Favorites, 2);
}

#[test]
fn a_log_that_cannot_be_written_moves_no_file() {
    a_merge_that_stops("stop-log", Step::Log, 1);
}

// ----- A plain merge stopped part-way: its record, and its finish at the next start -----

/// The heart times and "not in SMART" marks of [`Three`] too: copies 0 and 1 hearted at a time
/// of their own (2 without one), copy 0 not in SMART.
fn plain_three(name: &str) -> Three {
    let three = Three::new(name);
    let times = hearts_in(&three.data);
    for (i, at) in [(0usize, 5_000i64), (1, 6_000)] {
        times.update(&[lj_history::TrackId::new(&three.copies[i])], &[], at);
    }
    exclusions_in(&three.data)
        .exclude_track(&lj_history::TrackId::new(&three.copies[0]))
        .unwrap();
    three
}

/// The heart times as a start of the program reads them from `data`.
fn hearts_in(data: &Path) -> super::super::hearts::HeartTimes {
    super::super::hearts::HeartTimes::new(super::super::hearts::Noted::new(LinesFile::new(
        data.join(names::FAVORITE_TIMES),
    )))
}

/// Every store a merge writes, as it is on disk: the files byte for byte, the playlists by name
/// and rows.
fn stores_on_disk(data: &Path) -> Vec<(String, Vec<u8>)> {
    let mut out: Vec<(String, Vec<u8>)> = [
        names::FAVORITES,
        names::FAVORITE_TIMES,
        names::SMART_EXCLUSIONS,
        names::LISTENING_HISTORY,
        lj_library::hidden_tracks::HIDDEN_TRACKS_FILE_NAME,
        lj_backup::merges::DUPLICATE_MERGES_FILE,
    ]
    .iter()
    .map(|name| {
        (
            (*name).to_owned(),
            std::fs::read(data.join(name)).unwrap_or_default(),
        )
    })
    .collect();
    let lists: Vec<_> = playlists_in(data)
        .all()
        .expect("the playlists")
        .into_iter()
        .map(|p| (p.name, p.track_ids, p.added_track_ids))
        .collect();
    out.push(("playlists".to_owned(), format!("{lists:?}").into_bytes()));
    out
}

/// The stores of [`plain_three`] after its merge went through, whole.
fn merged_whole(name: &str) -> Vec<(String, Vec<u8>)> {
    let three = plain_three(name);
    let m = merge_job(plain_job(
        &three.data,
        &three.history,
        groups_of(&three.pairs),
    ));
    assert!(m.ok && m.pending.is_none() && m.merged == 3);
    assert!(
        !pending::exists(&three.data),
        "a whole merge leaves no record"
    );
    let stores = stores_on_disk(&three.data);
    let _ = std::fs::remove_dir_all(&three.root);
    stores
}

/// How a merge is cut off at a step: the program stops there, or the step's write fails.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cut {
    Stop,
    Fail,
}

/// [`plain_three`] merged without the Trash, cut off at the `nth` time (from 1) it comes to
/// `step`: the record stays (but where the merge changed nothing and could tell so), and the
/// next start finishes the merge to what a whole merge leaves; a second finish changes nothing.
fn cut_merge(name: &str, step: Step, nth: usize, cut: Cut) {
    let whole = merged_whole(name);
    let three = plain_three(name);
    let data = three.data.clone();
    let before = stores_on_disk(&data);
    let mut job = plain_job(&data, &three.history, groups_of(&three.pairs));
    let seen = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    job.before = Some(Arc::new({
        let seen = seen.clone();
        move |at| {
            if at != step || seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1 != nth {
                return true;
            }
            match cut {
                Cut::Stop => panic!("the program stops here"),
                Cut::Fail => false,
            }
        }
    }));
    let changed_nothing = step == Step::Playlist && nth == 1;
    match cut {
        Cut::Stop => {
            let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| merge_job(job)));
            assert!(stopped.is_err(), "{step:?} {nth}: the merge got there");
        }
        Cut::Fail => {
            let m = merge_job(job);
            assert!(
                seen.load(std::sync::atomic::Ordering::SeqCst) >= nth,
                "{step:?} {nth}: the merge got there"
            );
            // Only a refused removal of the record leaves the merge itself whole.
            assert_eq!(m.ok, step == Step::Settle, "{step:?} {nth}");
            if changed_nothing {
                assert!(m.journal.is_empty() && m.pending.is_none());
                assert!(
                    !pending::exists(&data),
                    "nothing changed, nothing to finish"
                );
                assert_eq!(stores_on_disk(&data), before);
                let _ = std::fs::remove_dir_all(&three.root);
                return;
            }
            if step != Step::Settle {
                assert!(m.pending.is_some(), "{step:?} {nth}");
            }
        }
    }
    // The record of the merge stays, naming every pair.
    let Ok(Pending::Merge(record)) = pending::read(&data) else {
        panic!("{step:?} {nth} {cut:?}: no record of the merge");
    };
    let mut pairs = record.pairs();
    pairs.sort();
    let mut expected: Vec<(String, String)> = three
        .copies
        .iter()
        .cloned()
        .zip(three.kepts.iter().cloned())
        .collect();
    expected.sort();
    assert_eq!(pairs, expected);
    if step != Step::Settle {
        assert_ne!(
            stores_on_disk(&data),
            whole,
            "{step:?} {nth}: cut off part-way"
        );
    }

    // The next start: the log and the heart times read afresh, the merge finished.
    drop(three.history);
    let history = log_in(&data);
    let left = finish_interrupted_merge(&data, &history, &hearts_in(&data));
    assert_eq!(left, Leftover::Finished(3), "{step:?} {nth} {cut:?}");
    assert!(!pending::exists(&data));
    assert_eq!(stores_on_disk(&data), whole, "{step:?} {nth} {cut:?}");
    // Finished twice, nothing changes: with no record, nothing is even read; with the record
    // back as the finish wrote it before it began (its removal lost), every step finds nothing
    // left to do.
    assert_eq!(
        finish_interrupted_merge(&data, &history, &hearts_in(&data)),
        Leftover::None
    );
    let record = PendingMerge {
        tries: record.tries + 1,
        left: None,
        ..record
    };
    pending::write(&data, &record).unwrap();
    assert_eq!(
        finish_interrupted_merge(&data, &log_in(&data), &hearts_in(&data)),
        Leftover::Finished(3)
    );
    assert!(!pending::exists(&data));
    assert_eq!(stores_on_disk(&data), whole);
    let _ = std::fs::remove_dir_all(&three.root);
}

/// Each `step` of the merge, at each time it comes to it, both ways.
fn cut_everywhere(name: &str, step: Step, times: usize) {
    for nth in 1..=times {
        for cut in [Cut::Stop, Cut::Fail] {
            cut_merge(&format!("{name}-{nth}-{cut:?}"), step, nth, cut);
        }
    }
}

#[test]
fn a_merge_cut_off_at_a_playlist_is_finished_at_the_next_start() {
    cut_everywhere("cut-playlist", Step::Playlist, 3);
}

#[test]
fn a_merge_cut_off_at_the_hearts_is_finished_at_the_next_start() {
    cut_everywhere("cut-hearts", Step::Favorites, 3);
}

#[test]
fn a_merge_cut_off_at_the_log_is_finished_at_the_next_start() {
    cut_everywhere("cut-log", Step::Log, 1);
}

#[test]
fn a_merge_cut_off_before_hiding_the_copies_is_finished_at_the_next_start() {
    cut_everywhere("cut-hide", Step::Hide, 1);
}

#[test]
fn a_merge_cut_off_before_its_marks_and_record_is_finished_at_the_next_start() {
    cut_everywhere("cut-record", Step::Record, 1);
}

#[test]
fn a_merge_cut_off_before_its_record_goes_is_finished_at_the_next_start() {
    cut_everywhere("cut-settle", Step::Settle, 1);
}

/// A finish that is itself cut off keeps the record, and the one after it finishes.
#[test]
fn a_finish_cut_off_is_finished_by_the_next() {
    let whole = merged_whole("finish-cut");
    let three = plain_three("finish-cut");
    let data = three.data.clone();
    let mut job = plain_job(&data, &three.history, groups_of(&three.pairs));
    job.before = Some(Arc::new(|at| at != Step::Favorites));
    let m = merge_job(job);
    assert!(!m.ok && m.pending.is_some());
    let log = Log {
        history: &three.history,
        before: Some(&|at| at != Step::Log),
    };
    assert_eq!(
        finish_logged(&data, &log, &hearts_in(&data)),
        Leftover::Stopped
    );
    assert!(pending::exists(&data));
    assert_eq!(
        finish_interrupted_merge(&data, &log_in(&data), &hearts_in(&data)),
        Leftover::Finished(3)
    );
    assert_eq!(stores_on_disk(&data), whole);
    let _ = std::fs::remove_dir_all(&three.root);
}

/// A merge started while one from before is left finishes that one first, then itself.
#[test]
fn a_merge_left_from_before_is_finished_before_the_next() {
    let three = plain_three("left-then-merge");
    let data = three.data.clone();
    let mut groups = groups_of(&three.pairs);
    let last = groups.split_off(2);
    let mut job = plain_job(&data, &three.history, groups);
    job.before = Some(Arc::new(|at| at != Step::Log));
    let m = merge_job(job);
    assert!(!m.ok && m.pending.is_some());
    let m = merge_job(plain_job(&data, &three.history, last));
    assert!(m.ok && m.pending.is_none());
    assert!(!pending::exists(&data));
    assert_eq!(hidden_on_disk(&data).len(), 3);
    for (i, copy) in three.copies.iter().enumerate() {
        assert_eq!(
            records::merges(&data).survivor_of(copy, &|_| false),
            three.kepts[i]
        );
    }
    let mut hearts = hearts_on_disk(&data);
    hearts.sort();
    let mut kepts = three.kepts.clone();
    kepts.sort();
    assert_eq!(hearts, kepts);
    assert_eq!(mix_on_disk(&data), three.kepts);
    let _ = std::fs::remove_dir_all(&three.root);
}

/// A record that cannot be read is kept aside (`.bad`, then `.bad.2`), never deleted, and changes
/// no store; a merge after it goes through.
#[test]
fn a_damaged_record_is_kept_aside() {
    let three = plain_three("damaged-record");
    let data = three.data.clone();
    let before = stores_on_disk(&data);
    let file = data.join(pending::PENDING_MERGE_FILE);
    let bad = |n: &str| data.join(format!("{}{n}", pending::PENDING_MERGE_FILE));
    std::fs::write(&file, "latentjam duplicate merge 1\n12\nnot hex\n").unwrap();
    assert_eq!(
        finish_interrupted_merge(&data, &three.history, &hearts_in(&data)),
        Leftover::Damaged
    );
    assert!(!file.exists());
    assert_eq!(
        std::fs::read_to_string(bad(".bad")).unwrap(),
        "latentjam duplicate merge 1\n12\nnot hex\n"
    );
    assert_eq!(stores_on_disk(&data), before);
    // Again: the next generation beside the first, which stays as it was.
    std::fs::write(&file, [0xff, 0xfe, 0x00]).unwrap();
    assert_eq!(
        finish_interrupted_merge(&data, &three.history, &hearts_in(&data)),
        Leftover::Damaged
    );
    assert_eq!(
        std::fs::read(bad(".bad.2")).unwrap(),
        vec![0xff, 0xfe, 0x00]
    );
    assert_eq!(
        std::fs::read_to_string(bad(".bad")).unwrap(),
        "latentjam duplicate merge 1\n12\nnot hex\n"
    );
    // A merge with a damaged record there keeps it aside too, then goes through.
    std::fs::write(&file, "torn").unwrap();
    let m = merge_job(plain_job(&data, &three.history, groups_of(&three.pairs)));
    assert!(m.ok);
    assert_eq!(std::fs::read_to_string(bad(".bad.3")).unwrap(), "torn");
    assert!(!file.exists());
    assert_eq!(hidden_on_disk(&data).len(), 3);
    let _ = std::fs::remove_dir_all(&three.root);
}

/// The window at its start: a merge left part-way by the last run is finished on a thread of its
/// own, the lists held meanwhile and read again after, and the listener told. With no record,
/// nothing is done.
#[test]
fn the_window_finishes_a_merge_left_from_the_last_run() {
    let root = scratch("start-finish");
    let data = root.join("data");
    let tracks = tracks(&root);
    // The kept track's file is there: a merge is finished only into a track the library has.
    write_song_files(&tracks);
    let (flac, mp3) = (tracks[0].id.0.clone(), tracks[1].id.0.clone());
    favorites_in(&data)
        .add_all(&[lj_history::TrackId::new(&mp3)])
        .expect("heart");
    playlists_in(&data)
        .create("Mix", &[lj_library::TrackId::new(&mp3)])
        .expect("playlist");
    let mut a = window(&root);
    assert!(matches!(
        finish(a.finish_interrupted_merges()).as_slice(),
        []
    ));
    assert!(!a.dups.busy && !a.x.stores.held);
    // The last run wrote the record of merging the MP3 into the FLAC and stopped.
    pending::write(
        &data,
        &PendingMerge {
            token: 1,
            groups: vec![(flac.clone(), vec![mp3.clone()])],
            ..PendingMerge::default()
        },
    )
    .unwrap();
    let task = a.finish_interrupted_merges();
    assert!(a.dups.busy && a.x.stores.held);
    let done = finish(task);
    assert!(
        matches!(
            done.as_slice(),
            [Message::Duplicates(Dp::Leftover(Leftover::Finished(1)))]
        ),
        "{done:?}"
    );
    for m in done {
        let _ = a.update(m);
    }
    assert!(!a.dups.busy && !a.x.stores.held);
    assert!(!pending::exists(&data));
    assert!(a.x.stores.hidden_set.contains(&mp3));
    assert!(a.x.stores.favorite_set.contains(&flac));
    assert!(!a.x.stores.favorite_set.contains(&mp3));
    assert_eq!(a.x.stores.playlist_list[0].track_ids, vec![flac.clone()]);
    assert_eq!(records::merges(&data).survivor_of(&mp3, &|_| false), flac);
    let snack = a.x.snack.as_ref().expect("a snackbar");
    assert_eq!(snack.text, s::dup_merged());
    assert!(snack.undo.is_none());
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

/// A merged copy that plays on, and stands in the queue, is the song kept for it: its heart, F,
/// the menu and the saved queue are that song's; its tags and its file are not.
#[test]
fn a_merged_copy_that_still_plays_is_the_kept_song() {
    use crate::app::Act;
    use crate::ui::menu::Entry;
    let root = scratch("standing");
    let data = root.join("data");
    let tracks = tracks(&root);
    write_song_files(&tracks);
    let (kept, copy, other) = (
        tracks[0].id.0.clone(),
        tracks[1].id.0.clone(),
        tracks[2].id.0.clone(),
    );
    write_vectors(&root.join("vectors"), &tracks);
    let r = renderer();
    let mut a = window(&root);
    find(&r, &mut a, &root.join("vectors"));
    let job = a.merge_job_now(vec![(a.dups.groups[0].clone(), kept.clone())], false);
    let m = merge_job(job);
    assert!(m.ok);
    let _ = a.update(dp(Dp::Merged(Arc::new(m))));
    // The library read again, without the copy.
    let left: Vec<Track> = (tracks.iter())
        .filter(|t| t.id.0 != copy)
        .cloned()
        .collect();
    let lib = Arc::new(Lib::build(Arc::from(left)));
    let _ = a.update(Message::LibraryReady(a.scan_generation, lib));
    let row = |n: usize| lj_player::TrackDescriptor::from(&tracks[n]);
    a.ps.track = Some(row(1));
    a.ps.queue = vec![row(1), row(2)].into();
    a.ps.queue_index = 0;
    assert_eq!(a.playing_song(), None);
    assert_eq!(a.playing_standing(), a.lib.by_id.get(&kept).copied());
    assert!(a.foryou_inputs().excluded.contains(&kept));
    // Its cover too: its own file may have gone to the Trash.
    let song = *a.lib.by_id.get(&kept).unwrap();
    assert_eq!(a.playing_key(), Some(a.lib.songs[song].key));
    // The artist under the title leads to the page, as for any song.
    let (body, white) = (crate::theme::BODY, iced::Color::WHITE);
    let artist = (0..60).any(|y| {
        let titles = crate::views::bar::titles(&a, body, body, white, white, false);
        let at = Point::new(4.0, y as f32);
        (click_in(&r, titles, Size::new(600.0, 200.0), at).iter())
            .any(|m| matches!(m, Message::Go(Page::Artist(_)) | Message::Menu(..)))
    });
    assert!(artist, "the artist is a link");

    // The heart, pressed, then F.
    let heart = |a: &App| {
        let heart = a.heart(36.0, 20.0, iced::Color::WHITE);
        click_in(&r, heart, Size::new(200.0, 200.0), Point::new(18.0, 18.0))
    };
    for m in heart(&a) {
        let _ = a.update(m);
    }
    assert_eq!(a.x.stores.favorite_list, std::slice::from_ref(&kept));
    let menu = a.player_menu();
    let on = |label: &str| {
        menu.iter().any(|e| {
            matches!(e, Entry::Item(i)
                if i.label == label && (i.action.is_some() || i.submenu.is_some()))
        })
    };
    assert!(on(s::remove_favorite()), "the heart shows");
    assert!(on(s::add_to_playlist()) && on(s::information()) && on(s::no_rec_track()));
    assert!(!on(s::edit_tags()) && !on(s::delete_from_device()));
    let _ = a.key_favorite();
    assert!(a.x.stores.favorite_list.is_empty());

    // The queue saved as a playlist: the kept song in the copy's place, and once.
    let saved = |a: &App| {
        let menu = a.save_queue_menu();
        let songs = menu.iter().find_map(|e| match e {
            Entry::Item(i) => match &i.action {
                Some(Act::X(X::NewPlaylist(songs))) => Some(Arc::clone(songs)),
                _ => None,
            },
            Entry::Divider => None,
        });
        a.ids(&songs.expect("New playlist"))
    };
    assert_eq!(saved(&a), [kept.clone(), other.clone()]);
    a.ps.queue = vec![row(1), row(2), row(0)].into();
    assert_eq!(saved(&a), [other, kept.clone()]);
    drop(a);

    // The next start reads where the copy went with its first library.
    let mut a = window(&root);
    assert!(a.dups.merges.is_empty());
    for m in finish(a.duplicates_after_library()) {
        let _ = a.update(m);
    }
    assert_eq!(a.dups.merges.survivor(&copy), kept);
    assert_eq!(records::merges(&data).survivor(&copy), kept);
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

/// A merge that stops part-way in the window says so and offers its Undo, which takes the record
/// away with the rest.
#[test]
fn a_merge_stopped_in_the_window_says_so_and_its_undo_leaves_nothing_to_finish() {
    let root = scratch("stopped-window");
    let data = root.join("data");
    let tracks = tracks(&root);
    write_song_files(&tracks);
    let (flac, mp3) = (tracks[0].id.0.clone(), tracks[1].id.0.clone());
    favorites_in(&data)
        .add_all(&[lj_history::TrackId::new(&mp3)])
        .expect("heart");
    playlists_in(&data)
        .create("Mix", &[lj_library::TrackId::new(&mp3)])
        .expect("playlist");
    write_vectors(&root.join("vectors"), &tracks);
    let r = renderer();
    let mut a = window(&root);
    find(&r, &mut a, &root.join("vectors"));
    assert_eq!(a.dups.groups.len(), 1, "one group of two copies");
    // The merge as its thread runs it, its hiding of the copy refused.
    let mut job = a.merge_job_now(vec![(a.dups.groups[0].clone(), flac.clone())], false);
    job.before = Some(Arc::new(|at| at != Step::Hide));
    a.dups.busy = true;
    a.x.stores.held = true;
    let m = merge_job(job);
    assert!(!m.ok && m.pending.is_some());
    assert!(pending::exists(&data));
    let _ = a.update(dp(Dp::Merged(Arc::new(m))));
    let snack = a.x.snack.as_ref().expect("a snackbar");
    assert_eq!(snack.text, s::dup_stopped());
    assert!(matches!(
        snack.undo,
        Some(Undo::Duplicates(Undone::Merge(_, Some(_))))
    ));
    let task = a.update(Message::X(X::SnackAction));
    let done = finish(task);
    assert!(
        matches!(done.as_slice(), [Message::Duplicates(Dp::Undone(true))]),
        "{done:?}"
    );
    for m in done {
        let _ = a.update(m);
    }
    assert!(!pending::exists(&data), "undone, nothing is left to finish");
    assert!(a.x.stores.favorite_set.contains(&mp3));
    assert!(!a.x.stores.favorite_set.contains(&flac));
    assert_eq!(a.x.stores.playlist_list[0].track_ids, vec![mp3.clone()]);
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

/// The files of the window's two copies (a FLAC and an MP3 of one song), written as small files
/// in the temp folder, so that a check of whether a track's file is there finds them.
fn write_song_files(tracks: &[Track]) {
    for t in &tracks[..2] {
        std::fs::create_dir_all(t.path.parent().unwrap()).unwrap();
        std::fs::write(&t.path, format!("the sound of {}", t.id.0)).unwrap();
    }
}

/// The start finishes a merge left before it hid the copy while the first library read checks
/// the record of merged copies: the check, whichever runs first, does not take the copy the
/// finish hid for one the listener brought back, and where it went is not forgotten.
#[test]
fn the_start_finish_and_the_first_library_read_forget_no_merge() {
    let root = scratch("start-finish-vs-library");
    let data = root.join("data");
    let tracks = tracks(&root);
    write_song_files(&tracks);
    let (flac, mp3) = (tracks[0].id.0.clone(), tracks[1].id.0.clone());
    // An earlier merge is remembered, so the library read checks the record.
    records::remember_merges(&data, &[("an old copy".to_owned(), "its song".to_owned())]).unwrap();
    let mut a = window(&root);
    assert!(a.x.stores.hidden_known);
    assert!(a.lib.core.iter().any(|t| t.id.0 == mp3), "the copy shows");
    // The last run wrote the record of merging the MP3 into the FLAC and stopped before it hid
    // the MP3.
    pending::write(
        &data,
        &PendingMerge {
            token: 1,
            groups: vec![(flac.clone(), vec![mp3.clone()])],
            ..PendingMerge::default()
        },
    )
    .unwrap();
    // The library read's check starts while the finish holds the data folder's lock; it runs
    // once the finish has hidden the copy and remembered where it went.
    let held = lj_backup::device::lock_data();
    let check = a.duplicates_after_library();
    let history = a.history_for_duplicates();
    let log = Log {
        history: &history,
        before: None,
    };
    assert_eq!(
        finish_left(&data, &log, &a.hearts.times, &left_unread(&data)),
        Leftover::Finished(1)
    );
    drop(held);
    for m in finish(check) {
        let _ = a.update(m);
    }
    assert!(hidden_on_disk(&data).contains(&mp3));
    assert_eq!(records::merges(&data).survivor_of(&mp3, &|_| false), flac);
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

/// [`plain_three`] merged without the Trash, its `nth` write of `step` refused: the merge stops
/// with the program running and its record stays, saying what the stores held of each copy.
fn stopped_three(name: &str, step: Step, nth: usize) -> Three {
    let three = plain_three(name);
    let mut job = plain_job(&three.data, &three.history, groups_of(&three.pairs));
    let seen = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    job.before = Some(Arc::new(move |at| {
        at != step || seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1 != nth
    }));
    let m = merge_job(job);
    assert!(!m.ok && m.pending.is_some(), "{step:?} {nth}");
    let Ok(Pending::Merge(record)) = pending::read(&three.data) else {
        panic!("no record of the stopped merge");
    };
    assert_eq!(record.left.as_ref().map(Vec::len), Some(3));
    three
}

/// The record of `data`, of a merge of `copies` copies, was kept aside whole, and no record is
/// left.
fn kept_aside(data: &Path, copies: usize) {
    assert!(!pending::exists(data));
    let bad = data.join(format!("{}.bad", pending::PENDING_MERGE_FILE));
    let text = std::fs::read_to_string(&bad).expect("the record kept aside");
    assert!(
        matches!(pending::decode(&text), Some(r) if r.pairs().len() == copies),
        "{text}"
    );
}

/// A merge stopped after it hid the copies; the listener shows one again in Settings. The next
/// start does not hide it again: the record is kept aside and every store stays as it is.
#[test]
fn a_copy_shown_again_after_a_stopped_merge_is_not_hidden_again() {
    let three = stopped_three("shown-again", Step::Record, 1);
    let data = three.data.clone();
    assert_eq!(hidden_on_disk(&data).len(), 3);
    HiddenTracks::in_dir(&data)
        .unhide(std::slice::from_ref(&three.copies[0]))
        .unwrap();
    let before = stores_on_disk(&data);
    assert_eq!(
        finish_interrupted_merge(&data, &log_in(&data), &hearts_in(&data)),
        Leftover::SetAside
    );
    kept_aside(&data, 3);
    assert_eq!(stores_on_disk(&data), before);
    assert!(!hidden_on_disk(&data).contains(&three.copies[0]));
    let _ = std::fs::remove_dir_all(&three.root);
}

/// A merge stopped before it hid the copies; the listener hearts one and puts it in a playlist.
/// The next merge does not move that heart and that row to the kept track: the record from
/// before is kept aside, said, and the new merge goes through.
#[test]
fn a_copy_hearted_after_a_stopped_merge_keeps_its_heart_and_row() {
    let three = plain_three("hearted-after");
    let data = three.data.clone();
    let mut groups = groups_of(&three.pairs);
    let last = groups.split_off(2);
    let mut job = plain_job(&data, &three.history, groups);
    job.before = Some(Arc::new(|at| at != Step::Hide));
    let m = merge_job(job);
    assert!(!m.ok && m.pending.is_some());
    let copy = three.copies[1].clone();
    favorites_in(&data)
        .add_all(&[lj_history::TrackId::new(&copy)])
        .unwrap();
    playlists_in(&data)
        .create("Later", &[lj_library::TrackId::new(&copy)])
        .unwrap();
    let m = merge_job(plain_job(&data, &three.history, last));
    assert!(m.ok && m.aside, "merged, the one from before set aside");
    kept_aside(&data, 2);
    assert!(hearts_on_disk(&data).contains(&copy));
    let later = playlists_in(&data).all().unwrap();
    let later = later.iter().find(|p| p.name == "Later").unwrap();
    assert_eq!(later.track_ids, vec![copy.clone()]);
    let hidden = hidden_on_disk(&data);
    assert!(!hidden.contains(&copy) && !hidden.contains(&three.copies[0]));
    assert!(hidden.contains(&three.copies[2]));
    let _ = std::fs::remove_dir_all(&three.root);
}

/// A merge stopped part-way; the listener restores a backup from before it. The next start does
/// not merge over the restored stores.
#[test]
fn a_restore_after_a_stopped_merge_is_not_merged_over() {
    let three = plain_three("restore-after");
    let data = three.data.clone();
    let hearts_file = std::fs::read(data.join(names::FAVORITES)).unwrap();
    let mut job = plain_job(&data, &three.history, groups_of(&three.pairs));
    job.before = Some(Arc::new(|at| at != Step::Hide));
    assert!(merge_job(job).pending.is_some());
    assert!(hearts_on_disk(&data)
        .iter()
        .all(|h| !three.copies.contains(h)));
    let read = lj_backup::device::read_files(&data).unwrap();
    lj_backup::device::commit(
        &data,
        &read,
        &[(names::FAVORITES, hearts_file)],
        &mut |a, b| std::fs::rename(a, b),
    )
    .unwrap();
    let before = stores_on_disk(&data);
    assert_eq!(
        finish_interrupted_merge(&data, &log_in(&data), &hearts_in(&data)),
        Leftover::SetAside
    );
    kept_aside(&data, 3);
    assert_eq!(stores_on_disk(&data), before);
    assert_eq!(hearts_on_disk(&data), three.hearts_before);
    let _ = std::fs::remove_dir_all(&three.root);
}

/// The program stopped in a merge; a kept track's file is gone before the next start. Nothing
/// is moved onto a track the library no longer has.
#[test]
fn a_merge_into_a_track_gone_since_is_not_finished() {
    let three = plain_three("kept-gone");
    let data = three.data.clone();
    let mut job = plain_job(&data, &three.history, groups_of(&three.pairs));
    job.before = Some(Arc::new(|at| {
        assert!(at != Step::Log, "the program stops here");
        true
    }));
    let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| merge_job(job)));
    assert!(stopped.is_err());
    drop(three.history);
    std::fs::remove_file(&three.pairs[2].0).unwrap();
    let before = stores_on_disk(&data);
    assert_eq!(
        finish_interrupted_merge(&data, &log_in(&data), &hearts_in(&data)),
        Leftover::SetAside
    );
    kept_aside(&data, 3);
    assert_eq!(stores_on_disk(&data), before);
    let _ = std::fs::remove_dir_all(&three.root);
}

/// A merge stopped part-way, and other songs were played and hearted since: they are not the
/// copies', so the next start finishes it.
#[test]
fn a_stopped_merge_is_finished_over_what_other_songs_got_since() {
    let whole = merged_whole("others-since");
    let three = stopped_three("others-since", Step::Log, 1);
    let data = three.data.clone();
    let history = log_in(&data);
    history.record(played("another song", 50_000)).unwrap();
    favorites_in(&data)
        .add_all(&[lj_history::TrackId::new("another song")])
        .unwrap();
    assert_eq!(
        finish_interrupted_merge(&data, &history, &hearts_in(&data)),
        Leftover::Finished(3)
    );
    assert!(!pending::exists(&data));
    assert_eq!(hidden_on_disk(&data).len(), 3);
    assert_ne!(
        stores_on_disk(&data),
        whole,
        "the other song's listen and heart stay"
    );
    assert!(hearts_on_disk(&data).contains(&"another song".to_owned()));
    let _ = std::fs::remove_dir_all(&three.root);
}

/// A finish that keeps failing (a store that stays unwritable) is set aside at its third try,
/// and the next merge goes through instead of saying "stopped" forever.
#[test]
fn a_finish_that_keeps_failing_is_set_aside_and_merges_go_on() {
    let three = stopped_three("keeps-failing", Step::Favorites, 1);
    let data = three.data.clone();
    let log = Log {
        history: &three.history,
        before: Some(&|at| at != Step::Log),
    };
    for tries in 1..FINISH_TRIES {
        assert_eq!(
            finish_logged(&data, &log, &hearts_in(&data)),
            Leftover::Stopped
        );
        let Ok(Pending::Merge(record)) = pending::read(&data) else {
            panic!("the record stays");
        };
        assert_eq!(record.tries, tries);
    }
    assert_eq!(
        finish_logged(&data, &log, &hearts_in(&data)),
        Leftover::SetAside
    );
    kept_aside(&data, 3);
    // The copies can be merged again from the page, and that merge goes through.
    let m = merge_job(plain_job(&data, &three.history, groups_of(&three.pairs)));
    assert!(m.ok && !m.aside && m.pending.is_none());
    assert_eq!(hidden_on_disk(&data).len(), 3);
    let _ = std::fs::remove_dir_all(&three.root);
}

/// A merge whose every store is done but whose record cannot be taken away (its removal keeps
/// failing) holds up no later merge: that one's record goes over it, and the next start finishes
/// what is left of it, which is nothing.
#[test]
fn a_whole_merge_whose_record_stays_holds_up_no_merge() {
    let three = plain_three("record-stays");
    let data = three.data.clone();
    let mut groups = groups_of(&three.pairs);
    let last = groups.split_off(2);
    let mut job = plain_job(&data, &three.history, groups);
    job.before = Some(Arc::new(|at| at != Step::Settle));
    let m = merge_job(job);
    assert!(m.ok && pending::exists(&data));
    let mut job = plain_job(&data, &three.history, last);
    job.before = Some(Arc::new(|at| at != Step::Settle));
    let m = merge_job(job);
    assert!(m.ok && !m.aside, "merged");
    assert_eq!(hidden_on_disk(&data).len(), 3);
    let Ok(Pending::Merge(record)) = pending::read(&data) else {
        panic!("the last merge's record stays");
    };
    assert_eq!(
        record.pairs(),
        vec![(three.copies[2].clone(), three.kepts[2].clone())]
    );
    let whole = stores_on_disk(&data);
    assert_eq!(
        finish_interrupted_merge(&data, &log_in(&data), &hearts_in(&data)),
        Leftover::Finished(1)
    );
    assert!(!pending::exists(&data));
    assert_eq!(stores_on_disk(&data), whole);
    let _ = std::fs::remove_dir_all(&three.root);
}

/// The window at its start: a merge left by the last run into a track whose file is gone is not
/// finished; the listener is told once, and the stores stay as they are.
#[test]
fn the_window_says_a_merge_left_from_the_last_run_was_not_finished() {
    let root = scratch("start-aside");
    let data = root.join("data");
    let tracks = tracks(&root);
    let (flac, mp3) = (tracks[0].id.0.clone(), tracks[1].id.0.clone());
    favorites_in(&data)
        .add_all(&[lj_history::TrackId::new(&mp3)])
        .expect("heart");
    let mut a = window(&root);
    // The FLAC's file is not there (the window's files are names only).
    pending::write(
        &data,
        &PendingMerge {
            token: 1,
            groups: vec![(flac.clone(), vec![mp3.clone()])],
            ..PendingMerge::default()
        },
    )
    .unwrap();
    let done = finish(a.finish_interrupted_merges());
    assert!(
        matches!(
            done.as_slice(),
            [Message::Duplicates(Dp::Leftover(Leftover::SetAside))]
        ),
        "{done:?}"
    );
    for m in done {
        let _ = a.update(m);
    }
    assert!(!a.dups.busy && !a.x.stores.held);
    assert!(!pending::exists(&data));
    assert!(data
        .join(format!("{}.bad", pending::PENDING_MERGE_FILE))
        .exists());
    assert!(!a.x.stores.hidden_set.contains(&mp3));
    assert!(a.x.stores.favorite_set.contains(&mp3));
    let snack = a.x.snack.as_ref().expect("a snackbar");
    assert_eq!(snack.text, s::dup_set_aside());
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

/// The program ends while the first file is on its way to the Trash: the merge is whole, the
/// other files stay, hidden, and its words say so.
#[test]
fn ending_in_a_merge_moves_no_further_file() {
    let three = Three::new("ending");
    let writing = crate::writing::Writing::default();
    let (ends, bin) = (writing.clone(), three.bin.clone());
    let trash: super::super::delete::Trash = Arc::new(move |p: &Path| {
        ends.end();
        std::fs::rename(p, bin.join(p.file_name().unwrap()))
    });
    let trash = super::super::delete::until_the_end(&trash, &writing);
    let merged = merge_job(three.job(trash));
    assert!(merged.ok);
    let there: Vec<bool> = three.pairs.iter().map(|(_, c)| c.exists()).collect();
    assert_eq!(there, [false, true, true]);
    assert_eq!(
        merged_words(&merged),
        note(3, 1, &[crate::i18n::fmt(kept_words(), &[&2usize])])
    );
    let mut hidden = hidden_on_disk(&three.data);
    hidden.sort();
    assert_eq!(hidden, three.copies[1..]);
}

/// "Keep recommended copies" leaves out a group where the listener picked another copy: neither
/// the pick nor the recommended copy goes by it.
#[test]
fn keeping_the_recommended_copies_leaves_out_a_group_with_another_pick() {
    let root = scratch("other-pick");
    write_vectors(&root.join("vectors"), &tracks(&root));
    let r = renderer();
    let mut a = window(&root);
    find(&r, &mut a, &root.join("vectors"));
    let group = a.dups.groups[0].clone();
    let recommended = group.recommended.track.id.0.clone();
    let other = (group.copies.iter())
        .map(|c| c.track.id.0.clone())
        .find(|id| *id != recommended)
        .expect("another copy");

    let _ = a.update(dp(Dp::Choose(group.key(), other.clone())));
    assert!(!a.dups.any_recommended());
    let _ = a.update(dp(Dp::AskKeepAll));
    assert!(a.x.dialog.is_none(), "nothing is left for it");
    // Its own button keeps the pick.
    let _ = a.update(dp(Dp::AskKeep(group.key())));
    let Some(Dialog::Duplicates(ask)) = &a.x.dialog else {
        panic!("no question");
    };
    assert_eq!((ask.recommended, &ask.merges[0].1), (false, &other));
    let _ = a.update(Message::X(X::Cancel));

    let _ = a.update(dp(Dp::Choose(group.key(), recommended.clone())));
    let _ = a.update(dp(Dp::AskKeepAll));
    let Some(Dialog::Duplicates(ask)) = &a.x.dialog else {
        panic!("no question");
    };
    assert_eq!((ask.recommended, &ask.merges[0].1), (true, &recommended));
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

/// Songs not analysed yet are not called unique, and the finder looks once more when the analysis
/// has ended.
#[test]
fn no_song_is_called_unique_before_it_was_compared() {
    let root = scratch("not-compared");
    let tracks = tracks(&root);
    let all = tracks.len();
    write_vectors(&root.join("vectors"), &tracks[..1]);
    let r = renderer();
    let mut a = window(&root);
    find(&r, &mut a, &root.join("vectors"));
    assert!(a.dups.groups.is_empty());
    assert!(!shows(&r, &a, s::dup_empty()));
    assert!(shows(&r, &a, &s::analysis_done(1, all)));

    let tell = |a: &mut App, state, done| {
        let mut status = a.x.analysis.clone();
        (status.state, status.done, status.total) = (state, done, all);
        let _ = a.update(Message::X(X::Analysis(Box::new(status))));
    };
    tell(&mut a, lj_app_analysis::State::Running, all - 1);
    assert!(a.dups.scanning.is_none(), "not while it runs");
    tell(&mut a, lj_app_analysis::State::Done, all);
    assert!(a.dups.scanning.is_some(), "once it has ended");

    // Compared as before: no more runs for the same analysis.
    let run = a.dups.run;
    let found = Found {
        groups: Vec::new(),
        coverage: a.dups.coverage,
    };
    let _ = a.update(dp(Dp::Found(run, Ok(Arc::new(found)))));
    tell(&mut a, lj_app_analysis::State::Done, all);
    assert_eq!((a.dups.run, a.dups.scanning), (run, None));

    // Looked for while the analysis takes a library in, as after a tag save: once more at its
    // end, although no more songs are analysed than before, and only once. The same when it is
    // held on a low battery.
    use lj_app_analysis::State;
    for state in [State::Syncing, State::WaitingBattery, State::Paused] {
        tell(&mut a, state, all);
        let _ = a.start_duplicate_scan();
        for again in [true, false] {
            let run = a.dups.run;
            let found = Found {
                groups: Vec::new(),
                coverage: a.dups.coverage,
            };
            let _ = a.update(dp(Dp::Found(run, Ok(Arc::new(found)))));
            assert_eq!(a.dups.run, run);
            tell(&mut a, State::Done, all);
            assert_eq!(a.dups.scanning.is_some(), again);
        }
    }

    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

/// Only there so that a broken run ends.
const NEVER: std::time::Duration = std::time::Duration::from_secs(30);

/// Whether another thread (the player's, the window's) can have the data folder's lock now.
fn data_lock_is_free() -> bool {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        drop(lj_backup::device::lock_data());
        let _ = tx.send(());
    });
    rx.recv_timeout(NEVER).is_ok()
}

/// Two merged copies the library shows again, in the data folder of `root`: the tracks, and
/// the ids of the copies.
fn two_shown_again(root: &Path) -> (Vec<Track>, [String; 2]) {
    let tracks = tracks(root);
    let ids = [tracks[0].id.0.clone(), tracks[1].id.0.clone()];
    let merged = ids.clone().map(|id| (id, "kept".to_owned()));
    records::remember_merges(&root.join("data"), &merged).unwrap();
    (tracks, ids)
}

/// A drive that does not answer holds up no listen and no heart, and the next library reads leave
/// its files alone: no thread is added to the one that waits.
#[test]
fn a_merged_copy_on_a_drive_that_does_not_answer_holds_up_nothing() {
    let root = scratch("record-dead-drive");
    let data = root.join("data");
    let (tracks, ids) = two_shown_again(&root);
    let looking = Looking::default();
    let (mut told, looks) = (Vec::new(), std::cell::Cell::new(0));
    let free = std::cell::Cell::new(true);
    check_record(
        &data,
        &tracks,
        &looking,
        &|_| {
            looks.set(looks.get() + 1);
            free.set(free.get() && data_lock_is_free());
            if free.get() {
                // The library read again meanwhile.
                let mut again = 0;
                let look = |_: &Path| panic!("looked at twice");
                check_record(&data, &tracks, &looking, &look, &mut |merges| {
                    again += 1;
                    assert_eq!(merges.copies().count(), 2);
                });
                assert_eq!(again, 1, "the window has the record all the same");
            }
            true
        },
        &mut |merges| told.push(merges.copies().count()),
    );
    assert!(free.get(), "the lock was held through a look");
    assert!(looks.get() >= 2);
    // Told before the looks, and after them: both are tracks of their own again.
    assert_eq!((told.first(), told.last()), (Some(&2), Some(&0)));
    assert!(looking.ids().is_empty());
    let left = records::merges(&data);
    assert_eq!(ids.each_ref().map(|id| left.survivor(id)), ids);
    let _ = std::fs::remove_dir_all(&root);
}

/// A copy whose file is not there stays merged; so does one whose file was seen just before a
/// merge moved it to the Trash.
#[test]
fn a_look_from_before_a_merge_forgets_no_merge() {
    let root = scratch("record-merge-between");
    let data = root.join("data");
    let (tracks, ids) = two_shown_again(&root);
    let merged_again = std::cell::Cell::new(false);
    let first = &tracks[0].path;
    check_record(
        &data,
        &tracks,
        &Looking::default(),
        &|p| {
            if p != first || merged_again.get() {
                return false;
            }
            merged_again.set(true);
            let _data = lj_backup::device::lock_data();
            lj_backup::device::files_changed();
            true
        },
        &mut |_| {},
    );
    assert!(merged_again.get());
    let left = records::merges(&data);
    assert_eq!(ids.each_ref().map(|id| left.survivor(id)), ["kept", "kept"]);
    let _ = std::fs::remove_dir_all(&root);
}
