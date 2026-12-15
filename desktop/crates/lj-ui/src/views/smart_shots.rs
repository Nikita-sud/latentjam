// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The window's SMART parts drawn offscreen by the software renderer: the mode button and its
//! menu, the queue's continuation rows, "SMART from here" in a track's menu, Settings' SMART
//! section and the big player while SMART plans; narrow (700 px) and wide, light and dark.
//!
//! The window is the real one over a player that plays into nothing (no sound device is
//! opened) and an empty data folder. The test checks what the window offers; with
//! `LATENTJAM_SMART_SHOTS=<folder>` it also writes each picture there as a PNG to look at.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use iced::advanced::layout::{Layout, Limits};
use iced::advanced::renderer::{Headless, Style};
use iced::advanced::widget::Tree;
use iced::{mouse, Color, Pixels, Point, Rectangle, Size};
use lj_core::{AppDirs, Track, TrackId};
use lj_player::{Player, PlayerConfig, PlayerCore, ShuffleMode, TrackDescriptor};

use crate::app::extra::{Section, X};
use crate::app::library::Lib;
use crate::app::{App, MenuKind, Message, Page, Panel, QueueEvent, RowEvent};
use crate::settings::ThemePref;
use crate::ui::menu::Entry;
use crate::Deps;

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("lj-smart-shots-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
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
    let core = PlayerCore::new(
        PlayerConfig {
            data_dir: Some(dirs.data.clone()),
            ..PlayerConfig::default()
        },
        Arc::new(lj_audio::AppDecoders),
        Box::new(lj_audio::NullOutput::new(None)),
    );
    let mut core = core;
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
    }
}

const ARTISTS: [&str; 6] = [
    "Ada Lumen",
    "The Quiet Hours",
    "Mirelle",
    "North Atlas",
    "Paper Kites Ensemble",
    "Vey",
];

fn tracks() -> Vec<Track> {
    (0..24)
        .map(|i| Track {
            id: TrackId(format!("t{i:02}")),
            path: PathBuf::from(format!("/music/t{i:02}.flac")),
            title: format!("Song number {}", i + 1),
            artists: vec![ARTISTS[i % ARTISTS.len()].to_string()],
            album: Some(format!("Album {}", i / 6 + 1)),
            album_artist: None,
            track_number: Some(i as u32 % 6 + 1),
            disc_number: None,
            year: Some(2020 + i as i32 % 5),
            genre: None,
            duration_ms: 180_000 + i as u64 * 7_000,
            file_size: 1,
            mtime_ms: 0,
        })
        .collect()
}

/// The window with the stand library, playing in SMART mode with two continuation rows ahead.
fn app(root: &Path, dark: bool, width: f32, height: f32) -> App {
    let (mut app, _) = App::boot(deps(root));
    let tracks = tracks();
    let lib = Lib::build(Arc::from(tracks.clone()));
    let _ = app.update(Message::LibraryReady(app.scan_generation, Arc::new(lib)));
    let _ = app.update(Message::SetTheme(if dark {
        ThemePref::Dark
    } else {
        ThemePref::Light
    }));
    app.size = Size::new(width, height);
    let queue: Vec<TrackDescriptor> = tracks[..10].iter().map(TrackDescriptor::from).collect();
    app.ps.track = Some(queue[0].clone());
    app.ps.queue = Arc::from(queue);
    app.ps.queue_index = 0;
    app.ps.duration_ms = 180_000;
    app.ps.position_ms = 64_000;
    app.ps.shuffle_mode = ShuffleMode::Smart;
    app.ps.smart_available = true;
    app.ps.smart_continuations =
        Arc::from(vec![TrackId("t08".to_string()), TrackId("t09".to_string())]);
    app.x.analysis.state = lj_app_analysis::State::Running;
    app.x.analysis.done = 812;
    app.x.analysis.total = 1_200;
    app.x.analysis.eta_minutes = Some(14);
    app
}

/// Where the continuation mark of the queue's ninth row lies in a 1024 × 720 window with the
/// queue panel open (read off the picture).
const CONTINUATION_MARK: (f32, f32) = (908.0, 485.0);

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

/// Draws the window and, when asked, writes it to `<LATENTJAM_SMART_SHOTS>/<name>.png`.
fn draw(renderer: &mut iced::Renderer, app: &App, name: &str) {
    let _ = draw_hovering(renderer, app, name, None);
}

