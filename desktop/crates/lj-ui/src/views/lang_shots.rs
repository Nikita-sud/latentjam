// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The window's words drawn offscreen, on both renderers: About with its licence files, and
//! every page in every language.
//!
//! The window is the real one over a player that plays into nothing (no sound device is
//! opened) and an empty data folder. With `LATENTJAM_LANG_SHOTS=<folder>` each picture is also
//! written there as a PNG to look at.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use iced::advanced::layout::{Layout, Limits};
use iced::advanced::renderer::{Headless, Style};
use iced::advanced::widget::Tree;
use iced::{mouse, Color, Pixels, Point, Rectangle, Size};
use lj_core::{AppDirs, Track, TrackId};
use lj_player::{Player, PlayerConfig, PlayerCore};

use crate::app::extra::{Section, X};
use crate::app::library::Lib;
use crate::app::{App, Message, Page};
use crate::settings::ThemePref;
use crate::Deps;

const ENV: &str = "LATENTJAM_LANG_SHOTS";

pub(super) fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("lj-lang-shots-{}-{name}", std::process::id()));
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

/// A small library whose words come in several scripts, as a real one's do.
pub(super) fn tracks() -> Vec<Track> {
    const TITLES: [(&str, &str); 8] = [
        ("Morning Light", "Ada Lumen"),
        ("夜に駆ける", "YOASOBI"),
        ("Кукушка", "Кино"),
        ("بنت الشلبية", "فيروز"),
        ("Dil Se Re", "ए. आर. रहमान"),
        ("밤편지", "아이유"),
        ("月亮代表我的心", "邓丽君"),
        ("Über den Wolken", "Reinhard Mey"),
    ];
    (0..24)
        .map(|i| {
            let (title, artist) = TITLES[i % TITLES.len()];
            Track {
                id: TrackId(format!("t{i:02}")),
                path: PathBuf::from(format!("/music/t{i:02}.flac")),
                title: if i < TITLES.len() {
                    title.to_string()
                } else {
                    format!("{title} {}", i / TITLES.len() + 1)
                },
                artists: vec![artist.to_string()],
                credit: None,
                album: Some(format!("Album {}", i / 6 + 1)),
                album_artist: None,
                track_number: Some(i as u32 % 6 + 1),
                disc_number: None,
                year: Some(2020 + i as i32 % 5),
                original_year: None,
                genre: Some(["Pop", "Rock", "Jazz"][i % 3].to_string()),
                duration_ms: 180_000 + i as u64 * 7_000,
                file_size: 1,
                mtime_ms: 0,
                added_ms: 0,
            }
        })
        .collect()
}

pub(super) fn app(root: &Path, dark: bool, width: f32, height: f32) -> App {
    let (mut app, _) = App::boot(deps(root));
    let lib = Lib::build(Arc::from(tracks()));
    let _ = app.update(Message::LibraryReady(app.scan_generation, Arc::new(lib)));
    let _ = app.update(Message::SetTheme(if dark {
        ThemePref::Dark
    } else {
        ThemePref::Light
    }));
    app.size = Size::new(width, height);
    app
}

/// A headless renderer of this name ("tiny-skia" or "wgpu"); `None` when the computer offers
/// no such device (a graphics card is not always there for tests).
pub(super) fn renderer(backend: &str) -> Option<iced::Renderer> {
    iced::advanced::graphics::text::font_system()
        .write()
        .expect("font system")
        .load_font(std::borrow::Cow::Borrowed(crate::ROBOTO));
    iced::futures::executor::block_on(<iced::Renderer as Headless>::new(
        crate::theme::REGULAR,
        Pixels(14.0),
        Some(backend),
    ))
}

