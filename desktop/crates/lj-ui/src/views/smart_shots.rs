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
use lj_platform::LocalZone;
use lj_player::{Player, PlayerConfig, PlayerCore, ShuffleMode, TrackDescriptor};

use crate::app::clock::Clock;
use crate::app::extra::{Section, X};
use crate::app::library::Lib;
use crate::app::{App, MenuKind, Message, Page, Panel, QueueEvent, RowEvent};
use crate::settings::ThemePref;
use crate::ui::menu::Entry;
use crate::Deps;

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("lj-smart-shots-{}-{name}", std::process::id()));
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
        outside: Default::default(),
        writing: Default::default(),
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
            credit: None,
            album: Some(format!("Album {}", i / 6 + 1)),
            album_artist: None,
            track_number: Some(i as u32 % 6 + 1),
            disc_number: None,
            year: Some(2020 + i as i32 % 5),
            original_year: None,
            genre: None,
            duration_ms: 180_000 + i as u64 * 7_000,
            file_size: 1,
            mtime_ms: 0,
            added_ms: 0,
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
pub(super) fn draw(renderer: &mut iced::Renderer, app: &App, name: &str) {
    let _ = draw_hovering(renderer, app, name, None);
}

/// [`draw`] with the pointer resting at `at` (window coordinates) for longer than a tooltip's
/// delay; answers whether an overlay (a tooltip) was drawn over the window.
fn draw_hovering(renderer: &mut iced::Renderer, app: &App, name: &str, at: Option<Point>) -> bool {
    render(renderer, app, name, at).0
}

/// [`draw_hovering`], also answering the picture's pixels (RGBA, the window's size).
pub(super) fn render(
    renderer: &mut iced::Renderer,
    app: &App,
    name: &str,
    at: Option<Point>,
) -> (bool, Vec<u8>) {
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
        image::RgbaImage::from_raw(physical.width, physical.height, rgba.clone())
            .expect("a whole picture")
            .save(dir.join(format!("{name}.png")))
            .expect("picture written");
    }
    (over, rgba)
}

/// Where two pictures of one window differ: the box (x0, y0, x1, y1) and the differing pixels
/// that have colour `c` (within a step of rounding).
fn difference(
    a: &[u8],
    b: &[u8],
    width: usize,
    c: Color,
) -> Option<((usize, usize, usize, usize), usize)> {
    let want = c.into_rgba8();
    let mut bounds: Option<(usize, usize, usize, usize)> = None;
    let mut coloured = 0;
    for (n, (pa, pb)) in a
        .as_chunks::<4>()
        .0
        .iter()
        .zip(b.as_chunks::<4>().0)
        .enumerate()
    {
        if pa == pb {
            continue;
        }
        let (x, y) = (n % width, n / width);
        bounds = Some(match bounds {
            None => (x, y, x, y),
            Some((x0, y0, x1, y1)) => (x0.min(x), y0.min(y), x1.max(x), y1.max(y)),
        });
        if pb.iter().zip(want).take(3).all(|(p, w)| p.abs_diff(w) <= 2) {
            coloured += 1;
        }
    }
    bounds.map(|b| (b, coloured))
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
    assert!(menu
        .iter()
        .any(|(l, _)| l == crate::strings::queue_length()));
    draw(&mut r, &a, "1-wide-dark-queue-and-mode-menu");

    // Narrow, light: a track's menu has "SMART from here".
    let mut a = app(&root, false, 700.0, 760.0);
    let _ = a.update(Message::Go(Page::Tracks));
    let _ = a.update(Message::Row(RowEvent::Context(2, Point::new(180.0, 220.0))));
    let menu = labels(&a);
    assert!(
        menu.iter()
            .any(|(l, on)| l == crate::strings::smart_from_here() && *on),
        "{menu:?}"
    );
    assert!(menu
        .iter()
        .any(|(l, on)| l == crate::strings::no_rec_track() && *on));
    draw(&mut r, &a, "2-narrow-light-track-menu");

    // Narrow, dark: Settings' SMART section.
    let mut a = app(&root, true, 700.0, 980.0);
    let _ = a.update(Message::Go(Page::Settings));
    let _ = a.update(Message::X(X::Section(Section::Smart)));
    draw(&mut r, &a, "3-narrow-dark-settings");

    // Wide, light: Settings with a track and an artist left out of SMART.
    let mut a = app(&root, false, 1280.0, 1000.0);
    let _ = a.update(Message::X(X::ExcludeTrack(3)));
    let vey = (a.lib.core.iter()).position(|t| t.artists == ["Vey"]);
    let _ = a.update(Message::X(X::ExcludeArtist(vey.expect("a song by Vey"))));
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
        .any(|(l, _)| l == crate::strings::include_artist()));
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
    for words in [
        crate::strings::no_rec_track(),
        crate::strings::no_rec_artist(),
    ] {
        assert!(menu.iter().any(|(l, on)| l == words && *on), "{menu:?}");
    }
    draw(&mut r, &a, "7-narrow-dark-queue-row-menu");

    // "SMART from here" says where the queue was started, as the phone's queue source does: the
    // Tracks page on Tracks, the album on an album's page.
    let mut a = app(&root, false, 1280.0, 800.0);
    let _ = a.update(Message::Go(Page::Tracks));
    let all: Arc<[usize]> = (0..24).collect();
    let _ = a.update(Message::Act(crate::app::Act::SmartFrom(all, 4)));
    assert_eq!(a.playing_from(), crate::strings::tab_tracks());
    let key = a.lib.album_key(0).expect("an album");
    let _ = a.update(Message::Go(Page::Album(key)));
    let album: Arc<[usize]> = (0..6).collect();
    let _ = a.update(Message::Act(crate::app::Act::SmartFrom(album, 0)));
    assert_eq!(a.playing_from(), "Album 1");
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
    crate::test_wait::wait_until(
        "the analysis switched off",
        crate::test_wait::SLOW_MACHINE,
        || a.deps.analysis.status().state == lj_app_analysis::State::Off,
    );
    a.menu = None;
    a.size = Size::new(700.0, 760.0);
    let _ = a.update(Message::SetTheme(ThemePref::Light));
    let _ = a.update(Message::Go(Page::Settings));
    let _ = a.update(Message::X(X::Section(Section::Smart)));
    draw(&mut r, &a, "9-narrow-light-settings-smart-off");
    let _ = a.update(Message::X(X::SmartEnabled(true)));

    let _ = std::fs::remove_dir_all(&root);
}

