// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The Search page in the real window over a synthetic library: typed queries, years and
//! decades, the marks, stale answers, SMART's meaning tier and the lyrics. The work the search
//! schedules is run here, in order, its timers delivered when a test chooses (`search_run_all`):
//! nothing plays, no sound device is opened, at a pinned clock.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use iced::advanced::layout::{Layout, Limits};
use iced::advanced::renderer::Headless;
use iced::advanced::widget::{Operation, Tree};
use iced::{Pixels, Rectangle, Size};
use lj_core::{AppDirs, Track, TrackId};
use lj_player::{Player, PlayerConfig, PlayerCore};
use lj_search::ScoredTrack;

use crate::app::clock::Clock;
use crate::app::library::Lib;
use crate::app::search::{Job, Searching};
use crate::app::{App, Message, Page};
use crate::Deps;

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("lj-search-{}-{name}", std::process::id()));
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

fn track(n: usize, title: &str, artist: &str, album: &str, year: i32, folder: &Path) -> Track {
    let path = folder.join(format!("t{n:02}.mp3"));
    Track {
        id: TrackId(path.to_string_lossy().into_owned()),
        path,
        title: title.to_string(),
        artists: vec![artist.to_string()],
        credit: None,
        album: Some(album.to_string()),
        album_artist: None,
        track_number: Some(1),
        disc_number: None,
        year: Some(year),
        original_year: None,
        genre: Some("Rock".to_string()),
        duration_ms: 200_000,
        file_size: 1,
        mtime_ms: 0,
        added_ms: 0,
    }
}

/// Named songs, then fillers: more tracks than For You leaves out as queued next. The files are
/// not there (`folder` is a name in the scratch folder) unless a test writes them.
fn tracks(folder: &Path) -> Vec<Track> {
    let named = [
        ("Smells Like Teen Spirit", "Nirvana", "Nevermind", 1991),
        ("Teenage Dream", "Katy Perry", "Teenage Dream", 2010),
        (
            "Spirit in the Sky",
            "Norman Greenbaum",
            "Spirit in the Sky",
            1969,
        ),
        ("Take On Me", "a-ha", "Hunting High and Low", 1985),
        ("Running Up That Hill", "Kate Bush", "Hounds of Love", 1985),
        (
            "Everybody Wants to Rule the World",
            "Tears for Fears",
            "Songs from the Big Chair",
            1985,
        ),
        ("Wonderwall", "Oasis", "Morning Glory", 1995),
        ("Zombie", "The Cranberries", "No Need to Argue", 1994),
        ("Группа крови", "Кино", "Группа крови", 1988),
        ("Café de Flore", "Doctor Rockit", "Indoor Fireworks", 1996),
    ];
    let mut out: Vec<Track> = named
        .iter()
        .enumerate()
        .map(|(i, (t, a, al, y))| track(i, t, a, al, *y, folder))
        .collect();
    let fillers = lj_foryou::inputs::FOR_YOU_QUEUED_EXCLUSION + 8;
    for i in 0..fillers {
        let n = out.len();
        out.push(track(
            n,
            &format!("Quiet piece {}", i + 1),
            &format!("Ensemble {}", i % 4),
            "Pieces",
            2003,
            folder,
        ));
    }
    out
}

/// A window over the library, the search's start-up work done.
fn window(root: &Path) -> App {
    let (mut a, _) = App::boot(deps(root));
    let zone = lj_platform::LocalZone::from_posix_rule("UTC0").expect("a rule");
    a.set_clock(Clock::pinned(1_780_000_000_000, zone));
    let lib = Lib::build(Arc::from(tracks(&root.join("music"))));
    let _ = a.update(Message::LibraryReady(a.scan_generation, Arc::new(lib)));
    a.search_run_all();
    a
}

/// Types `q` into the search field as one edit.
fn typed(a: &mut App, q: &str) {
    let _ = a.update(Message::SearchInput(q.to_string()));
}

/// The titles of the list shown.
fn shown(a: &App) -> Vec<String> {
    a.page_songs()
        .iter()
        .map(|&i| a.lib.title(i).to_string())
        .collect()
}