/// Draws the window, the pointer resting at `at` past a tooltip's delay when given; writes the
/// picture to `<LATENTJAM_LANG_SHOTS>/<name>.png` when asked. Answers whether an overlay (a
/// tooltip) was drawn, and the pixels.
pub(super) fn render(
    r: &mut iced::Renderer,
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
        .layout(&mut tree, r, &Limits::new(Size::ZERO, window));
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
                r,
                &mut clipboard::Null,
                &mut shell,
                &viewport,
            );
            std::thread::sleep(std::time::Duration::from_millis(
                crate::theme::motion::TOOLTIP_MS + 50,
            ));
        }
    }
    iced::advanced::Renderer::reset(r, viewport);
    let style = Style {
        text_color: Color::WHITE,
    };
    root.as_widget().draw(
        &tree,
        r,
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
        r,
        &viewport,
        iced::Vector::ZERO,
    ) {
        let node = overlay.as_overlay_mut().layout(r, window);
        iced::advanced::Renderer::with_layer(r, viewport, |r| {
            overlay
                .as_overlay()
                .draw(r, &iced::Theme::Dark, &style, Layout::new(&node), cursor);
        });
        over = true;
    }
    let physical = Size::new(window.width as u32, window.height as u32);
    let rgba = r.screenshot(physical, 1.0, Color::BLACK);
    if let Some(dir) = std::env::var_os(ENV) {
        let dir = PathBuf::from(dir);
        std::fs::create_dir_all(&dir).expect("pictures folder");
        image::RgbaImage::from_raw(physical.width, physical.height, rgba.clone())
            .expect("a whole picture")
            .save(dir.join(format!("{name}.png")))
            .expect("picture written");
    }
    (over, rgba)
}

/// About lists the licence files as buttons: those this copy has open their file (here, a run
/// from the repository: the repository's copies), the Rust standard library's notices, which
/// only a package has, are shown off with a tooltip saying why.
#[test]
fn about_opens_the_licence_files_this_copy_has() {
    use lj_platform::docs::Doc;
    let root = scratch("about");
    let mut a = app(&root, true, 1280.0, 900.0);
    let _ = a.update(Message::Go(Page::Settings));
    let _ = a.update(Message::X(X::Section(Section::About)));
    let have: Vec<bool> = a.x.docs.iter().map(Option::is_some).collect();
    assert_eq!(have, [true, true, true, false, true], "{:?}", a.x.docs);
    for (doc, path) in Doc::ALL.iter().zip(&a.x.docs) {
        if let Some(p) = path {
            assert!(p.is_file(), "{doc:?}: {}", p.display());
        }
    }
    // A file this copy lacks opens nothing.
    let _ = a.update(Message::X(X::OpenDoc(3)));
    for backend in ["tiny-skia", "wgpu"] {
        let Some(mut r) = renderer(backend) else {
            continue;
        };
        let (_, plain) = render(&mut r, &a, &format!("about-{backend}"), None);
        assert!(plain.iter().any(|&b| b != 0));
        // The button that is off says why (its place read off the picture).
        let (over, _) = render(
            &mut r,
            &a,
            &format!("about-missing-tooltip-{backend}"),
            Some(Point::new(1016.0, 307.0)),
        );
        assert!(over, "the missing file's button says why");
    }
    let _ = std::fs::remove_dir_all(&root);
}

/// About's "Show log" with nothing to show, and with a file manager that does not open: both
/// are said. The system's file manager is not asked: this run has no log and no folder of one.
#[test]
fn about_says_when_there_is_no_log_to_show() {
    use crate::app::extra::LogTrouble;
    use crate::strings as s;
    let root = scratch("log");
    let mut a = app(&root, true, 1280.0, 900.0);
    let task = a.update(Message::X(X::ShowLog));
    let mut stream = iced_runtime::task::into_stream(task).expect("a task");
    let told = iced::futures::executor::block_on(async {
        use iced::futures::StreamExt;
        while let Some(action) = stream.next().await {
            if let iced_runtime::Action::Output(m) = action {
                return Some(m);
            }
        }
        None
    })
    .expect("an answer");
    assert!(
        matches!(told, Message::X(X::LogNotShown(LogTrouble::Missing))),
        "{told:?}"
    );
    let said = |a: &App| a.x.snack.as_ref().map(|n| n.text.clone());
    let _ = a.update(told);
    assert_eq!(said(&a).as_deref(), Some(s::log_missing()));
    let place = PathBuf::from("somewhere").join("latentjam.log");
    let _ = a.update(Message::X(X::LogNotShown(LogTrouble::NotOpened(
        place.clone(),
    ))));
    let words = said(&a).expect("words");
    assert!(words.contains(&*place.to_string_lossy()), "{words}");
    let _ = std::fs::remove_dir_all(&root);
}