// ----- For You -----

/// The For You stand: twelve artists (two written in Cyrillic and Japanese), five tracks each,
/// North Atlas's five rarities and one 40-minute recording; the newest twenty added this month.
pub(super) fn foryou_tracks(now: i64) -> Vec<Track> {
    const NAMES: [&str; 12] = [
        "Ada Lumen",
        "The Quiet Hours",
        "Mirelle",
        "North Atlas",
        "Paper Kites Ensemble",
        "Vey",
        "Кино Севера",
        "夜の灯台",
        "Halden",
        "Iris Vale",
        "Low Orchard",
        "Sun Choir",
    ];
    const TITLES: [&str; 12] = [
        "Glass Harbour",
        "Late Bloom",
        "Ferris Light",
        "Northbound",
        "Paper Moon",
        "Velvet Hours",
        "Звезда над рекой",
        "灯りの歌",
        "Cold Water",
        "Iris",
        "Orchard Road",
        "Morning Choir",
    ];
    const DAY: i64 = 86_400_000;
    let mut out: Vec<Track> = (0..60)
        .map(|i| {
            let a = i / 5;
            Track {
                id: TrackId(format!("f{i:02}")),
                path: PathBuf::from(format!("/music/f{i:02}.flac")),
                title: format!("{} {}", TITLES[a], i % 5 + 1),
                artists: vec![NAMES[a].to_string()],
                credit: None,
                album: Some(format!("{} — {}", NAMES[a], TITLES[a])),
                album_artist: None,
                track_number: Some(i as u32 % 5 + 1),
                disc_number: None,
                year: Some(2015 + (i as i32 % 9)),
                original_year: None,
                genre: None,
                duration_ms: 200_000 + i as u64 * 3_000,
                file_size: 1,
                mtime_ms: if i >= 40 {
                    now - (i as i64 - 39) * DAY
                } else {
                    now - 400 * DAY
                },
                added_ms: if i >= 40 {
                    now - (i as i64 - 39) * DAY
                } else {
                    now - 400 * DAY
                },
            }
        })
        .collect();
    // North Atlas's deeper cuts, never played.
    for k in 0..5 {
        out.push(Track {
            id: TrackId(format!("na{k}")),
            path: PathBuf::from(format!("/music/na{k}.flac")),
            title: format!("Northbound B-side {}", k + 1),
            artists: vec!["North Atlas".to_string()],
            credit: None,
            album: Some("North Atlas — Rarities".to_string()),
            album_artist: None,
            track_number: Some(k + 1),
            disc_number: None,
            year: Some(2012),
            original_year: None,
            genre: None,
            duration_ms: 210_000,
            file_size: 1,
            mtime_ms: now - 400 * DAY,
            added_ms: now - 400 * DAY,
        });
    }
    out.push(Track {
        id: TrackId("talk".to_string()),
        path: PathBuf::from("/music/talk.mp3"),
        title: "A Long Conversation, Part 3".to_string(),
        artists: vec!["Halden".to_string()],
        credit: None,
        album: Some("Conversations".to_string()),
        album_artist: None,
        track_number: Some(3),
        disc_number: None,
        year: Some(2024),
        original_year: None,
        genre: None,
        duration_ms: 40 * 60_000,
        file_size: 1,
        mtime_ms: now - 400 * DAY,
        added_ms: now - 400 * DAY,
    });
    out
}

/// A listening history over the stand: favourites gone quiet for four months, one artist played
/// all through the last days, habits in this part of the day, and the long recording left half
/// way two days ago.
///
/// The habits are heard an hour and a half into the part of the day the clock is in (13:30 for
/// the afternoon), whatever the minute of the clock, and the favourites twelve hours away from
/// them: each group stays in its part of the day on the days before, summer time included. So
/// the part of the day's row holds the habits alone (fewer than it rotates through day by day)
/// and every favourite is left to be revisited: the page is the same at any hour, on any day.
pub(super) fn foryou_history(data: &Path, clock: &Clock) {
    use lj_history::types::{ListenEvent, TrackId as Id};
    const DAY: i64 = 86_400_000;
    const HOUR: i64 = 3_600_000;
    let now = clock.now_ms();
    let offset = clock.zone().offset_ms(now);
    let local = now + offset;
    let part_start = local.div_euclid(DAY) * DAY + local.rem_euclid(DAY) / (6 * HOUR) * 6 * HOUR;
    let anchor = part_start + 90 * 60_000 - offset;
    let listen = |id: &str, at: i64, ms: i64, of: i64| ListenEvent {
        track_id: Id::new(id),
        started_at_ms: at,
        played_ms: ms,
        track_duration_ms: Some(of),
        completed: ms * 100 >= of * 85,
        skipped: false,
        shuffle_mode: Some(Arc::from("OFF")),
        listened_ms: Some(ms),
        origin: None,
        left_at_ms: None,
    };
    let mut events = Vec::new();
    // Loved long ago: three to five finished plays each, 120 to 160 days back.
    for (k, i) in [0usize, 5, 10, 15, 20, 25, 30, 36, 45]
        .into_iter()
        .enumerate()
    {
        for n in 0..(3 + k % 3) {
            let at = anchor + 12 * HOUR - (120 + (k * 4 + n) as i64) * DAY;
            events.push(listen(&format!("f{i:02}"), at, 230_000, 230_000));
        }
    }
    // On repeat: North Atlas (tracks 15–19) through the last three days.
    for d in 0..3 {
        for i in 15..20 {
            let at = now - d * DAY - (i as i64) * 300_000 - 3_600_000;
            events.push(listen(&format!("f{i:02}"), at, 240_000, 245_000));
        }
    }
    // In this part of the day, on the days before.
    for d in 1..12 {
        for i in [2usize, 7, 12, 22, 27, 32] {
            let at = anchor - d * DAY - (i as i64) * 60_000;
            events.push(listen(&format!("f{i:02}"), at, 220_000, 220_000));
        }
    }
    // The long recording, left at 17 minutes two days ago.
    events.push(listen("talk", now - 2 * DAY, 17 * 60_000, 40 * 60_000));
    events.sort_by_key(|e| e.started_at_ms);
    let history =
        lj_history::ListeningHistory::new(lj_history::files::FileHistoryStore::in_directory(data));
    history.replace(events).expect("history written");
}