/// What lj-search answers for `q` over this library with nothing else known (no meaning, no
/// lyrics, no listens): the engine's own order.
fn engine_order(a: &App, q: &str) -> Vec<String> {
    let index = lj_search::SearchIndex::build(crate::app::search::search_tracks(&a.lib));
    let none: std::collections::HashMap<String, lj_search::lyrics::LyricSearchDocument> =
        Default::default();
    let stats = Default::default();
    let found = lj_search::run_search(
        &index,
        &none,
        q,
        &lj_search::Search {
            stats: Some(&stats),
            now_ms: a.clock.now_ms(),
            ..Default::default()
        },
    )
    .expect("not cancelled");
    found
        .tracks
        .iter()
        .map(|&p| index.songs()[p].title.clone().unwrap_or_default())
        .collect()
}

fn jobs(a: &App) -> Vec<String> {
    a.searching.jobs.iter().map(|j| format!("{j:?}")).collect()
}

fn take_job(a: &mut App, prefix: &str) -> Job {
    let at = a
        .searching
        .jobs
        .iter()
        .position(|j| format!("{j:?}").starts_with(prefix))
        .unwrap_or_else(|| panic!("no {prefix} job in {:?}", jobs(a)));
    a.searching.jobs.remove(at)
}

/// Search by meaning that records each question and answers `answer`.
fn recorder(answer: Vec<ScoredTrack>) -> (Arc<Mutex<Vec<String>>>, crate::app::search::Meaning) {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let log = asked.clone();
    let meaning: crate::app::search::Meaning = Arc::new(move |q: &str, n: usize| {
        assert_eq!(n, lj_search::meaning::SEMANTIC_CANDIDATE_LIMIT);
        log.lock().unwrap().push(q.to_string());
        answer.clone()
    });
    (asked, meaning)
}

/// Every text the window shows.
struct Texts(Vec<String>);

impl Operation for Texts {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }

    fn text(&mut self, _id: Option<&iced::advanced::widget::Id>, _b: Rectangle, text: &str) {
        self.0.push(text.to_string());
    }
}

fn texts(app: &App) -> Vec<String> {
    iced::advanced::graphics::text::font_system()
        .write()
        .expect("font system")
        .load_font(std::borrow::Cow::Borrowed(crate::ROBOTO));
    let r = iced::futures::executor::block_on(<iced::Renderer as Headless>::new(
        crate::theme::REGULAR,
        Pixels(14.0),
        Some("tiny-skia"),
    ))
    .expect("the software renderer");
    let mut root = app.view();
    let mut tree = Tree::new(&root);
    let node = root
        .as_widget_mut()
        .layout(&mut tree, &r, &Limits::new(Size::ZERO, app.size));
    let mut found = Texts(Vec::new());
    root.as_widget_mut()
        .operate(&mut tree, Layout::new(&node), &r, &mut found);
    found.0
}