/// The window in every language the phone speaks, and in the pseudo-locale whose every text is
/// half as long again: the For You page, the Tracks page with its sidebar, Settings (Appearance
/// with the language choice, SMART), a dialog, the Map page (before its map; the map itself is
/// in `map_shots`) and Statistics, at the default size and at a narrow one. The pictures are for
/// looking at; the test checks that every page of every language draws. The languages are drawn
/// side by side, each on its own thread (each thread speaks its own language in a test).
///
/// Without `LATENTJAM_LANG_SHOTS` only the software renderer draws; with it, the GPU one too.
#[test]
fn every_language_draws_the_main_pages() {
    use crate::i18n::Lang;
    let mut langs: Vec<(String, Lang, bool)> = Lang::ALL
        .into_iter()
        .map(|l| (l.code().to_string(), l, false))
        .collect();
    langs.push(("pseudo".to_string(), Lang::En, true));
    let threads = std::thread::available_parallelism()
        .map_or(4, |n| n.get())
        .clamp(1, 6);
    let mut groups: Vec<Vec<(String, Lang, bool)>> = vec![Vec::new(); threads];
    for (i, l) in langs.into_iter().enumerate() {
        groups[i % threads].push(l);
    }
    let handles: Vec<_> = groups
        .into_iter()
        .enumerate()
        .map(|(n, group)| std::thread::spawn(move || draw_languages(n, group)))
        .collect();
    for h in handles {
        h.join().expect("a language's pages drew");
    }
}

fn draw_languages(n: usize, langs: Vec<(String, crate::i18n::Lang, bool)>) {
    use super::smart_shots::{foryou_history, foryou_tracks, stand_clock};
    use crate::i18n;
    let both = std::env::var_os(ENV).is_some();
    let clock = stand_clock();
    let root = scratch(&format!("langs-{n}"));
    foryou_history(&root.join("data"), &clock);
    let (mut a, _) = App::boot(deps(&root));
    a.set_clock(clock.clone());
    let lib = Lib::build(Arc::from(foryou_tracks(clock.now_ms())));
    let _ = a.update(Message::LibraryReady(a.scan_generation, Arc::new(lib)));
    let _ = a.update(Message::SetTheme(ThemePref::Dark));
    let backends: &[&str] = if both {
        &["tiny-skia", "wgpu"]
    } else {
        &["tiny-skia"]
    };
    for backend in backends {
        let Some(mut r) = renderer(backend) else {
            continue;
        };
        for (code, l, pseudo) in &langs {
            let _ = a.update(Message::SetLanguage(Some(*l)));
            assert_eq!(i18n::lang(), *l, "{code}");
            i18n::set_pseudo(*pseudo);
            crate::fonts::install(*l, &[]);
            for (w, h) in [(1280.0, 800.0), (900.0, 640.0)] {
                a.size = Size::new(w, h);
                let size = if w > 1000.0 { "" } else { "-narrow" };
                let mut shot = |a: &mut App, page: &str| {
                    let name = format!("{code}-{page}{size}-{backend}");
                    let (_, px) = render(&mut r, a, &name, None);
                    assert!(px.iter().any(|&b| b != 0), "{name}");
                };
                let _ = a.update(Message::Go(Page::ForYou));
                a.foryou_build_now();
                shot(&mut a, "foryou");
                let _ = a.update(Message::Go(Page::Tracks));
                shot(&mut a, "tracks");
                let _ = a.update(Message::Go(Page::Settings));
                let _ = a.update(Message::X(X::Section(Section::Appearance)));
                shot(&mut a, "settings");
                let _ = a.update(Message::X(X::Section(Section::Smart)));
                shot(&mut a, "settings-smart");
                let _ = a.update(Message::X(X::HowSmart));
                shot(&mut a, "dialog");
                a.x.dialog = None;
                let _ = a.update(Message::Go(Page::Map));
                shot(&mut a, "map");
                let _ = a.update(Message::Go(Page::Statistics));
                a.load_stats_now();
                shot(&mut a, "stats");
            }
            i18n::set_pseudo(false);
        }
    }
    let _ = std::fs::remove_dir_all(&root);
}

