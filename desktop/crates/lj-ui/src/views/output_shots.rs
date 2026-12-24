// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Settings → Sound's choice of sound device, clicked in the real window: the list (the test's
//! own devices, never this computer's), a pick reaching the player, the note when the chosen
//! device is not there, the Refresh button where the system does not watch the devices, and the
//! output level going to the output that plays. The player plays into nothing through an output
//! that chooses among the test's devices; the window runs at the pinned clock.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use iced::advanced::layout::{Layout, Limits};
use iced::advanced::renderer::Headless;
use iced::advanced::widget::{Operation, Tree};
use iced::advanced::{clipboard, Shell};
use iced::{mouse, Pixels, Rectangle, Size};
use lj_audio::{OutputChoice, OutputDevice, OutputDeviceId, OutputKind, OutputSelection};
use lj_core::{AppDirs, AudioOutput, OutputEvent, PcmFormat, RenderCallback, Track, TrackId};
use lj_player::{Command, Player, PlayerConfig, PlayerCore, TrackDescriptor};

use crate::app::extra::{Section, X};
use crate::app::library::Lib;
use crate::app::outputs::{Out, Source};
use crate::app::{App, Message, Page};
use crate::strings as s;
use crate::Deps;

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("lj-output-shots-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    crate::test_wait::gone_after_test(&dir);
    std::fs::create_dir_all(dir.join("data")).expect("data folder");
    std::fs::create_dir_all(dir.join("cache")).expect("cache folder");
    dir
}

fn device(id: &str, name: &str, kind: OutputKind, is_default: bool) -> OutputDevice {
    OutputDevice {
        id: OutputDeviceId::parse(id).unwrap(),
        name: name.into(),
        kind,
        is_default,
    }
}

fn speakers() -> OutputDevice {
    device(
        "coreaudio:BuiltInSpeakerDevice",
        "MacBook Pro Speakers",
        OutputKind::Speaker,
        true,
    )
}

fn dac() -> OutputDevice {
    device("coreaudio:DAC-1", "DacMagic", OutputKind::Usb, false)
}

/// The silent output, opened where the selection says among the devices the test connects, as
/// the sound device's output opens one; asked to open again when the choice changes.
struct Room {
    inner: lj_audio::NullOutput,
    selection: OutputSelection,
    connected: Arc<Mutex<Vec<OutputDevice>>>,
    opened: bool,
}

impl AudioOutput for Room {
    fn open(&mut self, preferred: PcmFormat) -> lj_core::Result<PcmFormat> {
        let format = self.inner.open(preferred)?;
        let devices = self.connected.lock().unwrap().clone();
        let default = devices.iter().find(|d| d.is_default).cloned();
        self.selection
            .open_with(|id| devices.iter().find(|d| &d.id == id).cloned(), default);
        self.opened = true;
        Ok(format)
    }
    fn start(&mut self, render: RenderCallback) -> lj_core::Result<()> {
        self.inner.start(render)
    }
    fn set_paused(&mut self, paused: bool) {
        self.inner.set_paused(paused)
    }
    fn stop(&mut self) {
        self.inner.stop()
    }
    fn poll_event(&mut self) -> Option<OutputEvent> {
        if let Some(e) = self.inner.poll_event() {
            return Some(e);
        }
        (self.opened && self.selection.take_choice_change()).then_some(OutputEvent::Reopen)
    }
    fn device_format(&mut self, preferred: PcmFormat) -> lj_core::Result<PcmFormat> {
        self.inner.device_format(preferred)
    }
}