#[test]
fn typing_shows_the_engines_ranked_results_at_once() {
    let root = scratch("ranked");
    let mut a = window(&root);
    typed(&mut a, "teen");
    assert_eq!(a.page, Page::Search);
    a.search_run_all();
    let want = engine_order(&a, "teen");
    assert_eq!(shown(&a), want);
    // The title that begins with the query leads the one where a word does.
    assert_eq!(want[..2], ["Teenage Dream", "Smells Like Teen Spirit"]);
    // A typo still finds it, as the phone's typo tier does; the substring tier finds the inside
    // of a word.
    typed(&mut a, "wonderwal");
    a.search_run_all();
    assert_eq!(shown(&a), engine_order(&a, "wonderwal"));
    assert_eq!(shown(&a)[0], "Wonderwall");
    typed(&mut a, "кино");
    a.search_run_all();
    assert_eq!(shown(&a), engine_order(&a, "кино"));
    assert_eq!(shown(&a)[0], "Группа крови");
    // The page shows the count over the rows.
    a.size = Size::new(1280.0, 900.0);
    let words = texts(&a);
    assert!(
        words.iter().any(|t| t == &crate::strings::search_count(1)),
        "{words:?}"
    );
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_year_or_a_decade_filters_as_on_the_phone() {
    let root = scratch("years");
    let mut a = window(&root);
    typed(&mut a, "1985");
    a.search_run_all();
    let mut got = shown(&a);
    got.sort();
    assert_eq!(
        got,
        [
            "Everybody Wants to Rule the World",
            "Running Up That Hill",
            "Take On Me"
        ]
    );
    typed(&mut a, "80s");
    a.search_run_all();
    let mut got = shown(&a);
    got.sort();
    assert_eq!(
        got,
        [
            "Everybody Wants to Rule the World",
            "Running Up That Hill",
            "Take On Me",
            "Группа крови"
        ]
    );
    assert_eq!(shown(&a), engine_order(&a, "80s"));
    // The rest of the query kept to the years.
    typed(&mut a, "spirit 1991");
    a.search_run_all();
    assert_eq!(shown(&a), ["Smells Like Teen Spirit"]);
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_listen_recorded_while_the_page_is_open_reorders_by_listening_at_once() {
    let root = scratch("listens");
    let mut a = window(&root);
    typed(&mut a, "1985");
    a.search_run_all();
    let before = shown(&a);
    // The last of the three, listened to now and again: it leads the years' songs after.
    let last = before.last().expect("three songs").clone();
    let song = (0..a.lib.core.len())
        .find(|&i| a.lib.title(i) == last)
        .expect("the song");
    let id = a.lib.core[song].id.0.clone();
    let history = a.deps.player.shared_history().expect("the player's log");
    let now = a.clock.now_ms();
    for n in 0..3 {
        history
            .record(lj_history::ListenEvent::new(
                id.as_str(),
                now - 60_000 * (n + 1),
                180_000,
                Some(200_000),
                true,
                false,
            ))
            .expect("recorded");
    }
    // The log's own word (`ListeningHistory::watch`), as boot wires it.
    let _ = a.update(Message::HistoryChanged);
    assert_eq!(
        a.search_run_all().first().map(String::as_str),
        Some("Stats")
    );
    assert_eq!(shown(&a)[0], last);
    // Away from the page nothing is read; back on it, the statistics are read again.
    let _ = a.update(Message::Go(Page::Tracks));
    a.search_run_all();
    let _ = a.update(Message::HistoryChanged);
    assert!(a.searching.jobs.is_empty(), "{:?}", jobs(&a));
    let _ = a.update(Message::Go(Page::Search));
    assert!(jobs(&a).iter().any(|j| j == "Stats"), "{:?}", jobs(&a));
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn the_marks_are_where_the_query_matched_in_each_row() {
    let root = scratch("marks");
    let mut a = window(&root);
    typed(&mut a, "cafe");
    a.search_run_all();
    assert_eq!(shown(&a), ["Café de Flore"]);
    assert_eq!(a.searching.result_query, "cafe");
    let title = a.lib.title(a.searching.songs[0]);
    let parts = crate::app::search::marked_parts(title, &a.searching.result_query);
    let marked: Vec<&str> = parts
        .iter()
        .filter(|(_, m)| *m)
        .map(|(r, _)| &title[r.clone()])
        .collect();
    assert_eq!(marked, ["Café"]);
    // The artist line is marked too, where the query is in it.
    typed(&mut a, "kino");
    a.search_run_all();
    let song = a.searching.songs[0];
    let artist = a.lib.artist(song);
    let parts = crate::app::search::marked_parts(artist, "kino");
    assert_eq!(parts.len(), 1);
    assert_eq!(&artist[parts[0].0.clone()], "Кино");
    // The row draws: the title's parts are laid out as one line.
    a.size = Size::new(1280.0, 900.0);
    let _ = texts(&a);
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn an_answer_for_an_older_query_is_dropped() {
    let root = scratch("stale");
    let mut a = window(&root);
    a.settings.smart_enabled = false;
    typed(&mut a, "wonder");
    let older = take_job(&mut a, "Find");
    typed(&mut a, "zomb");
    let newer = take_job(&mut a, "Find");
    a.search_run(newer);
    assert_eq!(shown(&a), ["Zombie"]);
    // The older search comes back late (as if it had not seen its cancellation).
    Searching::uncancel(&older);
    a.search_run(older);
    assert_eq!(shown(&a), ["Zombie"]);
    assert_eq!(a.searching.result_query, "zomb");
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

/// The field was emptied while the answer was on its way: no unseen songs for Enter to play.
#[test]
fn an_answer_that_comes_after_the_field_was_emptied_is_dropped() {
    let root = scratch("emptied");
    let mut a = window(&root);
    a.settings.smart_enabled = false;
    typed(&mut a, "wonder");
    let late = take_job(&mut a, "Find");
    typed(&mut a, "");
    Searching::uncancel(&late);
    a.search_run(late);
    assert!(a.searching.songs.is_empty() && a.searching.result_query.is_empty());
    assert_eq!(a.list.sections.count(), 0);
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

/// The songs of the last answer stay while a newer search runs: one played then was found by
/// that answer's words.
#[test]
fn a_song_played_while_a_newer_search_runs_comes_from_the_answer_shown() {
    let root = scratch("answered");
    let mut a = window(&root);
    a.settings.smart_enabled = false;
    a.settings.remember_searches = true;
    typed(&mut a, "wonder");
    a.search_run_all();
    typed(&mut a, "zomb");
    assert_eq!(shown(&a), ["Wonderwall"]);
    let _ = a.update(Message::Row(crate::app::RowEvent::Double(0)));
    assert_eq!(a.playing_from(), "wonder");
    assert_eq!(a.x.stores.recent_list, ["wonder"]);
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn meaning_counts_only_for_the_query_it_was_asked_for() {
    let root = scratch("meaning");
    let mut a = window(&root);
    a.settings.smart_enabled = true;
    let wonderwall = a.lib.core[6].id.0.clone();
    let (asked, meaning) = recorder(vec![ScoredTrack {
        id: wonderwall,
        score: 0.9,
    }]);
    a.searching.set_meaning(meaning);

    // A query of one character is not asked about.
    typed(&mut a, "d");
    assert!(
        !jobs(&a).iter().any(|j| j.starts_with("Quiet")),
        "{:?}",
        jobs(&a)
    );
    a.search_run_all();

    // The text answer shows before the pause is over.
    typed(&mut a, "dreamy");
    let quiet = take_job(&mut a, "Quiet");
    let find = take_job(&mut a, "Find");
    a.search_run(find);
    assert_eq!(a.searching.result_query, "dreamy");
    assert!(asked.lock().unwrap().is_empty(), "asked before the pause");
    // The pause ends: SMART is asked; the typing goes on before it answers.
    a.search_run(quiet);
    let ask = take_job(&mut a, "Meaning");
    typed(&mut a, "dreamy synth");
    a.search_run(ask);
    assert_eq!(*asked.lock().unwrap(), ["dreamy"]);
    assert!(!a.searching.semantic_for("dreamy"));
    assert!(!a.searching.semantic_for("dreamy synth"));

    // A pause after the last keystroke: its answer is taken, and the search runs again with it.
    a.search_run_all();
    assert_eq!(*asked.lock().unwrap(), ["dreamy", "dreamy synth"]);
    assert!(a.searching.semantic_for("dreamy synth"));

    // A pause that belongs to an older keystroke asks nothing.
    typed(&mut a, "dreamy synths");
    let older_pause = take_job(&mut a, "Quiet");
    typed(&mut a, "dreamy synthsx");
    a.search_run(older_pause);
    assert!(
        !jobs(&a).iter().any(|j| j.starts_with("Meaning")),
        "{:?}",
        jobs(&a)
    );
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn with_smart_off_no_meaning_is_asked_and_nothing_waits_for_it() {
    let root = scratch("smart-off");
    let mut a = window(&root);
    a.settings.smart_enabled = false;
    let (asked, meaning) = recorder(Vec::new());
    a.searching.set_meaning(meaning);
    typed(&mut a, "rock music");
    let ran = a.search_run_all();
    assert!(
        !ran.iter()
            .any(|j| j.starts_with("Quiet") || j.starts_with("Meaning")),
        "{ran:?}"
    );
    assert!(asked.lock().unwrap().is_empty());
    assert_eq!(shown(&a), engine_order(&a, "rock music"));
    assert!(!a.searching.progress);
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn nothing_is_scheduled_while_the_field_is_empty() {
    let root = scratch("rest");
    let mut a = window(&root);
    // At rest after start-up: messages schedule nothing.
    for _ in 0..3 {
        let _ = a.update(Message::Nothing);
    }
    assert!(a.searching.jobs.is_empty(), "{:?}", jobs(&a));
    // A query, then the field emptied: nothing more is scheduled.
    typed(&mut a, "zo");
    a.search_run_all();
    typed(&mut a, "");
    assert!(a.searching.jobs.is_empty(), "{:?}", jobs(&a));
    assert!(a.searching.songs.is_empty() && !a.searching.progress);
    for _ in 0..3 {
        let _ = a.update(Message::Nothing);
    }
    typed(&mut a, "   ");
    assert!(a.searching.jobs.is_empty(), "{:?}", jobs(&a));
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn the_progress_line_shows_only_once_a_search_has_lasted() {
    let root = scratch("progress");
    let mut a = window(&root);
    a.settings.smart_enabled = false;
    // The page's own loads (lyrics among them) done first.
    typed(&mut a, "x");
    a.search_run_all();
    typed(&mut a, "spirit");
    assert!(!a.searching.progress);
    let slow = take_job(&mut a, "Slow");
    let find = take_job(&mut a, "Find");
    // The delay ends with the search still running.
    a.search_run(slow);
    assert!(a.searching.progress);
    a.search_run(find);
    assert!(!a.searching.progress);
    // A search that answers first: its delay shows nothing.
    typed(&mut a, "spiri");
    let slow = take_job(&mut a, "Slow");
    let find = take_job(&mut a, "Find");
    a.search_run(find);
    a.search_run(slow);
    assert!(!a.searching.progress);
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_library_that_reads_the_same_keeps_its_index() {
    let root = scratch("same-library");
    let mut a = window(&root);
    typed(&mut a, "zombie");
    a.search_run_all();
    let before = shown(&a);
    let lib = Lib::build(Arc::from(tracks(&root.join("music"))));
    let _ = a.update(Message::LibraryReady(a.scan_generation, Arc::new(lib)));
    let ran = a.search_run_all();
    assert_eq!(ran.iter().filter(|j| j.starts_with("Index")).count(), 1);
    assert!(!ran.iter().any(|j| j.starts_with("Find")), "{ran:?}");
    assert_eq!(shown(&a), before);
    // A library with another track: the index is built again and the answer follows it.
    let mut more = tracks(&root.join("music"));
    more.push(track(
        99,
        "Zombie Nation",
        "Kernkraft 400",
        "Zombie Nation",
        1999,
        &root,
    ));
    let _ = a.update(Message::LibraryReady(
        a.scan_generation,
        Arc::new(Lib::build(Arc::from(more))),
    ));
    a.search_run_all();
    let mut got = shown(&a);
    got.sort();
    assert_eq!(got, ["Zombie", "Zombie Nation"]);
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn songs_are_found_by_the_words_of_their_lyrics() {
    let root = scratch("lyrics");
    let music = root.join("music");
    std::fs::create_dir_all(&music).expect("music folder");
    // Wonderwall's file (no audio in it) and a .lrc beside it.
    let library = tracks(&music);
    let wonderwall = &library[6];
    std::fs::write(&wonderwall.path, b"not audio").expect("file");
    std::fs::write(
        wonderwall.path.with_extension("lrc"),
        "[00:01.00]Today is gonna be the day\n[00:05.00]Silver rain on the window\n",
    )
    .expect("lyrics");
    let mut a = window(&root);
    typed(&mut a, "silver rain");
    a.search_run_all();
    assert_eq!(shown(&a), ["Wonderwall"]);
    let song = a.searching.songs[0];
    let snippet = a.searching.snippets.get(&song).expect("an excerpt");
    assert!(snippet.contains("Silver rain"), "{snippet}");
    // The row has the lyric line: taller than the others.
    let offsets = a.item_offsets();
    assert_eq!(offsets.total(), crate::app::search::row_height(true));
    // The index is kept in the cache folder: a new window answers from it.
    assert!(root
        .join("cache")
        .join(crate::app::search::LYRICS_INDEX_FILE)
        .is_file());
    drop(a);
    let mut b = window(&root);
    typed(&mut b, "silver rain");
    b.search_run_all();
    assert_eq!(shown(&b), ["Wonderwall"]);
    drop(b);
    let _ = std::fs::remove_dir_all(&root);
}

/// "No matches" is said of a library that was searched, not of one still being read.
/// An edited file is often as large as it was (tags have room to spare).
#[test]
fn lyrics_are_read_again_after_an_edit_that_leaves_the_size() {
    let identity = |mtime_ms: i64| {
        let mut song = track(1, "Song", "Artist", "Album", 1999, Path::new("music"));
        song.mtime_ms = mtime_ms;
        let (songs, _) = crate::app::search::lyrics_songs(&Lib::build(vec![song].into()));
        songs[0].identity.clone()
    };
    assert_eq!(identity(1_000), identity(1_000));
    assert_ne!(identity(1_000), identity(2_000));
}

#[test]
fn a_library_not_read_yet_is_not_said_to_have_no_match() {
    let root = scratch("not-read");
    let (mut a, _) = App::boot(deps(&root));
    a.size = Size::new(1280.0, 900.0);
    a.settings.smart_enabled = false;
    a.scanning = Some(Default::default());
    typed(&mut a, "zombie");
    a.search_run_all();
    let reading = crate::strings::reading_library();
    let none = crate::strings::search_none("zombie");
    let says = |a: &App, words: &str| texts(a).iter().any(|t| t == words);
    assert!(says(&a, reading) && !says(&a, &none));

    // The songs are there, their index is not yet.
    let lib = Arc::new(Lib::build(Arc::from(tracks(&root.join("music")))));
    let _ = a.update(Message::LibraryReady(a.scan_generation, lib));
    assert!(!says(&a, reading) && !says(&a, &none));
    a.search_run_all();
    assert_eq!(shown(&a), ["Zombie"]);
    typed(&mut a, "qqqqqq");
    a.search_run_all();
    assert!(says(&a, &crate::strings::search_none("qqqqqq")));
    drop(a);

    // A library that is empty, with no scan under way, has no match.
    let (mut a, _) = App::boot(deps(&root));
    a.size = Size::new(1280.0, 900.0);
    typed(&mut a, "zombie");
    a.search_run_all();
    assert!(says(&a, &none));
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

/// A query asked before the analysis had the library's vectors is asked once more when it ends.
#[test]
fn an_open_search_asks_by_meaning_again_once_the_analysis_ends() {
    use crate::app::extra::X;
    use lj_app_analysis::State;
    let root = scratch("meaning-again");
    let mut a = window(&root);
    a.settings.smart_enabled = true;
    // What is analysed so far, and how often it was asked for.
    let known = Arc::new(Mutex::new((Vec::<ScoredTrack>::new(), 0)));
    let asked = known.clone();
    a.searching.set_meaning(Arc::new(move |_: &str, _: usize| {
        let mut k = asked.lock().unwrap();
        k.1 += 1;
        // The far rows the best ones are measured against.
        let far = (0..lj_search::gate::BG_HI).map(|n| ScoredTrack {
            id: format!("far {n}"),
            score: 0.0,
        });
        k.0.iter().cloned().chain(far).collect()
    }));
    let times = || known.lock().unwrap().1;
    let learn = |a: &App, song: usize| {
        known.lock().unwrap().0.push(ScoredTrack {
            id: a.lib.core[song].id.0.clone(),
            score: 0.9,
        });
    };
    let tell = |a: &mut App, state: State, done: usize| {
        let mut status = a.x.analysis.clone();
        (status.state, status.done) = (state, done);
        let _ = a.update(Message::X(X::Analysis(Box::new(status))));
    };

    tell(&mut a, State::Running, 0);
    learn(&a, 6);
    typed(&mut a, "dreamy");
    a.search_run_all();
    assert_eq!(times(), 1);
    assert!(a.searching.semantic_for("dreamy"));
    let before = shown(&a);
    let has = |a: &App, title: &str| shown(a).iter().any(|t| t == title);
    assert!(has(&a, "Wonderwall") && !has(&a, "Zombie"), "{before:?}");
    // Not for each step of the analysis.
    learn(&a, 7);
    for done in 1..4 {
        tell(&mut a, State::Running, done);
    }
    tell(&mut a, State::Finishing, 4);
    assert!(a.searching.jobs.is_empty(), "{:?}", jobs(&a));

    tell(&mut a, State::Done, 4);
    assert_eq!(jobs(&a).len(), 1, "{:?}", jobs(&a));
    assert!(a.searching.semantic_for("dreamy"), "the answer stays");
    assert_eq!(shown(&a), before);
    a.search_run_all();
    assert_eq!(times(), 2);
    assert!(has(&a, "Zombie"), "{:?}", shown(&a));
    tell(&mut a, State::Done, 5);
    assert!(a.searching.jobs.is_empty(), "{:?}", jobs(&a));

    // Ended before the typing paused: the pause asks, and that is enough.
    tell(&mut a, State::Running, 0);
    typed(&mut a, "dreamy synth");
    tell(&mut a, State::Done, 5);
    a.search_run_all();
    assert_eq!(times(), 3);

    // With another page open nothing is asked.
    tell(&mut a, State::Running, 0);
    let _ = a.update(Message::Go(Page::Tracks));
    a.search_run_all();
    tell(&mut a, State::Done, 5);
    assert!(a.searching.jobs.is_empty(), "{:?}", jobs(&a));
    assert_eq!(times(), 3);
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

/// Enter in the search field, pressed and let go.
fn enter(a: &mut App) {
    let _ = a.update(Message::SearchSubmit);
    let _ = a.update(Message::EnterReleased);
}

/// The rows selected, by their songs.
fn chosen(a: &App) -> Vec<String> {
    let shown = shown(a);
    a.list.sel.rows().map(|n| shown[n].clone()).collect()
}

/// The song the player was last told to start, once it has been.
fn started(a: &App) -> Option<String> {
    let until = std::time::Instant::now() + crate::test_wait::SLOW_MACHINE;
    loop {
        let s = a.deps.player.state();
        if !s.queue.is_empty() {
            let at = usize::try_from(s.queue_index).ok()?;
            return s.queue.get(at)?.title.clone();
        }
        assert!(std::time::Instant::now() < until, "nothing was started");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

#[test]
fn enter_in_the_field_chooses_the_first_result_and_then_plays_the_chosen_one() {
    use crate::app::keys::Action;
    use crate::ui::selection::Step;
    let root = scratch("enter");
    let mut a = window(&root);
    a.settings.smart_enabled = false;
    typed(&mut a, "teen");
    a.search_run_all();
    let found = shown(&a);
    assert!(found.len() > 1);
    // A minute of silence each: a song that cannot be read gives way to the next one.
    let frame: Vec<u8> = [&[0xFF, 0xFB, 0x90, 0x64][..], &[0; 413]].concat();
    std::fs::create_dir_all(root.join("music")).unwrap();
    for &i in a.page_songs().iter() {
        std::fs::write(&a.lib.core[i].path, frame.repeat(60 * 44_100 / 1152)).unwrap();
    }
    // Held, the key only chooses.
    let _ = a.update(Message::SearchSubmit);
    let _ = a.update(Message::SearchSubmit);
    assert_eq!(chosen(&a), found[..1]);
    assert!(a.ps.source.is_none(), "nothing plays yet");
    let _ = a.update(Message::EnterReleased);
    let _ = a.update(Message::MenuAction(Action::Move(Step::Down, false)));
    enter(&mut a);
    assert_eq!(chosen(&a), found[1..2], "the choice stays");
    assert_eq!(a.playing_from(), "teen");
    assert_eq!(started(&a).as_ref(), Some(&found[1]));
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn enter_in_the_field_plays_no_song_chosen_before_the_words_changed() {
    let root = scratch("enter-stale");
    let mut a = window(&root);
    a.settings.smart_enabled = false;
    // Chosen on Tracks, and found by the words typed next.
    let _ = a.update(Message::Go(Page::Tracks));
    let on_tracks = shown(&a);
    let row = on_tracks
        .iter()
        .position(|t| t == "Smells Like Teen Spirit")
        .unwrap();
    let press = |a: &mut App, n: usize| {
        let mods = crate::ui::selection::Mods::default();
        let _ = a.update(Message::Row(crate::app::RowEvent::Press(n, mods)));
    };
    press(&mut a, row);
    typed(&mut a, "tee");
    a.search_run_all();
    assert!(shown(&a).iter().any(|t| t == "Smells Like Teen Spirit"));
    assert!(a.list.sel.is_empty() && a.list.sel.cursor().is_none());
    // Chosen among the results of other words.
    let last = shown(&a).len() - 1;
    press(&mut a, last);
    typed(&mut a, "teen");
    a.search_run_all();
    assert!(a.list.sel.is_empty());
    enter(&mut a);
    assert_eq!(chosen(&a), shown(&a)[..1]);
    assert!(a.ps.source.is_none(), "nothing was played");

    // Enter before the answer to the newest words: the first of that answer is chosen.
    typed(&mut a, "spirit");
    a.search_run_all();
    let first = shown(&a)[0].clone();
    typed(&mut a, "teen");
    enter(&mut a);
    assert_eq!(chosen(&a), [first]);
    a.search_run_all();
    assert_eq!(chosen(&a), shown(&a)[..1]);
    assert!(a.ps.source.is_none());
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}