/// The language chosen in Settings is kept as its tag ("System default" as "system") and is
/// the window's at once.
#[test]
fn the_chosen_language_is_kept_and_spoken_at_once() {
    use crate::i18n::{self, Lang};
    let root = scratch("choice");
    let mut a = app(&root, true, 1280.0, 800.0);
    assert_eq!(a.settings.language, "system");
    assert_eq!(i18n::lang(), Lang::En);
    let _ = a.update(Message::SetLanguage(Some(Lang::PtBr)));
    assert_eq!(a.settings.language, "pt-BR");
    assert_eq!(i18n::lang(), Lang::PtBr);
    assert_eq!(crate::strings::tab_tracks(), "Músicas");
    let kept: crate::settings::Settings =
        serde_json::from_slice(&serde_json::to_vec(&a.settings).expect("written")).expect("read");
    assert_eq!(kept.language, "pt-BR");
    let _ = a.update(Message::SetLanguage(None));
    assert_eq!(a.settings.language, "system");
    assert_eq!(i18n::lang(), Lang::En);
    let _ = std::fs::remove_dir_all(&root);
}

/// Every menu, in every language, is wide enough for each of its items whole (the
/// phone's menus size to their content): the track and queue menus with their submenus, the
/// player's ⋮, the mode button's, the sort menus of Tracks and Albums, an album's ⋮ and a For
/// You card's, at the default window and a narrow one. Each item is measured as the menu draws
/// it (icon, words, and the chevron, check or key hint) against the width the menu opens at,
/// and no menu needs the window's cap, under which words would end in "…".
#[test]
fn every_menu_shows_every_item_whole_in_every_language() {
    use super::smart_shots::{foryou_history, foryou_tracks, stand_clock};
    use crate::app::{MenuKind, RowEvent, SUBMENU_MIN};
    use crate::i18n::{self, Lang};
    use crate::theme::size::MENU_PAD;
    use crate::ui::menu::{self, Entry, MARGIN};
    use lj_player::{ShuffleMode, TrackDescriptor};
    // The fonts the menus are drawn in, and the pictures (with `LATENTJAM_LANG_SHOTS`).
    let mut r = renderer("tiny-skia").expect("the software renderer");
    let clock = stand_clock();
    let root = scratch("menus");
    foryou_history(&root.join("data"), &clock);
    let (mut a, _) = App::boot(deps(&root));
    a.set_clock(clock.clone());
    let tracks = foryou_tracks(clock.now_ms());
    let lib = Lib::build(Arc::from(tracks.clone()));
    let _ = a.update(Message::LibraryReady(a.scan_generation, Arc::new(lib)));
    let queue: Vec<TrackDescriptor> = tracks[..6].iter().map(TrackDescriptor::from).collect();
    a.ps.track = Some(queue[0].clone());
    a.ps.queue = Arc::from(queue);
    a.ps.queue_index = 0;
    a.ps.shuffle_mode = ShuffleMode::Smart;
    a.ps.smart_available = true;
    let album = a.lib.album_key(0).expect("an album");
    let anchor = Rectangle::new(Point::new(600.0, 60.0), Size::new(40.0, 40.0));
    let mut checked = 0usize;
    let mut widest = (0.0f32, String::new());
    // The old fixed width of the track menu, which cut the Russian "don't recommend" item.
    let mut over_old = Vec::new();
    for l in Lang::ALL {
        let _ = a.update(Message::SetLanguage(Some(l)));
        assert_eq!(i18n::lang(), l);
        crate::fonts::install(l, &[]);
        for (w, h) in [(1280.0, 800.0), (900.0, 640.0)] {
            a.size = Size::new(w, h);
            let mut menus: Vec<(&str, Option<crate::app::OpenMenu>)> = Vec::new();
            let mut open = |a: &mut App, name: &'static str, m: Message| {
                a.menu = None;
                let _ = a.update(m);
                menus.push((name, a.menu.take()));
            };
            let _ = a.update(Message::Go(Page::Tracks));
            open(
                &mut a,
                "track",
                Message::Row(RowEvent::Context(1, Point::new(300.0, 200.0))),
            );
            open(&mut a, "sort-tracks", Message::Menu(MenuKind::Sort, anchor));
            open(&mut a, "player", Message::Menu(MenuKind::Player, anchor));
            open(&mut a, "mode", Message::Menu(MenuKind::Mode, anchor));
            open(
                &mut a,
                "queue",
                Message::Queue(crate::app::QueueEvent::Context(1, Point::new(900.0, 300.0))),
            );
            let _ = a.update(Message::Go(Page::Albums));
            open(&mut a, "sort-albums", Message::Menu(MenuKind::Sort, anchor));
            let _ = a.update(Message::Go(Page::Album(album.clone())));
            open(&mut a, "album", Message::Menu(MenuKind::Album, anchor));
            let _ = a.update(Message::Go(Page::ForYou));
            a.foryou_build_now();
            open(
                &mut a,
                "for-you-card",
                Message::ForYou(crate::app::foryou::Fy::Context(
                    1,
                    0,
                    Point::new(300.0, 300.0),
                )),
            );
            if w > 1000.0 && matches!(l, Lang::Ru | Lang::De) {
                let _ = a.update(Message::Go(Page::Tracks));
                let _ = a.update(Message::Row(RowEvent::Context(1, Point::new(300.0, 200.0))));
                let _ = render(&mut r, &a, &format!("menu-track-{}", l.code()), None);
                a.menu = None;
            }
            for (name, m) in menus {
                let m = m.unwrap_or_else(|| panic!("{}: the {name} menu opened", l.code()));
                let cap = w - 2.0 * MARGIN;
                assert!(
                    m.width < cap,
                    "{} {name}: {} needs the window's cap",
                    l.code(),
                    m.width
                );
                let mut judge = |entries: &[Entry<crate::app::Act>], width: f32, what: &str| {
                    for e in entries {
                        if let Entry::Item(item) = e {
                            let need = menu::item_width(item) + 2.0 * MENU_PAD + 2.0;
                            assert!(
                                need <= width + 0.01,
                                "{} {what}: \"{}\" needs {need} of {width}",
                                l.code(),
                                item.label
                            );
                            if need > widest.0 {
                                widest = (need, format!("{} {what}: {}", l.code(), item.label));
                            }
                            if name == "track" && need > 260.0 {
                                over_old.push(format!("{}: {}", l.code(), item.label));
                            }
                            checked += 1;
                        }
                    }
                };
                judge(&m.entries, m.width, name);
                for e in &m.entries {
                    if let Entry::Item(item) = e {
                        if let Some(sub) = &item.submenu {
                            let sw = menu::width(sub, SUBMENU_MIN, w);
                            assert!(sw < cap, "{} {name} submenu needs the cap", l.code());
                            judge(sub, sw, "submenu");
                        }
                    }
                }
            }
        }
    }
    let _ = a.update(Message::SetLanguage(None));
    eprintln!(
        "{checked} items checked; the widest: {} ({})",
        widest.1, widest.0
    );
    assert!(checked > 1_000, "{checked}");
    assert!(
        over_old.iter().any(|s| s.starts_with("ru:")),
        "the Russian track menu outgrew its old 260 px: {over_old:?}"
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// Tooltips cover nothing they should not: the player bar's ⋮ shows "More actions" above itself,
/// but not while its own menu is open there (no tooltip shows while a menu is open); a page's
/// key is a chip inside its sidebar item while the pointer is on it, not a tooltip over the page
/// (where it lay over the Statistics figures); a header's ⋮ says what it is below itself, clear
/// of the title bar.
#[test]
fn tooltips_stay_off_open_menus_and_the_page() {
    use crate::app::MenuKind;
    let root = scratch("tooltips");
    let mut a = app(&root, true, 1280.0, 800.0);
    let playing: Vec<lj_player::TrackDescriptor> = tracks()[..3]
        .iter()
        .map(lj_player::TrackDescriptor::from)
        .collect();
    a.ps.track = Some(playing[0].clone());
    a.ps.queue = Arc::from(playing);
    a.ps.queue_index = 0;
    a.ps.duration_ms = 180_000;
    let mut r = renderer("tiny-skia").expect("the software renderer");
    // The bar's ⋮ (its place read off the picture).
    let more = Point::new(1239.0, 767.0);
    let (over, _) = render(&mut r, &a, "tip-bar-more", Some(more));
    assert!(over, "the ⋮ says what it is");
    let anchor = Rectangle::new(Point::new(1221.0, 749.0), Size::new(36.0, 36.0));
    let _ = a.update(Message::Menu(MenuKind::Player, anchor));
    assert!(a.menu.is_some());
    let (over, _) = render(&mut r, &a, "tip-bar-more-menu-open", Some(more));
    assert!(!over, "no tooltip over the open menu");
    a.menu = None;
    // Statistics, the pointer on its sidebar item: the key is in the item, no tooltip.
    let _ = a.update(Message::Go(Page::Statistics));
    a.load_stats_now();
    let (over, _) = render(
        &mut r,
        &a,
        "tip-sidebar-statistics",
        Some(Point::new(90.0, 432.0)),
    );
    assert!(
        !over,
        "the key is a chip in the item, not a tooltip over the page"
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// A Matroska file's tags in the tag sheet: shown, every field read only, Save off, and the
/// phone's words for a kind of file LatentJam does not edit; Information names the container.
#[test]
fn the_tag_sheet_shows_matroska_tags_read_only() {
    use crate::app::extra::Dialog;
    use crate::app::tagform::{self, Field, TagForm};
    use lj_mkv::mux::{mux, MuxPacket, MuxTag, MuxTrack, Options};
    let root = scratch("mkv-tags");
    let path = root.join("song.mka");
    let packets: Vec<MuxPacket> = (0..50)
        .map(|i| MuxPacket {
            ts_ns: i * 20_000_000,
            data: vec![0xFC, 1, 2],
            discard_padding_ns: 0,
        })
        .collect();
    let file = mux(
        &MuxTrack::audio("A_OPUS", Vec::new(), 48000.0, 2),
        &packets,
        &Options {
            tags: vec![MuxTag::new(
                Some(50),
                &[
                    ("TITLE", "Morning Light"),
                    ("ARTIST", "Ada Lumen"),
                    ("ALBUM", "Album 1"),
                    ("DATE", "2021"),
                    ("PART_NUMBER", "4"),
                ],
            )],
            ..Options::default()
        },
    );
    std::fs::write(&path, file).expect("file written");
    let snap = tagform::read(&path).expect("read");
    let mut form = TagForm::new(path.clone(), "t00".into(), &snap);
    assert_eq!(form.get(Field::Title), "Morning Light");
    assert_eq!(form.get(Field::Track), "4");
    assert_eq!(form.refused, Some(crate::strings::tag_unsupported()));
    form.set(Field::Title, "Changed".into());
    assert!(!form.can_save(), "Matroska is never saved");
    form.set(Field::Title, "Morning Light".into());
    let mut a = app(&root, true, 1280.0, 800.0);
    let error = form.refused.map(str::to_string);
    a.x.dialog = Some(Dialog::Tags {
        song: Arc::new(a.lib.core[0].clone()),
        form: Some(Box::new(form)),
        error,
        saving: false,
        discard: false,
    });
    let mut r = renderer("tiny-skia").expect("the software renderer");
    let (_, px) = render(&mut r, &a, "tags-matroska-read-only", None);
    assert!(px.iter().any(|&b| b != 0));
    let _ = std::fs::remove_dir_all(&root);
}

/// "Import M3U": the report comes first (found lines, and each line that found nothing with its
/// reason), nothing is written until a choice; a new playlist keeps the file's order, Favorites
/// gets the found tracks; files that cannot be read or hold nothing are counted as skipped.
/// "Export as M3U" writes absolute rows by default, relative ones when asked, and both read back.
#[test]
fn m3u_files_are_reported_then_imported_and_exported() {
    use crate::app::extra::Dialog;
    use crate::app::m3u::{read_files, split_playlists, write_file, Export, M3};
    let root = scratch("m3u");
    let mix = root.join("Road mix.m3u8");
    std::fs::write(
        &mix,
        "#EXTM3U\n/music/t03.flac\n/music/t00.flac\n/music/missing.flac\n\
         http://radio.example/stream\n/music/t03.flac\n",
    )
    .unwrap();
    let empty = root.join("empty.m3u");
    std::fs::write(&empty, "#EXTM3U\n").unwrap();
    let gone = root.join("gone.m3u");
    let mut a = app(&root, true, 1280.0, 800.0);

    // Opened with the program at its start: the library is not read yet, so the file waits
    // for it instead of being reported against nothing.
    {
        let lib = std::mem::take(&mut a.lib);
        let generation = a.scan_generation;
        a.scanning = Some(Default::default());
        let _ = a.update(Message::M3u(M3::Open(vec![mix.clone()])));
        assert_eq!(a.x.m3u_waiting, std::slice::from_ref(&mix));
        assert!(a.x.dialog.is_none());
        let _ = a.update(Message::LibraryReady(generation, lib));
        assert!(a.scanning.is_none());
        assert!(a.x.m3u_waiting.is_empty(), "taken once the library is here");
        // A later scan may bring the songs of a folder just added: the file waits for it too.
        a.scanning = Some(Default::default());
        let _ = a.update(Message::M3u(M3::Open(vec![mix.clone()])));
        assert_eq!(a.x.m3u_waiting, std::slice::from_ref(&mix));
        a.x.m3u_waiting.clear();
        a.scanning = None;
    }

    let offer = read_files(std::slice::from_ref(&mix), &a.lib.tracks);
    assert_eq!((offer.matched_count(), offer.entry_count()), (3, 5));
    assert_eq!(offer.title(), "Road mix");
    assert_eq!(offer.found_line(), "Found 3 of 5 tracks");
    let r = offer.files[0].report.as_ref().unwrap();
    assert_eq!(r.unresolved.len(), 1);
    assert_eq!(r.unsupported.len(), 1);
    let _ = a.update(Message::M3u(M3::Read(Arc::new(offer))));
    assert!(matches!(a.x.dialog, Some(Dialog::M3u(_))));
    // Nothing is written before the choice.
    assert!(a.x.stores.playlist_list.is_empty());
    let mut r = renderer("tiny-skia").expect("the software renderer");
    let (_, px) = render(&mut r, &a, "m3u-report", None);
    assert!(px.iter().any(|&b| b != 0));
    let _ = a.update(Message::M3u(M3::NewPlaylists));
    assert!(a.x.dialog.is_none());
    let made = &a.x.stores.playlist_list;
    assert_eq!(made.len(), 1);
    assert_eq!(made[0].name, "Road mix");
    assert_eq!(
        made[0].track_ids,
        ["t03", "t00"],
        "the file's order, each once"
    );
    assert_eq!(
        a.x.snack.as_ref().map(|s| s.text.as_str()),
        Some("Imported 3 of 5 tracks")
    );

    // Several files: one that holds nothing and one that is gone are counted, not offered.
    let offer = read_files(&[mix.clone(), empty, gone], &a.lib.tracks);
    assert_eq!(offer.skipped(), 2);
    // As on the phone: the files left out are counted, so one file is offered.
    assert_eq!(offer.title(), "Road mix");
    assert_eq!(
        offer.found_line(),
        "Found 3 of 5 tracks \u{b7} 2 files skipped"
    );
    assert_eq!(offer.playlists().len(), 1);
    let _ = a.update(Message::M3u(M3::Read(Arc::new(offer))));
    let (_, _) = render(&mut r, &a, "m3u-report-several", None);
    let _ = a.update(Message::M3u(M3::Favorites));
    let copy = root.join("Copy.m3u");
    std::fs::copy(&mix, &copy).unwrap();
    let two = read_files(&[mix.clone(), copy], &a.lib.tracks);
    assert_eq!(
        (two.title(), two.playlists().len()),
        ("2 playlists".to_string(), 2)
    );
    assert!(a.x.stores.is_favorite("t03") && a.x.stores.is_favorite("t00"));
    assert_eq!(
        a.x.stores.playlist_list.len(),
        1,
        "Favorites makes no playlist"
    );

    // Export: absolute rows by default, in the playlist's order; relative ones read back too.
    let tracks: Vec<lj_library::Track> = ["t03", "t00"]
        .iter()
        .map(|id| a.lib.tracks[*a.lib.by_id.get(id).unwrap()].clone())
        .collect();
    // A relative row needs a folder in common: the same tracks, kept beside the playlist.
    let beside: Vec<lj_library::Track> = tracks
        .iter()
        .map(|t| {
            let mut t = (**t).clone();
            t.folder_path = Some(root.join("music").to_string_lossy().into_owned());
            Arc::new(t)
        })
        .collect();
    for relative in [false, true] {
        let out = root.join("lists").join(format!("out-{relative}.m3u8"));
        std::fs::create_dir_all(out.parent().unwrap()).unwrap();
        let tracks = if relative { &beside } else { &tracks };
        let export = Export {
            name: "Road mix".into(),
            file_name: lj_library::m3u::export_file_name("Road mix"),
            tracks: tracks.clone(),
            left_out: 0,
            relative,
        };
        assert_eq!(export.file_name, "Road mix.m3u8");
        assert_eq!(
            write_file(&export, &out).as_deref(),
            Ok(out.file_name().unwrap().to_str().unwrap())
        );
        let text = std::fs::read_to_string(&out).unwrap();
        assert!(text.starts_with("#EXTM3U\n#PLAYLIST:Road mix\n"), "{text}");
        let rows: Vec<&str> = text.lines().filter(|l| !l.starts_with('#')).collect();
        if relative {
            assert_eq!(rows, ["../music/t03.flac", "../music/t00.flac"]);
        } else {
            assert_eq!(rows, ["/music/t03.flac", "/music/t00.flac"]);
        }
        let back = read_files(&[out], tracks);
        assert_eq!(back.matched(), ["t03", "t00"], "{relative}: {text}");
    }

    // Dropped or opened files: playlists are imported, the rest played.
    let song = root.join("song.flac");
    std::fs::write(&song, b"x").unwrap();
    let (lists, rest) = split_playlists(vec![song.clone(), mix.clone()]);
    assert_eq!((lists, rest), (vec![mix.clone()], vec![song]));
    assert!(crate::is_playlist_file(&mix));
    let _ = std::fs::remove_dir_all(&root);
}

/// "Export as M3U" of the favourites while their file cannot be read writes no file (an empty
/// playlist would pass for the listener's hearts): it says why instead. Once the file reads
/// again the export goes ahead from what it holds.
#[test]
fn favourites_that_cannot_be_read_are_not_exported_as_an_empty_playlist() {
    use crate::app::m3u::M3;
    let root = scratch("m3u-unread");
    let favorites = root.join("data").join(lj_history::files::names::FAVORITES);
    let playlists = root.join("data").join("playlists.txt");
    // A folder where the file is: its read fails (not "missing") on every system.
    std::fs::create_dir_all(&favorites).unwrap();
    std::fs::create_dir_all(&playlists).unwrap();
    let mut a = app(&root, true, 1280.0, 800.0);
    assert!(!a.x.stores.favorites_known && !a.x.stores.playlists_known);
    let _ = a.update(Message::M3u(M3::Export(None)));
    assert_eq!(
        a.x.snack.as_ref().map(|s| s.text.as_str()),
        Some(crate::strings::export_list_unreadable())
    );
    // The same for a playlist export while the playlists cannot be read.
    a.x.snack = None;
    let _ = a.update(Message::M3u(M3::Export(Some("p1".into()))));
    assert_eq!(
        a.x.snack.as_ref().map(|s| s.text.as_str()),
        Some(crate::strings::export_list_unreadable())
    );
    // The favourites read again: the export goes on to the save dialog, without that message.
    a.x.snack = None;
    std::fs::remove_dir(&favorites).unwrap();
    std::fs::write(&favorites, "t00\n").unwrap();
    let _ = a.update(Message::M3u(M3::Export(None)));
    assert!(a.x.stores.favorites_known);
    assert_eq!(a.x.stores.favorite_list, ["t00"]);
    assert!(a.x.snack.is_none());
    let _ = std::fs::remove_dir_all(&root);
}
