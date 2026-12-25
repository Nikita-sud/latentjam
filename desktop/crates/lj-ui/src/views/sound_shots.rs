// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Settings → Sound's two switches of the phone (EqualizerSettings.kt), clicked in the real
//! window: "Volume normalization" and "Smart crossfade", the second waiting for the crossfade
//! slider. The window plays into nothing (no sound device is opened), over an empty data folder,
//! at the pinned clock.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use iced::advanced::layout::{Layout, Limits};
use iced::advanced::renderer::Headless;
use iced::advanced::widget::{Operation, Tree};
use iced::advanced::{clipboard, Shell};
use iced::{mouse, Pixels, Point, Rectangle, Size};
use lj_core::{AppDirs, Track, TrackId};
use lj_player::{Player, PlayerConfig, PlayerCore};

use crate::app::extra::{Section, X};
use crate::app::library::Lib;
use crate::app::{App, Message, Page};
use crate::Deps;

pub(super) fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("lj-sound-shots-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    crate::test_wait::gone_after_test(&dir);
    std::fs::create_dir_all(dir.join("data")).expect("data folder");
    std::fs::create_dir_all(dir.join("cache")).expect("cache folder");
    dir
}

/// The program's parts as `main` joins them, over a silent output and no analysis models.
pub(super) fn deps(root: &Path) -> Deps {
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

/// More tracks than For You leaves out as queued next, so no page runs short of them.
pub(super) fn tracks() -> Vec<Track> {
    let count = lj_foryou::inputs::FOR_YOU_QUEUED_EXCLUSION + 8;
    (0..count)
        .map(|i| Track {
            id: TrackId(format!("s{i:02}")),
            path: PathBuf::from(format!("/music/s{i:02}.flac")),
            title: format!("Sound check {}", i + 1),
            artists: vec![format!("Artist {}", i % 5)],
            credit: None,
            album: Some(format!("Album {}", i / 4 + 1)),
            album_artist: None,
            track_number: Some(i as u32 % 4 + 1),
            disc_number: None,
            year: Some(2021),
            original_year: None,
            genre: None,
            duration_ms: 200_000,
            file_size: 1,
            mtime_ms: 0,
            added_ms: 0,
        })
        .collect()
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

pub(super) fn renderer() -> iced::Renderer {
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

/// The window's texts as laid out now.
pub(super) fn texts(r: &iced::Renderer, app: &App) -> Vec<(String, Rectangle)> {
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

/// The messages a click at `at` gives (a press and a release of the left button).
pub(super) fn click(r: &iced::Renderer, app: &App, at: Point) -> Vec<Message> {
    let events = [
        mouse::Event::CursorMoved { position: at },
        mouse::Event::ButtonPressed(mouse::Button::Left),
        mouse::Event::ButtonReleased(mouse::Button::Left),
    ];
    hear(r, app, &events.map(|e| (e, at)))
}

/// What the window as it is says to these events, the pointer at the place given with each.
pub(super) fn hear(
    r: &iced::Renderer,
    app: &App,
    events: &[(mouse::Event, Point)],
) -> Vec<Message> {
    let events = events.iter().map(|(e, at)| (iced::Event::Mouse(*e), *at));
    hear_any(r, app, events)
}

/// [`hear`] of events of any kind.
pub(super) fn hear_any(
    r: &iced::Renderer,
    app: &App,
    events: impl IntoIterator<Item = (iced::Event, Point)>,
) -> Vec<Message> {
    let mut root = app.view();
    let mut tree = Tree::new(&root);
    let node = root
        .as_widget_mut()
        .layout(&mut tree, r, &Limits::new(Size::ZERO, app.size));
    let viewport = Rectangle::with_size(app.size);
    let mut messages = Vec::new();
    for (event, at) in events {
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

/// Where the setting titled `title` (its subtitle `sub` under it) lies: the row's middle, and the
/// right end of the page's column.
fn row_of(r: &iced::Renderer, app: &App, title: &str, sub: &str) -> (f32, f32, f32) {
    let shown = texts(r, app);
    let find = |words: &str| {
        shown
            .iter()
            .find(|(t, _)| t == words)
            .map(|(_, b)| *b)
            .unwrap_or_else(|| panic!("{words:?} is not on the page: {shown:?}"))
    };
    let (t, s) = (find(title), find(sub));
    ((t.y + s.y + s.height) / 2.0, t.x, app.size.width)
}

/// Clicks along the setting's row from the right, where its switch is, and answers the first
/// messages a click there gives (none when the switch takes no click).
pub(super) fn press_switch(r: &iced::Renderer, app: &App, title: &str, sub: &str) -> Vec<Message> {
    let (y, left, right) = row_of(r, app, title, sub);
    let mut x = right - 2.0;
    while x > left {
        let messages = click(r, app, Point::new(x, y));
        if !messages.is_empty() {
            return messages;
        }
        x -= 4.0;
    }
    Vec::new()
}

pub(super) fn wait_for_player(
    app: &App,
    what: &str,
    done: impl Fn(&lj_player::PlayerState) -> bool,
) {
    crate::test_wait::wait_until(
        &format!("the player taking {what}"),
        crate::test_wait::SLOW_MACHINE,
        || done(&app.deps.player.state()),
    );
}

/// (d) Both switches are in Settings → Sound and toggle; smart crossfade waits for the slider.
#[test]
fn the_sound_section_has_normalization_and_smart_crossfade_switches_that_toggle() {
    let root = scratch("switches");
    let r = renderer();
    let (mut a, _) = App::boot(deps(&root));
    a.set_clock(super::smart_shots::stand_clock());
    let lib = Lib::build(Arc::from(tracks()));
    let _ = a.update(Message::LibraryReady(a.scan_generation, Arc::new(lib)));
    // Tall enough that the whole section shows without scrolling.
    a.size = Size::new(1280.0, 2400.0);
    let _ = a.update(Message::Go(Page::Settings));
    let _ = a.update(Message::X(X::Section(Section::Sound)));
    use crate::strings as s;

    // Both off, as on the phone.
    assert!(!a.ps.normalize_volume && !a.ps.adaptive_crossfade);

    // Volume normalization: on, then off again.
    for on in [true, false] {
        let messages = press_switch(&r, &a, s::normalize_volume(), s::normalize_volume_note());
        assert!(
            matches!(messages.as_slice(), [Message::X(X::NormalizeVolume(v))] if *v == on),
            "{messages:?}"
        );
        for m in messages {
            let _ = a.update(m);
        }
        assert_eq!(a.ps.normalize_volume, on);
        wait_for_player(&a, "normalization", |p| p.normalize_volume == on);
        // On, the switch says what it does to the playing track: nothing plays yet.
        let waiting = texts(&r, &a)
            .iter()
            .any(|(t, _)| t == s::normalization_waiting());
        assert_eq!(waiting, on);
    }

    // Smart crossfade with the slider at 0: the switch takes no click.
    assert_eq!(a.ps.crossfade_seconds, 0);
    assert!(
        press_switch(
            &r,
            &a,
            s::adaptive_crossfade(),
            s::adaptive_crossfade_note()
        )
        .is_empty(),
        "smart crossfade waits for the slider"
    );
    // With a crossfade it toggles.
    let _ = a.update(Message::X(X::Crossfade(6)));
    for on in [true, false] {
        let messages = press_switch(
            &r,
            &a,
            s::adaptive_crossfade(),
            s::adaptive_crossfade_note(),
        );
        assert!(
            matches!(messages.as_slice(), [Message::X(X::AdaptiveCrossfade(v))] if *v == on),
            "{messages:?}"
        );
        for m in messages {
            let _ = a.update(m);
        }
        assert_eq!(a.ps.adaptive_crossfade, on);
        wait_for_player(&a, "smart crossfade", |p| p.adaptive_crossfade == on);
    }
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

/// Several songs that fail are told of in the plural, in one line: at once, or in place of the
/// line for the first of them; other lines of the snackbar stay.
#[test]
fn several_failed_songs_are_told_of_once_in_the_plural() {
    let root = scratch("failed-songs");
    let (mut a, _) = App::boot(deps(&root));
    let (one, more) = (
        crate::strings::file_cannot_play(),
        crate::strings::files_cannot_play(),
    );
    let mut state = lj_player::PlayerState::default();
    let mut fails = |a: &mut App, songs: usize| {
        state.last_error = Some(format!("Song {songs}: gone (test)"));
        state.file_failures += 1;
        state.failed_songs = songs;
        let _ = a.update(Message::Player(Box::new(state.clone())));
        let snack = a.x.snack.as_ref().expect("told");
        (snack.id, snack.text.clone())
    };
    // A whole queue at once.
    let (first, text) = fails(&mut a, 12);
    assert_eq!(text, more);
    // More while that is shown: the same snackbar.
    assert_eq!(fails(&mut a, 13), (first, more.to_string()));
    assert_eq!(fails(&mut a, 1), (first, more.to_string()));
    // One after another.
    a.x.snack = None;
    assert_eq!(fails(&mut a, 1).1, one);
    assert_eq!(fails(&mut a, 2).1, more);
    // One that is named, and why; the next single one takes its place.
    a.x.snack = None;
    let mut named = |a: &mut App, title: &str, unsupported: bool| {
        state.failed_file = Some(lj_player::FailedFile {
            title: title.into(),
            unsupported,
        });
        state.last_error = Some(format!("{title}: no (test)"));
        state.file_failures += 1;
        state.failed_songs = 1;
        let _ = a.update(Message::Player(Box::new(state.clone())));
        a.x.snack.as_ref().expect("told").text.clone()
    };
    let first = named(&mut a, "Blue", true);
    assert!(first.contains("Blue"), "{first}");
    let second = named(&mut a, "Green", false);
    assert!(
        second.contains("Green") && !second.contains("Blue"),
        "{second}"
    );
    assert_ne!(first.replace("Blue", ""), second.replace("Green", ""));
    state.failed_file = None;
    let mut fails = |a: &mut App, songs: usize| {
        state.last_error = Some(format!("Song {songs}: gone again (test)"));
        state.file_failures += 1;
        state.failed_songs = songs;
        let _ = a.update(Message::Player(Box::new(state.clone())));
        let snack = a.x.snack.as_ref().expect("told");
        (snack.id, snack.text.clone())
    };
    assert_eq!(fails(&mut a, 2).1, more);
    // Beside something else that is being said.
    a.x.snack = None;
    let _ = a.snack("Something else".into(), None);
    assert_eq!(fails(&mut a, 1).1, format!("Something else\n{one}"));
    assert_eq!(fails(&mut a, 2).1, format!("Something else\n{more}"));
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

/// The player's errors reach the listener in plain words, once each: the sound device's (none
/// could be opened, or the one in use went away) and a file's that would not play, never the
/// player's own technical text; the same error at every later state is not told again, nor a
/// device trouble whose detail changes, until it clears.
#[test]
fn a_player_error_is_told_once_in_plain_words() {
    let root = scratch("player-error");
    let (mut a, _) = App::boot(deps(&root));
    let device = crate::strings::sound_device_failed();
    let file = crate::strings::file_cannot_play();
    let mut state = lj_player::PlayerState::default();
    let failures = std::cell::Cell::new(0);
    let mut report = |a: &mut App, error: Option<String>| {
        state.last_error = error;
        state.file_failures = failures.get();
        state.position_ms += 1;
        let _ = a.update(Message::Player(Box::new(state.clone())));
        a.x.snack.take().map(|s| s.text)
    };
    assert_eq!(report(&mut a, None), None);
    let no_device = format!(
        "{}: no default output device (test)",
        lj_player::DEVICE_ERROR
    );
    let told = report(&mut a, Some(no_device.clone())).expect("told");
    assert!(told.contains(device), "{told}");
    assert!(!told.contains("no default output device"), "{told}");
    assert_eq!(report(&mut a, Some(no_device.clone())), None, "told again");
    let lost = format!(
        "{}: the device was unplugged (test)",
        lj_player::DEVICE_ERROR
    );
    assert_eq!(
        report(&mut a, Some(lost)),
        None,
        "told again for a new detail"
    );
    let broken = "Song 3: the stream ended inside a frame (test)".to_string();
    let told = report(&mut a, Some(broken.clone())).expect("told");
    assert!(told.contains(file) && !told.contains("frame"), "{told}");
    assert_eq!(report(&mut a, Some(broken)), None);
    let other = "Song 4: no decoder for this file (test)".to_string();
    assert!(report(&mut a, Some(other)).is_some_and(|t| t.contains(file)));
    // The queue went round by itself and the same file failed anew: told again, once.
    failures.set(failures.get() + 1);
    let again = Some("Song 4: no decoder for this file (test)".to_string());
    assert!(report(&mut a, again.clone()).is_some_and(|t| t.contains(file)));
    assert_eq!(report(&mut a, again), None);
    // Cleared (a track started), then the device fails again: told again.
    assert_eq!(report(&mut a, None), None);
    assert!(report(&mut a, Some(no_device)).is_some_and(|t| t.contains(device)));
}

/// The narrow big player says what comes next, and that line opens the queue; beside the queue
/// it is not there.
#[test]
fn the_narrow_big_player_names_the_next_song_and_opens_the_queue() {
    use crate::app::extra::X;
    use lj_player::{RepeatMode, ShuffleMode, TrackDescriptor};
    let root = scratch("next-up");
    let r = renderer();
    let (mut a, _) = App::boot(deps(&root));
    a.size = Size::new(620.0, 800.0);
    let queue: Vec<TrackDescriptor> = tracks().iter().take(2).map(Into::into).collect();
    a.ps.track = Some(queue[0].clone());
    a.ps.queue = Arc::from(queue);
    a.ps.queue_index = 0;
    a.big = true;
    let line = Point::new(300.0, 800.0 - 24.0 - 18.0);
    let opens = |a: &App| matches!(click(&r, a, line).as_slice(), [Message::X(X::OpenQueue)]);
    assert!(opens(&a));
    super::smart_shots::draw(&mut renderer(), &a, "next-up");
    // The end of the queue: nothing, one round again, or SMART's word still to come.
    a.ps.queue_index = 1;
    assert!(!opens(&a));
    a.ps.repeat = RepeatMode::All;
    assert!(opens(&a));
    a.ps.shuffle_mode = ShuffleMode::Smart;
    assert!(!opens(&a));
    let _ = a.update(Message::X(X::OpenQueue));
    assert!(!a.big && a.panel == Some(crate::app::Panel::Queue));
    a.panel = None;
    a.big = true;
    a.ps.queue_index = 0;
    a.size = Size::new(1280.0, 800.0);
    assert!(!opens(&a));
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}