/// [`draw`] with the pointer resting at `at` (window coordinates) for longer than a tooltip's
/// delay; answers whether an overlay (a tooltip) was drawn over the window.
fn draw_hovering(renderer: &mut iced::Renderer, app: &App, name: &str, at: Option<Point>) -> bool {
    use iced::advanced::{clipboard, Shell};
    let window = app.size;
    let viewport = Rectangle::with_size(window);
    let cursor = at.map_or(mouse::Cursor::Unavailable, mouse::Cursor::Available);
    let mut root = app.view();
    let mut tree = Tree::new(&root);
    let node = root
        .as_widget_mut()
        .layout(&mut tree, renderer, &Limits::new(Size::ZERO, window));
    if let Some(at) = at {
        let mut messages = Vec::new();
        for event in [
            iced::Event::Mouse(mouse::Event::CursorMoved { position: at }),
            iced::Event::Window(iced::window::Event::RedrawRequested(
                std::time::Instant::now(),
            )),
        ] {
            let mut shell = Shell::new(&mut messages);
            root.as_widget_mut().update(
                &mut tree,
                &event,
                Layout::new(&node),
                cursor,
                renderer,
                &mut clipboard::Null,
                &mut shell,
                &viewport,
            );
            // The tooltip opens on the first event after its delay.
            std::thread::sleep(std::time::Duration::from_millis(
                crate::theme::motion::TOOLTIP_MS + 50,
            ));
        }
    }
    iced::advanced::Renderer::reset(renderer, viewport);
    let style = Style {
        text_color: Color::WHITE,
    };
    root.as_widget().draw(
        &tree,
        renderer,
        &iced::Theme::Dark,
        &style,
        Layout::new(&node),
        cursor,
        &viewport,
    );
    let mut over = false;
    if let Some(mut overlay) = root.as_widget_mut().overlay(
        &mut tree,
        Layout::new(&node),
        renderer,
        &viewport,
        iced::Vector::ZERO,
    ) {
        let node = overlay.as_overlay_mut().layout(renderer, window);
        // Over the window, as the runtime draws an overlay.
        iced::advanced::Renderer::with_layer(renderer, viewport, |r| {
            overlay
                .as_overlay()
                .draw(r, &iced::Theme::Dark, &style, Layout::new(&node), cursor);
        });
        over = true;
    }
    let physical = Size::new(window.width as u32, window.height as u32);
    let rgba = renderer.screenshot(physical, 1.0, Color::BLACK);
    if let Some(dir) = std::env::var_os("LATENTJAM_SMART_SHOTS") {
        let dir = PathBuf::from(dir);
        std::fs::create_dir_all(&dir).expect("pictures folder");
        image::RgbaImage::from_raw(physical.width, physical.height, rgba)
            .expect("a whole picture")
            .save(dir.join(format!("{name}.png")))
            .expect("picture written");
    }
    over
}