fn foryou_app(
    root: &Path,
    clock: &Clock,
    dark: bool,
    width: f32,
    height: f32,
    tracks: Vec<Track>,
) -> App {
    let (mut app, _) = App::boot(deps(root));
    app.set_clock(clock.clone());
    let lib = Lib::build(Arc::from(tracks));
    let _ = app.update(Message::LibraryReady(app.scan_generation, Arc::new(lib)));
    let _ = app.update(Message::SetTheme(if dark {
        ThemePref::Dark
    } else {
        ThemePref::Light
    }));
    app.size = Size::new(width, height);
    let _ = app.update(Message::Go(Page::ForYou));
    app.foryou_build_now();
    app
}

/// The zone the For You pictures are drawn in: Central European, with its summer time.
fn cet() -> LocalZone {
    LocalZone::from_posix_rule("CET-1CEST,M3.5.0,M10.5.0/3").expect("a POSIX rule")
}

/// The clock the For You pictures are drawn at: 16 December 2026, 13:30 in Central Europe. The
/// page depends on the hour, the day and the zone (its habits row, its day), so a picture taken
/// at the machine's own time would change with the hour it runs at.
pub(super) fn stand_clock() -> Clock {
    Clock::pinned(1_797_424_200_000, cet())
}

#[test]
fn the_for_you_page_draws_its_hero_its_rows_and_its_states() {
    use crate::app::foryou::{Choice, Fy, CARDS_H, CARD_W, HERO_BLOCK, HERO_H};
    use lj_foryou::ForYouSectionKind as K;
    let clock = stand_clock();
    let now = clock.now_ms();
    // Each window over its own copy of the stand: what one plays does not change the next.
    let mut roots = Vec::new();
    let mut stand = |name: &str, history: bool| {
        let root = scratch(name);
        if history {
            foryou_history(&root.join("data"), &clock);
        }
        roots.push(root.clone());
        root
    };
    let mut r = renderer();

    // Wide, dark: the half-heard recording leads; the rows under it.
    let mut a = foryou_app(
        &stand("fy1", true),
        &clock,
        true,
        1280.0,
        800.0,
        foryou_tracks(now),
    );
    let page = &a.fy.shown.as_ref().expect("a page").page;
    let hero = page.hero.as_ref().expect("a hero");
    assert_eq!(hero.track.id, "talk", "the unfinished recording leads");
    assert_eq!(hero.resume_at_ms, Some(17 * 60_000));
    let kinds: Vec<K> = page.sections.iter().map(|s| s.kind).collect();
    for k in [K::WorthRevisiting, K::OnARoll, K::NeverPlayed] {
        assert!(kinds.contains(&k), "{k:?} in {kinds:?}");
    }
    draw(&mut r, &a, "fy-1-wide-dark");
    // The pointer over the first row: its arrows.
    a.fy.hover = Some(0);
    draw(&mut r, &a, "fy-2-wide-dark-row-arrows");
    a.fy.hover = None;
    // The keys move over the cards: Down chooses the hero, Right enters the first row and walks
    // along it, Down goes to the card under it in the next row, Up comes back. The card under
    // the keys has a ring in the accent, on the hero's wash as on a cover.
    use iced::keyboard::key::Named;
    let press = |a: &mut App, k: Named| {
        let _ = a.update(Message::Key(
            iced::keyboard::Key::Named(k),
            iced::keyboard::Modifiers::empty(),
        ));
    };
    let mut fonts = crate::ui::widgets::clip::font_version();
    let (_, mut none) = render(&mut r, &a, "fy-3-wide-dark-no-keys", None);
    let ring = a.focus_ring();
    let width = a.size.width as usize;
    press(&mut a, Named::ArrowDown);
    assert_eq!(a.fy.cursor, Some(0), "Down chooses the hero");
    let (_, hero) = render(&mut r, &a, "fy-3a-wide-dark-keys-hero", None);
    let ((x0, y0, x1, y1), coloured) =
        difference(&none, &hero, width, ring).expect("the hero's ring shows");
    assert!(
        y1 - y0 >= HERO_H as usize - 2 && x1 - x0 > 300,
        "{x0},{y0}..{x1},{y1}"
    );
    assert!(coloured > 600, "{coloured} pixels of the ring");
    press(&mut a, Named::ArrowRight);
    press(&mut a, Named::ArrowRight);
    assert_eq!(
        a.fy.cursor,
        Some(2),
        "Right, Right: the first row's second card"
    );
    let (_, mut card) = render(&mut r, &a, "fy-3b-wide-dark-keys-down-right-right", None);
    // Another test that sets up the fonts of its language meanwhile draws the page's words anew.
    for _ in 0..20 {
        let now = crate::ui::widgets::clip::font_version();
        if now == fonts {
            break;
        }
        fonts = now;
        a.fy.cursor = None;
        none = render(&mut r, &a, "fy-3-wide-dark-no-keys", None).1;
        a.fy.cursor = Some(2);
        card = render(&mut r, &a, "fy-3b-wide-dark-keys-down-right-right", None).1;
    }
    let ((x0, y0, x1, y1), coloured) =
        difference(&none, &card, width, ring).expect("the card's ring shows");
    // One card's box, below the hero: nothing else on the page changed.
    assert!(
        (x1 - x0).abs_diff(CARD_W as usize) <= 2 && (y1 - y0).abs_diff(CARDS_H as usize) <= 2,
        "{x0},{y0}..{x1},{y1}"
    );
    assert!(y0 as f32 > HERO_BLOCK, "{y0}");
    assert!(coloured > 600, "{coloured} pixels of the ring");
    press(&mut a, Named::ArrowLeft);
    assert_eq!(a.fy.cursor, Some(1));
    press(&mut a, Named::ArrowLeft);
    assert_eq!(a.fy.cursor, Some(1), "the row's first card stays first");
    let second_row =
        a.fy.shown
            .as_ref()
            .map_or(0, |s| s.page.sections[0].cards.len())
            + 1;
    press(&mut a, Named::ArrowDown);
    assert_eq!(
        a.fy.cursor,
        Some(second_row),
        "Down: the card under it, one row down"
    );
    press(&mut a, Named::ArrowUp);
    press(&mut a, Named::ArrowUp);
    assert_eq!(a.fy.cursor, Some(0), "Up, Up: back to the hero");
    press(&mut a, Named::ArrowDown);
    assert_eq!(a.fy.cursor, Some(1));
    draw(&mut r, &a, "fy-3-wide-dark-keys");
    // A card starts its row from itself, captioned For You.
    let _ = a.update(Message::ForYou(Fy::Card(0, 1)));
    assert_eq!(a.playing_from(), crate::strings::tab_for_you());
    // A track card's menu is a track's menu.
    let _ = a.update(Message::ForYou(Fy::Context(0, 0, Point::new(300.0, 300.0))));
    assert!(labels(&a)
        .iter()
        .any(|(l, on)| l == crate::strings::play_next() && *on));
    a.menu = None;

    // Wide, light.
    let a = foryou_app(
        &stand("fy4", true),
        &clock,
        false,
        1280.0,
        800.0,
        foryou_tracks(now),
    );
    draw(&mut r, &a, "fy-4-wide-light");
    // The keys' ring is the accent, as the Map's ring around a chosen dot and the playing row's
    // title are, in both themes: a playing track's colour, not the near-white of Play.
    for (dark, name) in [
        (true, "fy-4b-ring-accent-dark"),
        (false, "fy-4c-ring-accent-light"),
    ] {
        let mut a = foryou_app(
            &stand(name, true),
            &clock,
            dark,
            1280.0,
            800.0,
            foryou_tracks(now),
        );
        let seed = crate::theme::accent::identity_seed("t-accent");
        a.fade
            .snap(crate::theme::accent::Accent::target(Some(seed), &a.look.p));
        let ring = a.focus_ring();
        assert_eq!(ring, a.paints().ink);
        assert_ne!(ring, a.look.p.primary);
        let (_, none) = render(&mut r, &a, &format!("{name}-none"), None);
        press(&mut a, Named::ArrowDown);
        let (_, hero) = render(&mut r, &a, name, None);
        let (_, coloured) =
            difference(&none, &hero, a.size.width as usize, ring).expect("the ring shows");
        assert!(coloured > 600, "{name}: {coloured} pixels of the ring");
    }

    // Narrow, dark, a tall window: all the rows.
    let a = foryou_app(
        &stand("fy5", true),
        &clock,
        true,
        700.0,
        1100.0,
        foryou_tracks(now),
    );
    draw(&mut r, &a, "fy-5-narrow-dark");

    // "Use SMART" off: the page stays; a collection's "Play similar" cannot be chosen.
    // A playlist holding four favourites gone quiet stands in their row as one card.
    let mut a = foryou_app(
        &stand("fy6", true),
        &clock,
        false,
        1280.0,
        800.0,
        foryou_tracks(now),
    );
    let ids: Vec<String> = ["f00", "f05", "f10", "f20"].map(String::from).to_vec();
    a.x.stores
        .create_playlist("Old favourites", &ids)
        .expect("a playlist");
    let _ = a.update(Message::X(X::SmartEnabled(false)));
    a.foryou_build_now();
    let collection = a.fy.shown.as_ref().and_then(|s| {
        s.page.sections.iter().enumerate().find_map(|(i, x)| {
            x.cards
                .iter()
                .position(|c| c.collection.is_some())
                .map(|j| (i, j))
        })
    });
    let (i, j) = collection.expect("the playlist's card");
    let _ = a.update(Message::ForYou(Fy::Context(i, j, Point::new(400.0, 400.0))));
    let menu = labels(&a);
    assert!(
        menu.iter()
            .any(|(l, on)| l == crate::strings::for_you_play_similar() && !*on),
        "{menu:?}"
    );
    assert!(menu
        .iter()
        .any(|(l, on)| l == crate::strings::for_you_show_tracks() && *on));
    draw(&mut r, &a, "fy-6-wide-light-smart-off");
    a.menu = None;
    // Its Play button plays the playlist, captioned with its name.
    let _ = a.update(Message::ForYou(Fy::PlayCollection(i, j)));
    assert_eq!(a.playing_from(), "Old favourites");
    // The card opens the playlist's own page.
    let _ = a.update(Message::ForYou(Fy::Card(i, j)));
    assert!(matches!(a.page, Page::Playlist(_)), "{:?}", a.page);
    // A collection whose playlist is gone opens as a list of its own tracks.
    let id = a.x.stores.playlist_list[0].id.clone();
    a.x.stores.delete_playlist(&id, false).expect("deleted");
    let key = format!("collection:{id}");
    let _ = a.update(Message::ForYou(Fy::Chosen(Choice::Open, key)));
    assert!(matches!(a.page, Page::Mix(_)), "{:?}", a.page);
    // All four of the playlist's favourites, gone quiet, are in the row.
    assert_eq!(a.page_songs().len(), 4);
    draw(&mut r, &a, "fy-10-wide-light-collection-page");

    // A new library, nothing heard yet, the analysis under way: the newest additions.
    let mut a = foryou_app(
        &stand("fy7", false),
        &clock,
        true,
        1280.0,
        800.0,
        foryou_tracks(now),
    );
    a.x.analysis.state = lj_app_analysis::State::Running;
    a.x.analysis.total = 66;
    a.x.analysis.done = 18;
    a.x.analysis.eta_minutes = Some(3);
    let page = &a.fy.shown.as_ref().expect("a page").page;
    assert!(page.hero.is_some(), "the newest unheard track leads");
    assert!(page.sections.iter().any(|s| s.kind == K::NeverPlayed));
    draw(&mut r, &a, "fy-7-wide-dark-new-library-analysing");

    // No library: the page asks for a folder, as the other library pages do.
    let a = foryou_app(
        &stand("fy8", false),
        &clock,
        false,
        1280.0,
        800.0,
        Vec::new(),
    );
    draw(&mut r, &a, "fy-8-wide-light-empty-library");

    // Names in Cyrillic and Japanese among the cards (the window's own words are English only),
    // a large window: every row whole.
    let a = foryou_app(
        &stand("fy9", true),
        &clock,
        false,
        1600.0,
        1100.0,
        foryou_tracks(now),
    );
    draw(&mut r, &a, "fy-9-large-light-names");

    for dir in roots {
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// A history that cannot be read makes no page, and the listener is told.
#[test]
fn a_for_you_page_that_cannot_be_built_says_so() {
    let root = std::env::temp_dir().join(format!("lj-fy-unread-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let history = lj_history::files::FileHistoryStore::in_directory(&root.join("data"));
    std::fs::create_dir_all(history.path()).expect("a folder in the history's place");
    let clock = stand_clock();
    let tracks = foryou_tracks(clock.now_ms());
    let a = foryou_app(&root, &clock, false, 1000.0, 700.0, tracks);
    assert!(a.fy.shown.is_none());
    let told = a.x.snack.as_ref().map(|snack| snack.text.as_str());
    assert!(told.is_some_and(|t| t.contains(crate::strings::manage_failed())));
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

/// One that could not be built before it was opened is built, or says so, when it is.
#[test]
fn a_for_you_page_that_failed_out_of_sight_is_tried_again_when_opened() {
    let root = std::env::temp_dir().join(format!("lj-fy-ahead-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let history = lj_history::files::FileHistoryStore::in_directory(&root.join("data"));
    std::fs::create_dir_all(history.path()).expect("a folder in the history's place");
    let clock = stand_clock();
    let (mut a, _) = App::boot(deps(&root));
    a.set_clock(clock.clone());
    let lib = Lib::build(Arc::from(foryou_tracks(clock.now_ms())));
    let _ = a.update(Message::LibraryReady(a.scan_generation, Arc::new(lib)));
    let _ = a.update(Message::Go(Page::Tracks));
    a.foryou_build_now();
    assert!(a.fy.shown.is_none() && a.x.snack.is_none());
    let _ = a.update(Message::Nothing);
    assert!(!a.foryou_building(), "not again out of sight");
    let _ = a.update(Message::Go(Page::ForYou));
    assert!(a.foryou_building());
    a.foryou_build_now();
    let told = a.x.snack.as_ref().map(|snack| snack.text.as_str());
    assert!(told.is_some_and(|t| t.contains(crate::strings::manage_failed())));
    let _ = a.update(Message::Nothing);
    assert!(!a.foryou_building(), "once a visit");
    let _ = a.update(Message::Go(Page::Tracks));
    let _ = a.update(Message::Go(Page::ForYou));
    assert!(a.foryou_building());
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

/// The player's state once `ok` holds of it (or, at the deadline, as it is: the caller's
/// assertion then says what differs).
pub(super) fn player_until(
    app: &App,
    ok: impl Fn(&lj_player::PlayerState) -> bool,
) -> lj_player::PlayerState {
    let until = std::time::Instant::now() + crate::test_wait::SLOW_MACHINE;
    loop {
        let s = app.deps.player.state();
        if ok(&s) || std::time::Instant::now() > until {
            return s;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// Returns once the player has handled every command sent to it before this call. The player
/// takes its commands one after another, so a volume change sent now and seen in its state
/// comes after them; the volume is then put back as it was.
pub(super) fn player_caught_up(app: &App) {
    let was = app.deps.player.state().volume;
    let other = if was > 0.5 { was - 0.25 } else { was + 0.25 };
    for v in [other, was] {
        app.deps.player.send(lj_player::Command::SetVolume(v));
        crate::test_wait::wait_until("the player's turn", crate::test_wait::SLOW_MACHINE, || {
            (app.deps.player.state().volume - v).abs() < 1e-6
        });
    }
}

pub(super) fn queue_ids(s: &lj_player::PlayerState) -> Vec<String> {
    s.queue.iter().map(|t| t.id.0.clone()).collect()
}

/// The plan SMART would send back: these library tracks, numbered.
fn plan_of(app: &App, ids: &[&str]) -> lj_smart_service::PlannedQueue {
    let tracks: Vec<TrackDescriptor> = ids
        .iter()
        .map(|id| {
            TrackDescriptor::from(&app.lib.core[*app.lib.by_id.get(id).expect("a library track")])
        })
        .collect();
    let positions = tracks
        .iter()
        .enumerate()
        .map(|(i, t)| (t.id.clone(), i as i32 + 1))
        .collect();
    lj_smart_service::PlannedQueue {
        tracks,
        positions,
        label: None,
    }
}

/// The page the pictures check is the same at any hour, on the days summer time begins and ends,
/// and in zones far from Europe: the window reads its clock, not the machine's.
#[test]
fn the_for_you_page_is_the_same_at_every_hour_and_in_every_zone() {
    use lj_foryou::ForYouSectionKind as K;
    const HOUR: i64 = 3_600_000;
    let zones = [
        ("CET", cet()),
        (
            "Auckland",
            LocalZone::from_posix_rule("NZST-12NZDT,M9.5.0,M4.1.0/3").expect("a rule"),
        ),
        (
            "Los Angeles",
            LocalZone::from_posix_rule("PST8PDT,M3.2.0,M11.1.0").expect("a rule"),
        ),
        ("UTC", LocalZone::from_posix_rule("UTC0").expect("a rule")),
    ];
    // Midnight UTC of: 16 December 2026; the days summer time began and ended in Europe
    // (29 March, 25 October 2026), in the US (8 March, 1 November 2026) and in New Zealand
    // (5 April, 27 September 2026).
    let days = [
        1_797_379_200_000i64,
        1_774_742_400_000,
        1_792_886_400_000,
        1_772_928_000_000,
        1_793_491_200_000,
        1_775_347_200_000,
        1_790_467_200_000,
    ];
    let root = scratch("fy-hours");
    let mut failures = Vec::new();
    let mut runs = 0;
    for (name, zone) in &zones {
        for day in days {
            // Every hour of the day, and the quarter hours around midnight local time.
            let mut instants: Vec<i64> = (0..24).map(|h| day + h * HOUR).collect();
            let midnight = day - zone.offset_ms(day);
            instants.extend((-4..=4).map(|q| midnight + q * HOUR / 4));
            for now in instants {
                runs += 1;
                let _ = std::fs::remove_dir_all(&root);
                let clock = Clock::pinned(now, zone.clone());
                foryou_history(&root.join("data"), &clock);
                let a = foryou_app(&root, &clock, true, 1280.0, 800.0, foryou_tracks(now));
                let page = &a.fy.shown.as_ref().expect("a page").page;
                let kinds: Vec<K> = page.sections.iter().map(|s| s.kind).collect();
                let hero = page
                    .hero
                    .as_ref()
                    .map(|h| (h.track.id.as_str(), h.resume_at_ms));
                let ok = hero == Some(("talk", Some(17 * 60_000)))
                    && [K::WorthRevisiting, K::OnARoll, K::NeverPlayed]
                        .iter()
                        .all(|k| kinds.contains(k));
                if !ok {
                    failures.push(format!("{name} {now}: hero {hero:?}, rows {kinds:?}"));
                }
            }
        }
    }
    let _ = std::fs::remove_dir_all(&root);
    assert!(
        failures.is_empty(),
        "{} of {runs}:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// The page is built again under an open menu: the menu acts on the collection it was opened on,
/// and on none when that one is gone.
#[test]
fn a_collections_menu_keeps_to_its_collection_when_the_page_changes() {
    use crate::app::foryou::{Fy, Shown};
    use lj_foryou::{ForYouCard, ForYouCollection, ForYouPage, ForYouSection, ForYouSectionKind};
    let clock = stand_clock();
    let root = scratch("foryou-menu");
    let tracks = foryou_tracks(clock.now_ms());
    let mut a = foryou_app(&root, &clock, true, 1280.0, 800.0, tracks);
    let _ = a.update(Message::X(X::SmartEnabled(false)));
    let mix = |a: &App, name: &str, song: usize| {
        let track = lj_smart::TrackDescriptor::new(a.lib.core[song].id.0.clone());
        ForYouCard {
            caption: None,
            collection: Some(ForYouCollection {
                title: name.to_string(),
                tracks: vec![track.clone()],
                playlist_id: None,
                key: format!("mix:{}", track.id),
            }),
            resume_at_ms: None,
            track,
        }
    };
    let (one, two) = (mix(&a, "One", 0), mix(&a, "Two", 1));
    let show = |a: &mut App, cards: Vec<ForYouCard>| {
        let day = a.fy.shown.as_ref().expect("a page").day;
        let section = ForYouSection {
            kind: ForYouSectionKind::Worlds,
            cards,
            daypart: None,
            subject: None,
        };
        let page = ForYouPage {
            hero: None,
            sections: vec![section],
        };
        a.fy.shown = Some(Arc::new(Shown { page, day }));
    };
    // The menu opened on "One", the first card; then the page as `cards` have it.
    let choose = |a: &mut App, label: &str, cards: Vec<ForYouCard>| {
        show(a, vec![one.clone(), two.clone()]);
        let _ = a.update(Message::ForYou(Fy::Context(0, 0, Point::new(400.0, 400.0))));
        let entries = &a.menu.as_ref().expect("the menu").entries;
        let act = entries.iter().find_map(|e| match e {
            Entry::Item(i) if i.label == label => i.action.clone(),
            _ => None,
        });
        show(a, cards);
        let _ = a.update(Message::Act(act.expect("an entry that can be chosen")));
        assert!(a.menu.is_none());
    };
    let (tracks, play) = (
        crate::strings::for_you_show_tracks(),
        crate::strings::play(),
    );

    choose(&mut a, play, vec![two.clone()]);
    assert_eq!(a.playing_from(), "", "gone: nothing plays");
    choose(&mut a, play, vec![two.clone(), one.clone()]);
    assert_eq!(a.playing_from(), "One");
    choose(&mut a, tracks, vec![two.clone()]);
    assert_eq!(a.page, Page::ForYou, "gone: nothing opens");
    choose(&mut a, tracks, vec![two.clone(), one.clone()]);
    let key = one.collection.as_ref().expect("a collection").key.clone();
    assert_eq!(a.page, Page::Mix(key));
    let _ = std::fs::remove_dir_all(&root);
}

/// `ForYouPlaybackTest.kt`'s window side: which start owns the queue when plans come back late.
#[test]
fn a_for_you_start_keeps_only_its_newest_plan() {
    use crate::app::foryou::Fy;
    let clock = stand_clock();
    let now = clock.now_ms();
    let root = scratch("foryou-starts");
    foryou_history(&root.join("data"), &clock);
    let mut a = foryou_app(&root, &clock, true, 1280.0, 800.0, foryou_tracks(now));
    let row: Vec<String> = a
        .foryou_section_songs(0)
        .iter()
        .map(|&s| a.lib.core[s].id.0.clone())
        .collect();
    assert!(row.len() >= 3);
    let extra = ["na0", "na1"];

    // Two quick taps on the same row: the first tap's plan comes back last and is dropped; the
    // second's is appended once.
    let _ = a.update(Message::ForYou(Fy::Card(0, 0)));
    let first = a.newest_launch();
    let _ = a.update(Message::ForYou(Fy::Card(0, 1)));
    let second = a.newest_launch();
    // Both taps' starts are in (this rig plays nothing: the queue is what there is to see).
    player_caught_up(&a);
    assert_eq!(queue_ids(&a.deps.player.state()), row);
    let ids: Arc<[lj_core::TrackId]> = row.iter().map(|i| lj_core::TrackId(i.clone())).collect();
    let _ = a.update(Message::ForYou(Fy::Continuation(
        first,
        ids.clone(),
        Some(plan_of(&a, &["na2", "na3"])),
    )));
    let _ = a.update(Message::ForYou(Fy::Continuation(
        second,
        ids.clone(),
        Some(plan_of(&a, &extra)),
    )));
    let mut want = row.clone();
    want.extend(extra.map(String::from));
    let s = player_until(&a, |s| queue_ids(s) == want);
    assert_eq!(queue_ids(&s), want, "the newest tap's continuation, once");
    let _ = a.update(Message::ForYou(Fy::Continuation(
        second,
        ids.clone(),
        Some(plan_of(&a, &extra)),
    )));
    player_caught_up(&a);
    assert_eq!(queue_ids(&a.deps.player.state()), want);
    assert_eq!(a.playing_from(), crate::strings::tab_for_you());

    // SMART switched off while the continuation plans: nothing is appended.
    let _ = a.update(Message::ForYou(Fy::Card(0, 0)));
    let launch = a.newest_launch();
    let _ = player_until(&a, |s| queue_ids(s) == row);
    let _ = a.update(Message::X(X::SmartEnabled(false)));
    let _ = a.update(Message::ForYou(Fy::Continuation(
        launch,
        ids,
        Some(plan_of(&a, &extra)),
    )));
    player_caught_up(&a);
    assert_eq!(queue_ids(&a.deps.player.state()), row);
    let _ = a.update(Message::X(X::SmartEnabled(true)));

    // A planned start whose plan comes back after a newer For You start, or after the listener
    // started other music, plays nothing; the one still current plays its seed and its plan.
    let seen = a.deps.player.state().user_starts;
    a.ps.user_starts = seen;
    let stale = a.foryou_test_planned(a.newest_launch(), seen.wrapping_sub(1), "f40", None);
    let _ = a.update(Message::ForYou(stale));
    let old = a.foryou_test_planned(a.newest_launch().wrapping_sub(1), seen, "f40", None);
    let _ = a.update(Message::ForYou(old));
    player_caught_up(&a);
    assert_eq!(queue_ids(&a.deps.player.state()), row);
    let current = a.foryou_test_planned(a.newest_launch(), seen, "f40", Some(plan_of(&a, &extra)));
    let _ = a.update(Message::ForYou(current));
    let s = player_until(&a, |s| queue_ids(s) == ["f40", "na0", "na1"]);
    assert_eq!(queue_ids(&s), ["f40", "na0", "na1"]);
    // A planned start the player sees after another start of the listener's is refused there.
    let late = a.foryou_test_planned(a.newest_launch(), seen, "f41", None);
    let _ = a.update(Message::ForYou(late));
    player_caught_up(&a);
    assert_eq!(queue_ids(&a.deps.player.state()), ["f40", "na0", "na1"]);
    let _ = std::fs::remove_dir_all(root);
}

/// The page's cost on the SMART golden stand's libraries (synthetic, licence-clean) with a long
/// synthetic history: `LJ_FORYOU_COST=<stand inputs folder> LJ_FORYOU_TRACKS=<n>` builds a
/// library of `n` tracks (the stand's libraries in turn, repeated under new ids past their
/// 22,669), writes three years of listens, and prints the build's time, the memory it held and
/// the first frame's time (view, layout and the software renderer's drawing). With
/// `LJ_FORYOU_NO_BUILD` it stops before the page is built (the process's peak without it).
#[test]
#[ignore = "a measurement over the stand; run by hand"]
fn the_for_you_page_cost_on_the_stand() {
    use std::time::Instant;
    let Some(stand) = std::env::var_os("LJ_FORYOU_COST").map(PathBuf::from) else {
        return;
    };
    let n: usize = std::env::var("LJ_FORYOU_TRACKS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(3_000);
    let rss_kb = || -> u64 {
        let out = std::process::Command::new("ps")
            .args(["-o", "rss=", "-p", &std::process::id().to_string()])
            .output()
            .expect("ps");
        String::from_utf8_lossy(&out.stdout)
            .trim()
            .parse()
            .unwrap_or(0)
    };
    // The stand's tracks, as the scanner would give them.
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(&stand)
        .expect("the stand")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.join("library.jsonl").is_file())
        .collect();
    dirs.sort();
    let mut base = Vec::new();
    for d in &dirs {
        let text = std::fs::read_to_string(d.join("library.jsonl")).expect("library");
        for line in text.lines() {
            let v: serde_json::Value = serde_json::from_str(line).expect("a track");
            let s = |k: &str| v[k].as_str().map(str::to_string);
            base.push((
                s("id").expect("an id"),
                s("title").unwrap_or_default(),
                s("artist"),
                s("album"),
                s("genre"),
                v["durationMs"].as_u64().unwrap_or(200_000),
                v["year"].as_i64().map(|y| y as i32),
            ));
        }
    }
    let now = Clock::system().now_ms();
    const DAY: i64 = 86_400_000;
    let tracks: Vec<Track> = (0..n)
        .map(|i| {
            let (id, title, artist, album, genre, dur, year) = &base[i % base.len()];
            let round = i / base.len();
            Track {
                id: TrackId(if round == 0 {
                    id.clone()
                } else {
                    format!("{id}-{round}")
                }),
                path: PathBuf::from(format!("/stand/{i}.mp3")),
                title: title.clone(),
                artists: artist.iter().cloned().collect(),
                credit: None,
                album: album.clone(),
                album_artist: None,
                track_number: None,
                disc_number: None,
                year: *year,
                original_year: None,
                genre: genre.clone(),
                duration_ms: *dur,
                file_size: 1,
                // Added over three years, a few each day.
                mtime_ms: now - (i as i64 * 1_097 % 1_095) * DAY,
                added_ms: now - (i as i64 * 1_097 % 1_095) * DAY,
            }
        })
        .collect();
    // Three years of listening: 40 a day, a few hundred favourites most of the time, at the
    // hours of a day, some skipped.
    let root = scratch("foryou-cost");
    let mut seed: u64 = 0x5eed;
    let mut next = move || {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        seed >> 33
    };
    let mut events = Vec::new();
    for day in (0..1_095i64).rev() {
        for k in 0..40 {
            let r = next();
            let pick = if r % 10 < 7 {
                (next() % 400.min(n as u64)) as usize
            } else {
                (next() % n as u64) as usize
            };
            let t = &tracks[pick];
            let at = now - day * DAY - (k * 1_500_000) as i64 - 3_600_000;
            let dur = t.duration_ms as i64;
            let skipped = next() % 8 == 0;
            let played = if skipped { 12_000 } else { dur };
            events.push(lj_history::types::ListenEvent {
                track_id: lj_history::types::TrackId::new(&t.id.0),
                started_at_ms: at,
                played_ms: played,
                track_duration_ms: Some(dur),
                completed: !skipped,
                skipped,
                shuffle_mode: Some(Arc::from("OFF")),
                listened_ms: Some(played),
                origin: None,
                left_at_ms: None,
            });
        }
    }
    events.sort_by_key(|e| e.started_at_ms);
    let listens = events.len();
    lj_history::ListeningHistory::new(lj_history::files::FileHistoryStore::in_directory(
        &root.join("data"),
    ))
    .replace(events)
    .expect("history written");
    let log = std::fs::metadata(
        root.join("data")
            .join(lj_history::files::names::LISTENING_HISTORY),
    )
    .map_or(0, |m| m.len());

    let (mut app, _) = App::boot(deps(&root));
    let lib = Lib::build(Arc::from(tracks));
    let _ = app.update(Message::LibraryReady(app.scan_generation, Arc::new(lib)));
    app.size = Size::new(1280.0, 800.0);
    let _ = app.update(Message::Go(Page::ForYou));
    std::thread::sleep(std::time::Duration::from_millis(300));
    let before = rss_kb();
    // The process's peak without the page, to tell the build's own share by difference.
    if std::env::var_os("LJ_FORYOU_NO_BUILD").is_some() {
        println!("FORYOU_COST tracks={n} no build rss_kb={before}");
        return;
    }
    let mut times = Vec::new();
    for _ in 0..3 {
        let t = Instant::now();
        app.foryou_build_now();
        times.push(t.elapsed().as_secs_f64() * 1_000.0);
    }
    let after = rss_kb();
    let page = &app.fy.shown.as_ref().expect("a page").page;
    let cards: usize = page.sections.iter().map(|s| s.cards.len()).sum();
    let mut r = renderer();
    let t = Instant::now();
    draw(&mut r, &app, "cost-first-frame");
    let first = t.elapsed().as_secs_f64() * 1_000.0;
    let t = Instant::now();
    draw(&mut r, &app, "cost-second-frame");
    let second = t.elapsed().as_secs_f64() * 1_000.0;
    println!(
        "FORYOU_COST tracks={n} listens={listens} log_bytes={log} rows={} cards={cards} \
         build_ms first={:.0} then={:.0},{:.0} rss_before_kb={before} rss_after_kb={after} \
         frame_ms first={first:.0} second={second:.0}",
        page.sections.len(),
        times[0],
        times[1],
        times[2],
    );
    let _ = std::fs::remove_dir_all(root);
}

/// A WAV of `seconds` of silence (16-bit stereo, 44.1 kHz).
pub(super) fn silent_wav(path: &Path, seconds: f32) {
    let frames = (44_100.0 * seconds) as u32;
    let data = frames * 4;
    let mut b = Vec::with_capacity(44 + data as usize);
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + data).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&2u16.to_le_bytes());
    b.extend_from_slice(&44_100u32.to_le_bytes());
    b.extend_from_slice(&(44_100u32 * 4).to_le_bytes());
    b.extend_from_slice(&4u16.to_le_bytes());
    b.extend_from_slice(&16u16.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&data.to_le_bytes());
    b.resize(44 + data as usize, 0);
    std::fs::write(path, b).expect("a WAV written");
}

/// The remark from the real window: the hero said "Never played" over the track it had just
/// started, and F5 changed nothing. A real listen goes through the player (silent output) and
/// its history recorder into the log; F5 then builds the page again, as the phone's pull to
/// refresh does: the track playing is left out of the hero, and once its listen is in the log
/// it is not "never played" any more.
#[test]
fn f5_after_a_real_listen_takes_the_played_track_out_of_the_hero() {
    use crate::app::foryou::Fy;
    use iced::keyboard::key::Named;
    use lj_foryou::ForYouKicker;

    let root = scratch("fy-listen");
    let music = root.join("music");
    std::fs::create_dir_all(&music).expect("music folder");
    let now = Clock::system().now_ms();
    // More tracks than the page leaves out as queued next, so whichever the day's hero is, the
    // page has another to offer once it plays (four were too few on the days the hero was the
    // first of them and the whole library was its queue).
    let count = lj_foryou::inputs::FOR_YOU_QUEUED_EXCLUSION as u32 + 8;
    let tracks: Vec<Track> = (0..count)
        .map(|i| {
            let path = music.join(format!("quiet{i}.wav"));
            silent_wav(&path, 1.5);
            Track {
                id: TrackId(format!("q{i}")),
                path,
                title: format!("Quiet song number {i}"),
                artists: vec![format!("Test artist {i}")],
                credit: None,
                album: Some("Quiet".into()),
                album_artist: None,
                track_number: Some(i + 1),
                disc_number: None,
                year: None,
                original_year: None,
                genre: None,
                duration_ms: 1_500,
                file_size: 1,
                // Newest first, all within the hero's rotation.
                mtime_ms: now - i64::from(i) * 60_000,
                added_ms: now - i64::from(i) * 60_000,
            }
        })
        .collect();
    let (mut a, _) = App::boot(deps(&root));
    let lib = Lib::build(Arc::from(tracks));
    let _ = a.update(Message::LibraryReady(a.scan_generation, Arc::new(lib)));
    a.size = Size::new(1280.0, 800.0);
    // Without SMART the hero plays the library on from itself (no plan to wait for).
    let _ = a.update(Message::X(X::SmartEnabled(false)));
    let _ = a.update(Message::Go(Page::ForYou));
    a.foryou_build_now();
    let hero = |a: &App| {
        let h = a.fy.shown.as_ref().and_then(|s| s.page.hero.clone());
        h.map(|h| (h.track.id, h.kicker))
    };
    let f5 = |a: &mut App| {
        let _ = a.update(Message::Key(
            iced::keyboard::Key::Named(Named::F5),
            iced::keyboard::Modifiers::empty(),
        ));
        assert!(a.foryou_building(), "F5 builds the page again");
        a.foryou_build_now();
    };
    let (first, kicker) = hero(&a).expect("a hero");
    assert_eq!(kicker, ForYouKicker::NeverPlayed);

    // Its Play button: the track plays.
    let _ = a.update(Message::ForYou(Fy::Hero));
    let mut playing = None;
    crate::test_wait::wait_until(
        "the hero's track playing",
        crate::test_wait::SLOW_MACHINE,
        || {
            let s = a.deps.player.state();
            let on = s.playing && s.track.as_ref().is_some_and(|t| t.id.0 == first);
            playing = on.then_some(s);
            on
        },
    );
    let playing = playing.expect("the state that played it");
    let _ = a.update(Message::Player(Box::new(playing)));
    // The page does not regroup by itself while it is read (as on the phone)…
    assert_eq!(hero(&a).map(|h| h.0), Some(first.clone()));
    // …F5 builds it again, without the track that plays.
    f5(&mut a);
    let (second, _) = hero(&a).expect("a hero after F5");
    assert_ne!(
        second, first,
        "the playing track is not offered as the hero"
    );

    // The track plays to its end and the next starts: its listen is in the log.
    let plays_of = |a: &App, id: &str| {
        lj_history::ListeningHistory::new(lj_history::files::FileHistoryStore::in_directory(
            &a.deps.dirs.data,
        ))
        .stats()
        .expect("the log read")
        .iter()
        .find(|(t, _)| t.0.as_ref() == id)
        .map_or(0, |(_, s)| s.plays)
    };
    crate::test_wait::wait_until(
        &format!("a listen of {first} in the log"),
        crate::test_wait::SLOW_MACHINE,
        || plays_of(&a, &first) > 0,
    );
    a.deps.player.send(lj_player::Command::Stop);
    crate::test_wait::wait_until(
        "the player stopping",
        crate::test_wait::SLOW_MACHINE,
        || !a.deps.player.state().playing,
    );
    let stopped = a.deps.player.state();
    let _ = a.update(Message::Player(Box::new(stopped)));
    f5(&mut a);
    let played = |id: &str| plays_of(&a, id) > 0;
    assert!(played(&first), "the listen counted");
    let (third, kicker) = hero(&a).expect("a hero after the listen");
    assert_ne!(third, first);
    if kicker == ForYouKicker::NeverPlayed {
        assert!(!played(&third), "{third} is never played only while it is");
    }
    let _ = std::fs::remove_dir_all(root);
}