/// The program's parts as `main` joins them, the player's devices being `connected`.
fn deps(root: &Path, connected: Arc<Mutex<Vec<OutputDevice>>>) -> Deps {
    let dirs = AppDirs {
        data: root.join("data"),
        cache: root.join("cache"),
    };
    let selection = OutputSelection::default();
    let mut core = PlayerCore::new(
        PlayerConfig {
            data_dir: Some(dirs.data.clone()),
            ..PlayerConfig::default()
        },
        Arc::new(lj_audio::AppDecoders),
        Box::new(Room {
            inner: lj_audio::NullOutput::new(None),
            selection: selection.clone(),
            connected,
            opened: false,
        }),
    );
    core.set_output_selection(selection);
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
fn tracks() -> Vec<Track> {
    let count = lj_foryou::inputs::FOR_YOU_QUEUED_EXCLUSION + 8;
    (0..count)
        .map(|i| Track {
            id: TrackId(format!("o{i:02}")),
            path: PathBuf::from(format!("/music/o{i:02}.flac")),
            title: format!("Output check {}", i + 1),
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

/// The messages a click on the text `words` gives.
fn click_on(r: &iced::Renderer, app: &App, words: &str) -> Vec<Message> {
    let shown = texts(r, app);
    let at = shown
        .iter()
        .find(|(t, _)| t == words)
        .map(|(_, b)| b.center())
        .unwrap_or_else(|| panic!("{words:?} is not on the page: {shown:?}"));
    click_at(r, app, at)
}

fn click_at(r: &iced::Renderer, app: &App, at: iced::Point) -> Vec<Message> {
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

fn wait_for_player(app: &App, what: &str, done: impl Fn(&lj_player::PlayerState) -> bool) {
    crate::test_wait::wait_until(
        &format!("the player taking {what}"),
        crate::test_wait::SLOW_MACHINE,
        || done(&app.deps.player.state()),
    );
}

/// The window takes the player's latest state, as its subscription would hand it over.
fn catch_up(app: &mut App) {
    let now = app.deps.player.state();
    let _ = app.update(Message::Player(Box::new(now)));
}

/// What a listing off the window's thread would answer: the window's own source, read here.
fn answer_listing(app: &mut App, refresh: bool) {
    let listed = (app.outputs.source.list)(refresh);
    let _ = app.update(Message::Output(Out::Listed(
        app.outputs.generation(),
        listed,
    )));
}

/// A window over `listed` devices (the window's list) with the player's `connected` ones, open
/// at Settings → Sound.
fn window(
    root: &Path,
    listed: Vec<OutputDevice>,
    watched: bool,
    connected: Arc<Mutex<Vec<OutputDevice>>>,
) -> App {
    let (mut a, _) = App::boot(deps(root, connected));
    a.set_clock(super::smart_shots::stand_clock());
    a.set_output_source(Source {
        list: Arc::new(move |_| Ok(listed.clone())),
        watched,
    });
    let lib = Lib::build(Arc::from(tracks()));
    let _ = a.update(Message::LibraryReady(a.scan_generation, Arc::new(lib)));
    a.size = Size::new(1280.0, 2400.0);
    let _ = a.update(Message::Go(Page::Settings));
    let _ = a.update(Message::X(X::Section(Section::Sound)));
    a
}

#[test]
fn the_sound_section_lists_the_devices_and_a_pick_reaches_the_player() {
    let root = scratch("pick");
    let r = renderer();
    // The player's room: the speakers only, so the DAC picked below is missing when it opens.
    let connected = Arc::new(Mutex::new(vec![speakers()]));
    let mut a = window(&root, vec![speakers(), dac()], true, connected);
    answer_listing(&mut a, false);

    // The system default first, named after its device, then every device; no Refresh where the
    // system watches the devices.
    let default_entry = s::output_system_default_named(Some("MacBook Pro Speakers"));
    // Card titles are shown in capitals.
    assert!(shows(&r, &a, &s::output_title().to_uppercase()));
    assert!(shows(&r, &a, &default_entry));
    assert!(shows(&r, &a, "MacBook Pro Speakers"));
    assert!(shows(&r, &a, "DacMagic"));
    assert!(!shows(&r, &a, s::output_refresh()));
    assert!(!shows(&r, &a, s::output_not_connected()));
    assert_eq!(a.ps.output_choice, OutputChoice::SystemDefault);

    // Picking the DAC tells the player, which keeps it.
    let messages = click_on(&r, &a, "DacMagic");
    let want = OutputChoice::Device(dac().id);
    assert!(
        matches!(messages.as_slice(), [Message::Output(Out::Choose(c))] if *c == want),
        "{messages:?}"
    );
    for m in messages {
        let _ = a.update(m);
    }
    assert_eq!(a.ps.output_choice, want);
    wait_for_player(&a, "the choice", |p| p.output_choice == want);

    // Music starts: the DAC is not connected, the default plays and the section says so.
    a.deps.player.send(Command::PlayTracks {
        tracks: vec![TrackDescriptor::new(TrackId("o00".into()))],
        index: 0,
    });
    wait_for_player(&a, "the fallback", |p| p.output_fell_back);
    catch_up(&mut a);
    assert!(shows(&r, &a, s::output_not_connected()));
    // The level card names the output its level is for.
    assert!(shows(&r, &a, &s::output_route("MacBook Pro Speakers")));

    // The output level goes to the output that plays.
    let _ = a.update(Message::X(X::Preamp(-600)));
    wait_for_player(&a, "the level", |p| {
        p.equalizer.preamp == -600 && p.output_route == "speaker"
    });

    // Back to the system default: the note goes.
    let messages = click_on(&r, &a, &default_entry);
    assert!(
        matches!(
            messages.as_slice(),
            [Message::Output(Out::Choose(OutputChoice::SystemDefault))]
        ),
        "{messages:?}"
    );
    for m in messages {
        let _ = a.update(m);
    }
    wait_for_player(&a, "the system default", |p| {
        p.output_choice == OutputChoice::SystemDefault && !p.output_fell_back
    });
    catch_up(&mut a);
    assert!(!shows(&r, &a, s::output_not_connected()));
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

/// The system says a device came or went: read again only while the section is shown.
#[test]
fn the_list_follows_the_system_s_word_while_the_section_is_shown() {
    let root = scratch("watched");
    let mut a = window(
        &root,
        vec![speakers()],
        true,
        Arc::new(Mutex::new(vec![speakers()])),
    );
    // Opening the section started one listing.
    assert_eq!(a.outputs.generation(), 1);
    // Shown again with nothing changed: the list is still good.
    let _ = a.update(Message::X(X::Section(Section::Sound)));
    assert_eq!(a.outputs.generation(), 1);
    // The system's word while shown: read again.
    let _ = a.update(Message::Output(Out::Changed));
    assert_eq!(a.outputs.generation(), 2);
    // Elsewhere, a change only marks the list as old, read when the section is shown again.
    let _ = a.update(Message::Go(Page::Tracks));
    let _ = a.update(Message::Output(Out::Changed));
    assert_eq!(a.outputs.generation(), 2, "no listing while hidden");
    let _ = a.update(Message::Go(Page::Settings));
    assert_eq!(a.outputs.generation(), 3, "read again when shown");
    // A late answer of an older listing is dropped; the current one is taken.
    let _ = a.update(Message::Output(Out::Listed(2, Ok(vec![speakers(), dac()]))));
    assert!(a.outputs.devices.is_empty());
    answer_listing(&mut a, false);
    assert_eq!(a.outputs.devices, vec![speakers()]);
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

/// Where the system does not tell (Linux), the section reads the list every time it is shown,
/// and offers a Refresh button that does the same.
#[test]
fn an_unwatched_system_gets_a_refresh_button() {
    let root = scratch("unwatched");
    let r = renderer();
    let mut a = window(
        &root,
        vec![dac()],
        false,
        Arc::new(Mutex::new(vec![speakers()])),
    );
    answer_listing(&mut a, true);
    // No device is the default on Linux: the entry has no name.
    assert!(shows(&r, &a, s::output_system_default()));
    assert!(shows(&r, &a, "DacMagic"));
    let shown = a.outputs.generation();
    let _ = a.update(Message::X(X::Section(Section::Sound)));
    assert_eq!(a.outputs.generation(), shown + 1, "read again each time");
    let messages = click_on(&r, &a, s::output_refresh());
    assert!(
        matches!(messages.as_slice(), [Message::Output(Out::Refresh)]),
        "{messages:?}"
    );
    for m in messages {
        let _ = a.update(m);
    }
    assert_eq!(a.outputs.generation(), shown + 2);
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

/// The player's output button: it names the output and its level, and opens the chooser with
/// what Settings has; it fits beside the transport at every width.
#[test]
fn the_player_s_output_button_opens_the_chooser_at_every_width() {
    use crate::app::extra::Dialog;
    let root = scratch("button");
    let r = renderer();
    let connected = Arc::new(Mutex::new(vec![speakers()]));
    let mut a = window(&root, vec![speakers(), dac()], true, connected);
    answer_listing(&mut a, false);
    let _ = a.update(Message::Go(Page::Tracks));
    a.ps.equalizer.preamp = -600;
    assert_eq!(a.output_words(), "MacBook Pro Speakers \u{b7} \u{2212}6 dB");
    a.ps.output_choice = OutputChoice::Device(dac().id);
    assert!(a.output_words().starts_with("DacMagic"));
    a.ps.output_device = Some(speakers());
    assert!(a.output_words().starts_with("MacBook"), "the one in use");

    let queue: Vec<TrackDescriptor> = tracks().iter().take(2).map(Into::into).collect();
    a.ps.track = Some(queue[0].clone());
    a.ps.queue = queue.into();
    a.ps.queue_index = 0;
    for width in [560.0, 819.0, 820.0, 900.0, 1099.0, 1100.0, 1280.0, 1900.0] {
        for lyrics in [false, true] {
            a.size = Size::new(width, 700.0);
            a.lyrics = lyrics.then(|| {
                let song = a.ps.track.as_ref().unwrap().id.0.clone();
                (song, Some(lj_tags::Lyrics { lines: Vec::new() }))
            });
            // Every button of the bar answers in its order: none is pushed out or covered.
            let y = 700.0 - if width < 820.0 { 36.0 } else { 44.0 };
            let mut seen: Vec<String> = Vec::new();
            let mut x = 0.0;
            while x < width {
                for m in click_at(&r, &a, iced::Point::new(x, y)) {
                    let m = format!("{m:?}");
                    if seen.last() != Some(&m) {
                        seen.push(m);
                    }
                }
                x += 6.0;
            }
            let at = |what: &str| {
                let i = seen.iter().position(|m| m.contains(what));
                i.unwrap_or_else(|| panic!("no {what} at {width}: {seen:?}"))
            };
            assert!(at("Output(Open)") < at("TogglePanel(Queue)"), "{width}");
            if width < 820.0 {
                assert!(at("Next") < at("Output(Open)"), "{width}");
            } else {
                assert!(at("Mute") < at("Output(Open)"), "{width}");
            }
        }
    }
    a.lyrics = None;
    a.size = Size::new(560.0, 700.0);
    super::smart_shots::draw(&mut renderer(), &a, "bar-narrow");
    a.size = Size::new(820.0, 700.0);
    super::smart_shots::draw(&mut renderer(), &a, "bar-mid");
    a.big = true;
    a.size = Size::new(620.0, 700.0);
    super::smart_shots::draw(&mut renderer(), &a, "big-output");

    // The chooser: the devices and the level, and a device that comes shows at once.
    let _ = a.update(Message::Output(Out::Open));
    assert!(matches!(a.x.dialog, Some(Dialog::Output)));
    let before = a.outputs.generation();
    let _ = a.update(Message::Output(Out::Changed));
    assert_eq!(a.outputs.generation(), before + 1);
    answer_listing(&mut a, false);
    a.size = Size::new(560.0, 480.0);
    super::smart_shots::draw(&mut renderer(), &a, "output-chooser");
    let picked = click_on(&r, &a, "DacMagic");
    assert!(
        matches!(picked.as_slice(), [Message::Output(Out::Choose(_))]),
        "{picked:?}"
    );
    assert!(shows(&r, &a, &s::output_level().to_uppercase()));
    let _ = a.update(Message::X(X::Cancel));
    assert!(a.x.dialog.is_none());
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}