fn labels(app: &App) -> Vec<(String, bool)> {
    app.menu
        .as_ref()
        .map(|m| {
            m.entries
                .iter()
                .filter_map(|e| match e {
                    Entry::Item(i) => Some((i.label.clone(), i.action.is_some())),
                    Entry::Divider => None,
                })
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn the_window_offers_smart_in_the_bar_the_menus_the_queue_and_settings() {
    let root = scratch("window");
    let mut r = renderer();

    // Wide, dark: the queue with its continuation rows, and the mode button's own menu.
    let mut a = app(&root, true, 1280.0, 800.0);
    a.panel = Some(Panel::Queue);
    let _ = a.update(Message::Menu(
        MenuKind::Mode,
        Rectangle::new(Point::new(760.0, 744.0), Size::new(36.0, 36.0)),
    ));
    let menu = labels(&a);
    assert_eq!(
        menu.iter()
            .take(3)
            .map(|(l, on)| (l.as_str(), *on))
            .collect::<Vec<_>>(),
        [("In order", true), ("Shuffle", true), ("SMART", true)],
        "the three modes, SMART among them"
    );
    assert!(menu.iter().any(|(l, _)| l == crate::strings::QUEUE_LENGTH));
    draw(&mut r, &a, "1-wide-dark-queue-and-mode-menu");

    // Narrow, light: a track's menu has "SMART from here".
    let mut a = app(&root, false, 700.0, 760.0);
    let _ = a.update(Message::Go(Page::Tracks));
    let _ = a.update(Message::Row(RowEvent::Context(2, Point::new(180.0, 220.0))));
    let menu = labels(&a);
    assert!(
        menu.iter()
            .any(|(l, on)| l == crate::strings::SMART_FROM_HERE && *on),
        "{menu:?}"
    );
    assert!(menu
        .iter()
        .any(|(l, on)| l == crate::strings::NO_REC_TRACK && *on));
    draw(&mut r, &a, "2-narrow-light-track-menu");

    // Narrow, dark: Settings' SMART section.
    let mut a = app(&root, true, 700.0, 980.0);
    let _ = a.update(Message::Go(Page::Settings));
    let _ = a.update(Message::X(X::Section(Section::Smart)));
    draw(&mut r, &a, "3-narrow-dark-settings");

    // Wide, light: Settings with a track and an artist left out of SMART.
    let mut a = app(&root, false, 1280.0, 1000.0);
    let _ = a.update(Message::X(X::ExcludeTrack(3)));
    let _ = a.update(Message::X(X::ExcludeArtist("Vey".to_string())));
    assert!(a.x.stores.track_excluded("t03"));
    assert!(a.x.stores.artist_excluded("Vey"));
    let _ = a.update(Message::Go(Page::Settings));
    let _ = a.update(Message::X(X::Section(Section::Smart)));
    draw(&mut r, &a, "4-wide-light-settings-exclusions");
    // A track of that artist offers to let it back in (rows by title: the fourth is "Song
    // number 12", by Vey).
    let _ = a.update(Message::Go(Page::Tracks));
    let _ = a.update(Message::Row(RowEvent::Context(3, Point::new(300.0, 200.0))));
    assert!(labels(&a)
        .iter()
        .any(|(l, _)| l == crate::strings::INCLUDE_ARTIST));
    let _ = a.update(Message::X(X::ClearExclusions));
    assert!(!a.x.stores.track_excluded("t03"));

    // The big player, dark, while SMART plans: the mark is drawn dimmed, still.
    let mut a = app(&root, true, 1280.0, 800.0);
    a.ps.smart_planning = true;
    a.big = true;
    draw(&mut r, &a, "5-big-dark-planning");

    // The queue at its narrowest (the side panel of a wide window, 340 px): a row SMART did not
    // recommend carries a mark whose tooltip says so in full; the credit stays whole.
    for (dark, name) in [(true, "10-wide-dark"), (false, "11-wide-light")] {
        let mut a = app(&root, dark, 1024.0, 720.0);
        a.panel = Some(Panel::Queue);
        draw(&mut r, &a, &format!("{name}-queue-continuations"));
        assert!(
            draw_hovering(
                &mut r,
                &a,
                &format!("{name}-queue-continuation-tooltip"),
                Some(Point::new(CONTINUATION_MARK.0, CONTINUATION_MARK.1)),
            ),
            "the continuation mark shows its sentence"
        );
    }

    // Narrow, dark: a queue row's menu has "Don't recommend" as the track's own menu does (the
    // phone's queue row opens the track's sheet).
    let mut a = app(&root, true, 700.0, 760.0);
    a.panel = Some(Panel::Queue);
    let _ = a.update(Message::Queue(QueueEvent::Context(
        3,
        Point::new(300.0, 240.0),
    )));
    let menu = labels(&a);
    for words in [crate::strings::NO_REC_TRACK, crate::strings::NO_REC_ARTIST] {
        assert!(menu.iter().any(|(l, on)| l == words && *on), "{menu:?}");
    }
    draw(&mut r, &a, "7-narrow-dark-queue-row-menu");

    // "SMART from here" says where the queue was started, as the phone's queue source does: the
    // Tracks page on Tracks, the album on an album's page.
    let mut a = app(&root, false, 1280.0, 800.0);
    let _ = a.update(Message::Go(Page::Tracks));
    let all: Arc<[usize]> = (0..24).collect();
    let _ = a.update(Message::Act(crate::app::Act::SmartFrom(all, 4)));
    assert_eq!(a.playing_from, crate::strings::TAB_TRACKS);
    let key = a.lib.album_key(0).expect("an album");
    let _ = a.update(Message::Go(Page::Album(key)));
    let album: Arc<[usize]> = (0..6).collect();
    let _ = a.update(Message::Act(crate::app::Act::SmartFrom(album, 0)));
    assert_eq!(a.playing_from, "Album 1");
    a.big = true;
    draw(&mut r, &a, "8-big-light-smart-from-an-album");

    // Wide, dark, the analysis at 812 of 1,200: SMART can be chosen (as on the phone, which
    // plans with what is analysed) and the mode button's tooltip says how far it is.
    let a = app(&root, true, 1280.0, 800.0);
    assert!(a.smart_available());
    assert!(
        draw_hovering(
            &mut r,
            &a,
            "6-wide-dark-mode-tooltip",
            Some(Point::new(733.0, 746.0))
        ),
        "the mode button shows its tooltip"
    );

    // "Use SMART" off: SMART can no longer be chosen anywhere.
    let mut a = app(&root, true, 1280.0, 800.0);
    let _ = a.update(Message::X(X::SmartEnabled(false)));
    assert!(!a.smart_available());
    let _ = a.update(Message::Menu(
        MenuKind::Mode,
        Rectangle::new(Point::new(760.0, 744.0), Size::new(36.0, 36.0)),
    ));
    assert!(labels(&a).iter().any(|(l, on)| l == "SMART" && !*on));
    // …and, as on the phone, the library is not analysed: the pass is told to stop.
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while a.deps.analysis.status().state != lj_app_analysis::State::Off {
        assert!(
            std::time::Instant::now() < until,
            "the analysis was not switched off"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    a.menu = None;
    a.size = Size::new(700.0, 760.0);
    let _ = a.update(Message::SetTheme(ThemePref::Light));
    let _ = a.update(Message::Go(Page::Settings));
    let _ = a.update(Message::X(X::Section(Section::Smart)));
    draw(&mut r, &a, "9-narrow-light-settings-smart-off");
    let _ = a.update(Message::X(X::SmartEnabled(true)));

    let _ = std::fs::remove_dir_all(&root);
}
