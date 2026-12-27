// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The Map page drawn offscreen: every state the page can be in, the map wide and narrow, light
//! and dark, a lens, the region list, a hovered track, a zoomed view, a small library and a large
//! one; and what a frame of it costs on each renderer.
//!
//! The window is the real one over a player that plays into nothing (no sound device is opened)
//! and an empty data folder; the map is a synthetic library unless the SMART stand folder is
//! there, whose eclectic library is then laid out as the map service lays a library out (the
//! layout is kept beside the pictures, so it is computed once). The tests check what the page
//! offers and that a still map does no work; with `LATENTJAM_MAP_SHOTS=<folder>` they also
//! write each picture there as a PNG, and measure frames.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use iced::advanced::layout::{Layout, Limits};
use iced::advanced::renderer::{Headless, Style};
use iced::advanced::widget::Tree;
use iced::{mouse, Color, Pixels, Point, Rectangle, Size};
use lj_core::{AppDirs, Track, TrackId};
use lj_history::files::FileHistoryStore;
use lj_history::types::{ListenEvent, TrackId as HistoryId};
use lj_player::{Player, PlayerConfig, PlayerCore};
use lj_smart::cluster::{LibraryWorld, LibraryWorldNameSource};
use lj_smart::TrackDescriptor;
use lj_smart_service::map::{MapLayout, MapPhase, MapSnapshot};

use crate::app::library::Lib;
use crate::app::map::lens::MapLens;
use crate::app::map::raster;
use crate::app::map::view::Viewport;
use crate::app::map::{mp, Mp};
use crate::app::{App, Message, Page};
use crate::settings::ThemePref;
use crate::ui::menu::Entry;
use crate::Deps;

const ENV: &str = "LATENTJAM_MAP_SHOTS";

fn out_dir() -> Option<PathBuf> {
    std::env::var_os(ENV).map(PathBuf::from)
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("lj-map-shots-{}-{name}", std::process::id()));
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

// ----- the libraries -----

/// A library laid out: its tracks, the layout's points, the regions.
#[derive(Clone)]
pub(super) struct Stand {
    tracks: Vec<TrackDescriptor>,
    ids: Vec<String>,
    xy: Vec<[f32; 2]>,
    worlds: Vec<LibraryWorld>,
}

/// xorshift64*: deterministic, no crate.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn unit(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32
    }

    fn gauss(&mut self) -> f32 {
        let u = self.unit().max(1e-7);
        let v = self.unit();
        (-2.0 * u.ln()).sqrt() * (std::f32::consts::TAU * v).cos()
    }
}

const GENRES: [&str; 14] = [
    "Ambient",
    "Indie Rock",
    "Jazz",
    "Techno",
    "Hip Hop",
    "Folk",
    "Classical",
    "Synth-pop",
    "Metal",
    "Soul",
    "Reggae",
    "Lo-fi",
    "House",
    "Blues",
];

const ARTISTS: [&str; 9] = [
    "Ada Lumen",
    "The Quiet Hours",
    "Mirelle",
    "North Atlas",
    "Paper Kites Ensemble",
    "Vey",
    "Halcyon Drift",
    "Oro & the Tides",
    "Kestrel",
];

/// `n` tracks in clusters of different spread and weight, a few left outside every region.
pub(super) fn synthetic(n: usize, regions: usize, seed: u64) -> Stand {
    let mut rng = Rng(seed);
    let k = regions.min(GENRES.len());
    let centres: Vec<(f32, f32, f32)> = (0..k)
        .map(|_| {
            (
                0.08 + rng.unit() * 0.84,
                0.08 + rng.unit() * 0.84,
                0.025 + rng.unit() * 0.06,
            )
        })
        .collect();
    let weights: Vec<f32> = (0..k).map(|_| 0.3 + rng.unit()).collect();
    let total: f32 = weights.iter().sum();
    let mut tracks = Vec::with_capacity(n);
    let mut xy = Vec::with_capacity(n);
    let mut members: Vec<Vec<TrackDescriptor>> = vec![Vec::new(); k];
    for i in 0..n {
        let mut pick = rng.unit() * total;
        let mut c = 0;
        while c + 1 < k && pick > weights[c] {
            pick -= weights[c];
            c += 1;
        }
        let (cx, cy, spread) = centres[c];
        let x = (cx + rng.gauss() * spread).clamp(0.0, 1.0);
        let y = (cy + rng.gauss() * spread).clamp(0.0, 1.0);
        let t = TrackDescriptor {
            title: Some(format!("{} study no. {}", GENRES[c], i + 1)),
            artist: Some(ARTISTS[(i * 7 + c) % ARTISTS.len()].to_string()),
            album: Some(format!("{} sessions", GENRES[c])),
            genre: Some(GENRES[c].to_string()),
            duration_ms: Some(150_000 + (i as i64 % 90) * 2_000),
            ..TrackDescriptor::new(format!("s{i:05}"))
        };
        // One in twenty-five is left to no region (the phone's unclaimed dots).
        if rng.unit() > 0.04 {
            members[c].push(t.clone());
        }
        xy.push([x, y]);
        tracks.push(t);
    }
    let worlds = members
        .into_iter()
        .enumerate()
        .filter(|(_, m)| !m.is_empty())
        .map(|(c, m)| LibraryWorld::new(GENRES[c], m).with_source(LibraryWorldNameSource::Genre))
        .collect();
    Stand {
        ids: tracks.iter().map(|t| t.id.clone()).collect(),
        tracks,
        xy,
        worlds,
    }
}

/// The stand's eclectic library (3,030 tracks), laid out and grouped as the map service does;
/// `None` without the stand folder. The layout is kept in `cache` once computed.
fn eclectic(cache: Option<&Path>) -> Option<Stand> {
    use lj_analysis::index::VectorTable;
    use lj_analysis::store::{FileStore, IndexStore};
    use lj_map::kt::layout_progress::Control;
    use lj_map::kt::library_layout;
    use lj_map::kt::library_vector_fusion as fusion;
    use lj_smart::cluster::library_worlds;
    use lj_smart::golden::inputs::read_all;
    use lj_smart::golden::Golden;

    let golden = Golden::locate()?;
    let lib = "L08_eclectic";
    let tracks: Vec<TrackDescriptor> =
        read_all(&golden, &format!("inputs/{lib}/library.jsonl")).ok()?;
    let dir = golden.root().join("inputs").join(lib);
    let load = |file: &str, version: &str, dim: usize, half: bool| {
        let mut store = FileStore::new(&dir, file, false);
        let rows = store.load_snapshot(version).ok()??.rows;
        let mut t = VectorTable::new(dim, half);
        for r in &rows {
            let _ = t.upsert(&r.id, &r.vector);
        }
        Some(
            t.entries()
                .map(|(id, v)| (id.to_string(), v))
                .collect::<HashMap<String, Vec<f32>>>(),
        )
    };
    let audio = load(
        "audio_index.ljix",
        "mnv4-960-clean-a0-fma-v1-p50q4aq",
        lj_smart::snapshot::AUDIO_DIM,
        true,
    )?;
    let text = load(
        "text_index.ljix",
        "student-s256x3m-emb4-int8-trusted-v1",
        lj_smart::snapshot::TEXT_DIM,
        false,
    )?;
    let ids: Vec<String> = tracks.iter().map(|t| t.id.clone()).collect();
    let space = || {
        fusion::build(
            &ids,
            &audio,
            Some(&text),
            lj_smart::snapshot::AUDIO_DIM,
            lj_smart::snapshot::TEXT_DIM,
        )
    };
    let worlds =
        library_worlds::discover(&tracks, &mut space()?, &HashMap::new(), &|| true, i64::MAX)
            .ok()?;
    let kept = cache.map(|c| c.join("L08_eclectic.layout.tsv"));
    let read_kept = kept.as_ref().and_then(|p| std::fs::read_to_string(p).ok());
    let points: Vec<(String, [f32; 2])> = match read_kept {
        Some(text) => text
            .lines()
            .filter_map(|l| {
                let mut f = l.split('\t');
                let id = f.next()?.to_string();
                let x = f.next()?.parse().ok()?;
                let y = f.next()?.parse().ok()?;
                Some((id, [x, y]))
            })
            .collect(),
        None => {
            let t = Instant::now();
            let mut active = || true;
            let mut progress = |_| {};
            let mut control = Control::new(&mut active, &mut progress);
            let laid = library_layout::compute_space(
                &mut space()?,
                &HashMap::new(),
                &mut control,
                i64::MAX,
            )
            .ok()?;
            eprintln!(
                "[map shots] {lib}: {} points laid out in {:.1} s",
                laid.len(),
                t.elapsed().as_secs_f32()
            );
            let points: Vec<(String, [f32; 2])> =
                laid.into_iter().map(|p| (p.track_id, [p.x, p.y])).collect();
            if let Some(p) = &kept {
                let text: String = points
                    .iter()
                    .map(|(id, [x, y])| format!("{id}\t{x}\t{y}\n"))
                    .collect();
                let _ = std::fs::create_dir_all(p.parent()?);
                let _ = std::fs::write(p, text);
            }
            points
        }
    };
    Some(Stand {
        ids: points.iter().map(|(id, _)| id.clone()).collect(),
        xy: points.iter().map(|(_, p)| *p).collect(),
        tracks,
        worlds,
    })
}

/// `copies` of a library side by side (a 4-wide grid), each its own tracks and regions.
fn tiled(s: &Stand, copies: usize) -> Stand {
    let cols = copies.min(4);
    let mut out = Stand {
        tracks: Vec::new(),
        ids: Vec::new(),
        xy: Vec::new(),
        worlds: Vec::new(),
    };
    let rename = |t: &TrackDescriptor, k: usize| TrackDescriptor {
        id: format!("{}#{k}", t.id),
        ..t.clone()
    };
    for k in 0..copies {
        let (c, r) = ((k % cols) as f32, (k / cols) as f32);
        out.tracks.extend(s.tracks.iter().map(|t| rename(t, k)));
        out.ids.extend(s.ids.iter().map(|id| format!("{id}#{k}")));
        out.xy.extend(
            s.xy.iter()
                .map(|[x, y]| [c + 0.06 + x * 0.88, r + 0.06 + y * 0.88]),
        );
        out.worlds.extend(s.worlds.iter().map(|w| LibraryWorld {
            tracks: w.tracks.iter().map(|t| rename(t, k)).collect(),
            ..w.clone()
        }));
    }
    out
}

fn core_tracks(s: &Stand) -> Vec<Track> {
    s.tracks
        .iter()
        .map(|t| Track {
            id: TrackId(t.id.clone()),
            path: PathBuf::from(format!("/music/{}.flac", t.id.replace('#', "-"))),
            title: t.title.clone().unwrap_or_else(|| t.id.clone()),
            artists: t.artist.iter().cloned().collect(),
            credit: None,
            album: t.album.clone(),
            album_artist: None,
            track_number: None,
            disc_number: None,
            year: t.year,
            original_year: None,
            genre: t.genre.clone(),
            duration_ms: t.duration_ms.unwrap_or(180_000).max(0) as u64,
            file_size: 1,
            mtime_ms: 0,
            added_ms: 0,
        })
        .collect()
}

/// Listening for the lenses: about a third of the library played, some much, some skipped.
fn listen(root: &Path, s: &Stand) {
    let mut rng = Rng(0xA5A5_1234);
    let mut events = Vec::new();
    let mut at = 1_790_000_000_000i64;
    for id in &s.ids {
        if rng.unit() > 0.35 {
            continue;
        }
        let plays = 1 + (rng.unit().powi(3) * 30.0) as usize;
        let skippy = rng.unit() < 0.2;
        for _ in 0..plays {
            at += 200_000;
            let skipped = skippy && rng.unit() < 0.8;
            let played = if skipped { 12_000 } else { 175_000 };
            events.push(ListenEvent {
                track_id: HistoryId::new(id),
                started_at_ms: at,
                played_ms: played,
                track_duration_ms: Some(180_000),
                completed: !skipped,
                skipped,
                shuffle_mode: None,
                listened_ms: Some(played),
                origin: None,
                left_at_ms: None,
            });
        }
    }
    lj_history::ListeningHistory::new(FileHistoryStore::in_directory(&root.join("data")))
        .replace(events)
        .expect("history written");
}

// ----- the window -----

fn app(root: &Path, dark: bool, width: f32, height: f32, s: &Stand) -> App {
    let (mut app, _) = App::boot(deps(root));
    let lib = Lib::build(Arc::from(core_tracks(s)));
    let _ = app.update(Message::LibraryReady(app.scan_generation, Arc::new(lib)));
    let _ = app.update(Message::SetTheme(if dark {
        ThemePref::Dark
    } else {
        ThemePref::Light
    }));
    app.size = Size::new(width, height);
    // The whole library analysed and the pass over, as the service reports it once done (a pass
    // still running with every track counted is its finishing phase, which the sidebar shows).
    app.x.analysis.state = lj_app_analysis::State::Done;
    app.x.analysis.done = s.ids.len();
    app.x.analysis.total = s.ids.len();
    let _ = app.update(Message::Go(Page::Map));
    app
}

pub(super) fn snapshot(s: &Stand, phase: MapPhase) -> Arc<MapSnapshot> {
    let worlds: Arc<[LibraryWorld]> = Arc::from(s.worlds.clone());
    Arc::new(MapSnapshot {
        revision: 1,
        phase,
        layout: Some(Arc::new(MapLayout {
            ids: s.ids.iter().cloned().collect(),
            xy: s.xy.iter().copied().collect(),
            source: lj_map::kt::library_vector_fusion::LibraryVectorSource::AudioAndMetadata,
        })),
        worlds: worlds.clone(),
        worlds_library: 1,
        worlds_revision: 1,
        map_regions: worlds,
        progress: None,
    })
}

/// The window with the map of `s` shown.
pub(super) fn ready(root: &Path, dark: bool, width: f32, height: f32, s: &Stand) -> App {
    let mut a = app(root, dark, width, height, s);
    let _ = a.update(mp(Mp::Snapshot(snapshot(
        s,
        MapPhase::Ready { rebuilding: false },
    ))));
    a.map_build_now();
    a
}

fn renderer(backend: &str) -> Option<iced::Renderer> {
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

/// Lays the window out and passes it one event, so the canvas tells the page its size; the
/// messages are handled; twice, as a window does over its first frames.
fn settle(r: &mut iced::Renderer, app: &mut App) {
    use iced::advanced::{clipboard, Shell};
    for _ in 0..2 {
        let window = app.size;
        let viewport = Rectangle::with_size(window);
        let mut messages = Vec::new();
        {
            let mut root = app.view();
            let mut tree = Tree::new(&root);
            let node = root
                .as_widget_mut()
                .layout(&mut tree, r, &Limits::new(Size::ZERO, window));
            let mut shell = Shell::new(&mut messages);
            root.as_widget_mut().update(
                &mut tree,
                &iced::Event::Window(iced::window::Event::RedrawRequested(Instant::now())),
                Layout::new(&node),
                mouse::Cursor::Unavailable,
                r,
                &mut clipboard::Null,
                &mut shell,
                &viewport,
            );
        }
        for m in messages {
            let _ = app.update(m);
        }
    }
}

/// One frame: view, layout, draw, the pixels; written to `<LATENTJAM_MAP_SHOTS>/<name>.png`
/// when a name is given and the folder is set.
fn frame(r: &mut iced::Renderer, app: &App, name: Option<&str>) -> Vec<u8> {
    let window = app.size;
    let viewport = Rectangle::with_size(window);
    let mut root = app.view();
    let mut tree = Tree::new(&root);
    let node = root
        .as_widget_mut()
        .layout(&mut tree, r, &Limits::new(Size::ZERO, window));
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
        mouse::Cursor::Unavailable,
        &viewport,
    );
    let physical = Size::new(window.width as u32, window.height as u32);
    let rgba = r.screenshot(physical, 1.0, Color::BLACK);
    if let (Some(dir), Some(name)) = (out_dir(), name) {
        std::fs::create_dir_all(&dir).expect("pictures folder");
        image::RgbaImage::from_raw(physical.width, physical.height, rgba.clone())
            .expect("a whole picture")
            .save(dir.join(format!("{name}.png")))
            .expect("picture written");
    }
    rgba
}

fn shot(r: &mut iced::Renderer, app: &mut App, name: &str) {
    settle(r, app);
    let _ = frame(r, app, Some(name));
}

fn menu_labels(app: &App) -> Vec<String> {
    app.menu
        .as_ref()
        .map(|m| {
            m.entries
                .iter()
                .filter_map(|e| match e {
                    Entry::Item(i) => Some(i.label.clone()),
                    Entry::Divider => None,
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The dot nearest the middle of the canvas.
fn middle_dot(app: &App) -> u32 {
    let m = app.map.model.as_ref().expect("a page");
    let plot = app.map.plot().expect("a canvas");
    let (cx, cy) = plot.to_map(app.map.view, plot.width / 2.0, plot.height / 2.0);
    (0..m.dots.len())
        .filter(|&i| app.map_song(&m.dots[i]).is_some())
        .min_by(|&a, &b| {
            let d = |i: usize| (m.dots[i].x - cx).powi(2) + (m.dots[i].y - cy).powi(2);
            d(a).total_cmp(&d(b))
        })
        .expect("a dot") as u32
}

// ----- the tests -----

#[test]
fn the_map_page_shows_every_state_and_its_map() {
    let root = scratch("states");
    let mut r = renderer("tiny-skia").expect("the software renderer");
    let small = synthetic(1_200, 12, 7);
    let stand = match out_dir() {
        Some(dir) => eclectic(Some(&dir)).unwrap_or_else(|| synthetic(3_030, 14, 11)),
        None => small.clone(),
    };
    listen(&root, &stand);

    // The states before a map, wide and dark.
    let states: [(&str, MapPhase); 8] = [
        ("state-no-library", MapPhase::NoLibrary),
        (
            "state-indexing",
            MapPhase::Indexing {
                analysed: 812,
                total: 1_200,
                running: true,
            },
        ),
        (
            "computing",
            MapPhase::Building {
                fraction: 0.42,
                since_ms: 0,
            },
        ),
        ("state-too-large", MapPhase::TooLarge { tracks: 12_480 }),
        ("state-memory-limited", MapPhase::MemoryLimited),
        (
            "state-unavailable",
            MapPhase::Unavailable {
                reason: "test".to_string(),
            },
        ),
        ("state-smart-off", MapPhase::SmartOff),
        (
            "state-ready-not-built",
            MapPhase::Ready { rebuilding: false },
        ),
    ];
    for (name, phase) in states {
        let mut a = app(&root, true, 1280.0, 800.0, &stand);
        if name == "state-indexing" {
            a.x.analysis.done = 812;
            a.x.analysis.total = 1_200;
            a.x.analysis.eta_minutes = Some(14);
        }
        let _ = a.update(mp(Mp::Snapshot(Arc::new(MapSnapshot {
            phase: phase.clone(),
            ..MapSnapshot::default()
        }))));
        if name == "state-smart-off" {
            a.settings.smart_enabled = false;
        }
        assert!(a.map.model.is_none());
        shot(&mut r, &mut a, name);
    }
    // Paused: Continue, in light.
    let mut a = app(&root, false, 1280.0, 800.0, &stand);
    a.x.analysis.state = lj_app_analysis::State::Paused;
    a.x.analysis.done = 400;
    a.x.analysis.total = 1_200;
    let _ = a.update(mp(Mp::Snapshot(Arc::new(MapSnapshot {
        phase: MapPhase::Indexing {
            analysed: 400,
            total: 1_200,
            running: false,
        },
        ..MapSnapshot::default()
    }))));
    shot(&mut r, &mut a, "state-indexing-paused");

    // The map: wide dark and light, narrow dark.
    let mut a = ready(&root, true, 1280.0, 800.0, &stand);
    assert!(a.map.model.is_some(), "the page is built");
    shot(&mut r, &mut a, "wide-dark");
    assert!(a.map.picture.is_some(), "the dots are drawn");
    let m = a.map.model.clone().unwrap();
    assert_eq!(m.dots.len(), stand.ids.len());
    assert!(
        !a.map.placements().is_empty(),
        "regions are named on the map"
    );

    let mut a = ready(&root, false, 1280.0, 800.0, &stand);
    shot(&mut r, &mut a, "wide-light");
    let mut a = ready(&root, true, 700.0, 860.0, &stand);
    shot(&mut r, &mut a, "narrow-dark");
    let mut a = ready(&root, false, 700.0, 860.0, &stand);
    shot(&mut r, &mut a, "narrow-light");

    // Updating behind a shown map.
    let mut a = ready(&root, true, 1280.0, 800.0, &stand);
    let snap = snapshot(&stand, MapPhase::Ready { rebuilding: true });
    let _ = a.update(mp(Mp::Snapshot(snap)));
    shot(&mut r, &mut a, "rebuilding");

    // Lenses.
    let mut a = ready(&root, true, 1280.0, 800.0, &stand);
    let lenses = crate::app::map::lens::available_lenses(
        &a.map.model.as_ref().unwrap().listening,
        crate::app::map::lens::MIN_EVENTS_FOR_STATS,
    );
    assert!(lenses.contains(&MapLens::Plays), "{lenses:?}");
    for (lens, name) in [
        (MapLens::Plays, "lens-plays"),
        (MapLens::NeverPlayed, "lens-never-played"),
        (MapLens::Skips, "lens-skips"),
    ] {
        if lenses.contains(&lens) {
            let _ = a.update(mp(Mp::Lens(lens)));
            assert_eq!(a.map.lens(), lens);
            shot(&mut r, &mut a, name);
        }
    }

    // The region list, under its button.
    let mut a = ready(&root, true, 1280.0, 800.0, &stand);
    let _ = a.update(mp(Mp::RegionMenu(Rectangle::new(
        Point::new(1000.0, 260.0),
        Size::new(200.0, 32.0),
    ))));
    let regions = menu_labels(&a);
    assert_eq!(
        regions.len(),
        a.map.model.as_ref().unwrap().listening.regions.len()
    );
    shot(&mut r, &mut a, "region-menu");

    // Zoomed in, a track under the pointer.
    let mut a = ready(&root, true, 1280.0, 800.0, &stand);
    settle(&mut r, &mut a);
    let plot = a.map.plot().unwrap();
    let _ = a.update(mp(Mp::Zoom(
        Point::new(plot.width * 0.45, plot.height * 0.5),
        3.0,
    )));
    let _ = a.update(mp(Mp::Settle));
    let dot = middle_dot(&a);
    let _ = a.update(mp(Mp::Hover(Some(dot))));
    shot(&mut r, &mut a, "zoomed-hover");
    assert!((a.map.view.zoom - 3.0).abs() < 1e-3);

    // Worlds labelled closer in: the fine labels under the families.
    let mut a = ready(&root, true, 1280.0, 800.0, &stand);
    settle(&mut r, &mut a);
    let overview = a.map.placements().len();
    let _ = a.update(mp(Mp::ZoomBy(2.2)));
    shot(&mut r, &mut a, "worlds-labelled");
    assert!(a.map.placements().len() >= overview.min(1));

    // "Show on the Map": the track's region chosen, its dot ringed and in the middle.
    let mut a = ready(&root, true, 1280.0, 800.0, &stand);
    settle(&mut r, &mut a);
    let target = a.map.model.as_ref().unwrap().dots[middle_dot(&a) as usize]
        .id
        .clone();
    let _ = a.update(mp(Mp::Focus(target.clone())));
    assert_eq!(a.map.focus.as_deref(), Some(&*target));
    shot(&mut r, &mut a, "show-on-map");
    let near = a.map.view.zoom;
    assert!(near > 1.5, "{near}");
    // The same as the first thing asked of the map, before the page has a size.
    let mut a = ready(&root, true, 1280.0, 800.0, &stand);
    let _ = a.update(mp(Mp::Focus(target)));
    settle(&mut r, &mut a);
    assert!((a.map.view.zoom - near).abs() < 1e-3);

    // A small library: larger dots.
    let few = synthetic(40, 4, 3);
    let mut a = ready(&root, true, 1280.0, 800.0, &few);
    shot(&mut r, &mut a, "too-few");

    // A large one: ten copies of the stand.
    let big = tiled(&stand, if out_dir().is_some() { 10 } else { 2 });
    let mut a = ready(&root, true, 1280.0, 800.0, &big);
    shot(&mut r, &mut a, "30k");
    let _ = std::fs::remove_dir_all(&root);
}

/// The region names lie over the dots, as on the phone (MapTab.kt: dots, then the focus ring,
/// then the labels): no dot shows through a label's pill. Inside each pill, away from its text,
/// the rounded corners and the selected outline, every pixel is the pill's own colour (the pill
/// is the phone's 96 % opaque surface, so a dot under it moves a pixel by a few levels at most).
#[test]
fn region_labels_are_drawn_over_the_dots() {
    use crate::app::map::LABEL_PAD;
    use iced::advanced::text::Paragraph as _;
    let root = scratch("labels-over-dots");
    let mut r = renderer("tiny-skia").expect("the software renderer");
    // Dense: thousands of dots, so the labels sit over many of them.
    let stand = synthetic(4_000, 10, 5);
    for dark in [true, false] {
        let mut a = ready(&root, dark, 1280.0, 800.0, &stand);
        settle(&mut r, &mut a);
        let name = if dark {
            "labels-over-dots-dark"
        } else {
            "labels-over-dots-light"
        };
        let rgba = frame(&mut r, &a, Some(name));
        let width = a.size.width as usize;
        let origin = a.map.drawn_at.get();
        let labels = a.map.labels().expect("labels");
        let placements = a.map.placements();
        assert!(!placements.is_empty());
        let mut checked = 0;
        for l in placements.iter() {
            let text = labels.text.get(&l.label_id).expect("measured").min_bounds();
            let x0 = origin.x + l.bounds.left;
            let y0 = origin.y + l.bounds.top;
            let (tx0, ty0) = (x0 + LABEL_PAD.0 / 2.0, y0 + LABEL_PAD.1 / 2.0);
            let (tx1, ty1) = (tx0 + text.width, ty0 + text.height);
            let mut first: Option<[u8; 4]> = None;
            // Inset past the 8 px corners and the 1.5 px outline.
            let mut y = (y0 + 3.0).ceil();
            while y < (y0 + l.bounds.height() - 3.0).floor() {
                let mut x = (x0 + 8.0).ceil();
                while x < (x0 + l.bounds.width() - 8.0).floor() {
                    let in_text =
                        x >= tx0 - 1.0 && x <= tx1 + 1.0 && y >= ty0 - 1.0 && y <= ty1 + 1.0;
                    if !in_text {
                        let i = (y as usize * width + x as usize) * 4;
                        let px = [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]];
                        let want = *first.get_or_insert(px);
                        let off = (0..3).map(|c| (px[c] as i32 - want[c] as i32).abs()).max();
                        assert!(
                            off.unwrap_or(0) <= 8,
                            "{name}: a dot shows through label {} at ({x}, {y}): {px:?} vs {want:?}",
                            l.label_id
                        );
                        checked += 1;
                    }
                    x += 1.0;
                }
                y += 1.0;
            }
        }
        assert!(checked > 100, "pill pixels were checked: {checked}");
    }
    let _ = std::fs::remove_dir_all(&root);
}

/// The phone's MapTab actions through the page: a click selects a dot's region, Play region
/// plays its members in order, Tab walks the regions, a label click selects its region.
#[test]
fn clicks_keys_and_buttons_act_on_the_regions() {
    let root = scratch("actions");
    let mut r = renderer("tiny-skia").expect("the software renderer");
    let stand = synthetic(600, 8, 5);
    let mut a = ready(&root, true, 1280.0, 800.0, &stand);
    settle(&mut r, &mut a);
    let m = a.map.model.clone().unwrap();
    let claimed = m
        .dots
        .iter()
        .position(|d| d.claimed() && d.region != a.map.selected())
        .unwrap();
    let _ = a.update(mp(Mp::Click(claimed as u32)));
    assert_eq!(a.map.selected(), m.dots[claimed].region);
    assert_eq!(a.map.outside_hint, None);

    // An unclaimed dot selects the nearest region and says so.
    if let Some(loose) = m.dots.iter().position(|d| !d.claimed()) {
        let _ = a.update(mp(Mp::Click(loose as u32)));
        assert!(a.map.outside_hint.is_some());
        assert_eq!(a.map.outside_hint, Some(a.map.selected()));
    }

    // Tab walks the region list; Shift+Tab back.
    let choices = a.map.choices();
    let before = a.map.selected();
    let _ = a.update(mp(Mp::Key(crate::app::map::Key::Region(false))));
    let after = a.map.selected();
    let i = choices.iter().position(|&c| c == before).unwrap();
    assert_eq!(after, choices[(i + 1) % choices.len()]);
    let _ = a.update(mp(Mp::Key(crate::app::map::Key::Region(true))));
    assert_eq!(a.map.selected(), before);

    // Keys zoom and reset.
    let _ = a.update(mp(Mp::Key(crate::app::map::Key::ZoomIn)));
    assert!(a.map.view.zoom > 1.0);
    let _ = a.update(mp(Mp::Key(crate::app::map::Key::Pan(1.0, 0.0))));
    let _ = a.update(mp(Mp::Key(crate::app::map::Key::Reset)));
    assert_eq!(a.map.view, Viewport::HOME);

    // A label click selects its region.
    if let Some(l) = a.map.placements().first().cloned() {
        let _ = a.update(mp(Mp::Label(l.region)));
        assert_eq!(a.map.selected(), l.region);
    }

    // Play region: the region's members, in the world's order.
    let region = a.map.selected();
    let _ = a.update(mp(Mp::PlayRegion));
    assert_eq!(a.playing_from(), a.map.model.as_ref().unwrap().name(region));

    // Show the tracks opens the region as a collection.
    let _ = a.update(mp(Mp::OpenRegion));
    assert!(matches!(&a.page, Page::Mix(k) if k.starts_with("map:")));
    assert_eq!(a.page.section(), Some(Page::Map));

    // The track menu of a dot has "SMART from here".
    let _ = a.update(Message::Go(Page::Map));
    let _ = a.update(mp(Mp::Context(0, Point::new(300.0, 300.0))));
    assert!(menu_labels(&a)
        .iter()
        .any(|l| l == crate::strings::smart_from_here()));
    let _ = std::fs::remove_dir_all(&root);
}

/// On a page scrolled down a press on a dot is still a press on it, and its menu opens there.
#[test]
fn a_dot_of_a_scrolled_page_is_pressed_where_it_is_drawn() {
    use iced::advanced::widget::operation::scrollable::{scroll_by, AbsoluteOffset};
    use iced::advanced::{clipboard, Shell};
    use iced::widget::{column, container, scrollable, Space};
    use iced::Event;
    let root = scratch("scrolled");
    let mut r = renderer("tiny-skia").expect("the software renderer");
    let stand = synthetic(600, 8, 5);
    let mut a = ready(&root, true, 1280.0, 800.0, &stand);
    settle(&mut r, &mut a);
    let size = a.map.canvas;
    let frame = a.map.frame().unwrap();
    let dots = &a.map.model.as_ref().unwrap().dots;
    // One that no name covers, and that the page still shows once scrolled.
    let at = (dots.iter().map(|d| frame.point(d.x, d.y)))
        .find(|&(x, y)| y > 80.0 && a.map.label_at(Point::new(x, y)).is_none());
    let (x, y) = at.expect("a dot in the open");
    let dot = a.map.dot_at(Point::new(x, y)).expect("a dot");
    let canvas = super::map::Canvas {
        map: &a.map,
        p: a.look.p,
        accent: Color::WHITE,
        radius: 0.0,
        playing: None,
    };
    let page = column![
        container(canvas).height(size.height),
        Space::new().height(900)
    ];
    let page = scrollable(page).id("page").height(size.height);
    let mut page: iced::Element<'_, Message> =
        crate::ui::widgets::row::tracker(page, |_| Message::Nothing).into();
    let mut tree = Tree::new(&page);
    let node = (page.as_widget_mut()).layout(&mut tree, &r, &Limits::new(Size::ZERO, size));
    let down = AbsoluteOffset { x: 0.0, y: 60.0 };
    let mut down = scroll_by::<()>("page".into(), down);
    (page.as_widget_mut()).operate(&mut tree, Layout::new(&node), &r, &mut down);
    let at = Point::new(x, y - 60.0);
    let by = Point::new(x + 1.0, y - 60.0);
    let mut hear = |events: &[(mouse::Event, Point)]| {
        let mut said = Vec::new();
        for (event, at) in events {
            page.as_widget_mut().update(
                &mut tree,
                &Event::Mouse(*event),
                Layout::new(&node),
                mouse::Cursor::Available(*at),
                &r,
                &mut clipboard::Null,
                &mut Shell::new(&mut said),
                &Rectangle::with_size(size),
            );
        }
        said
    };
    let moved = |position| (mouse::Event::CursorMoved { position }, position);
    let said = hear(&[
        moved(at),
        (mouse::Event::ButtonPressed(mouse::Button::Left), at),
        moved(by),
        (mouse::Event::ButtonReleased(mouse::Button::Left), by),
    ]);
    let is = |m: &Message, f: fn(&Mp) -> bool| matches!(m, Message::Map(m) if f(m));
    assert!(!said.iter().any(|m| is(m, |m| matches!(m, Mp::Pan(..)))));
    assert!(said
        .iter()
        .any(|m| matches!(m, Message::Map(Mp::Click(d)) if *d == dot)));
    let said = hear(&[
        moved(at),
        (mouse::Event::ButtonPressed(mouse::Button::Right), at),
    ]);
    assert!(said
        .iter()
        .any(|m| matches!(m, Message::Map(Mp::Context(d, p)) if *d == dot && *p == at)));
    let _ = std::fs::remove_dir_all(&root);
}

/// What a task of the window's comes back with.
fn answers(task: iced::Task<Message>) -> Vec<Message> {
    use iced::futures::StreamExt as _;
    let stream = iced_runtime::task::into_stream(task).expect("the plan's thread");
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

/// The song "SMART from here" plays first, from its plan's answer.
fn planned_seed(answers: &[Message]) -> String {
    match answers {
        [Message::Map(Mp::Planned(p))] => p.2.id.0.clone(),
        other => panic!("{other:?}"),
    }
}

/// "SMART from here" on a region, another selected while SMART plans: "Playing from" names the
/// region it was asked for.
#[test]
fn a_region_planned_from_keeps_its_name_when_another_is_selected() {
    let root = scratch("planned-name");
    let stand = synthetic(200, 4, 5);
    let mut a = ready(&root, true, 1280.0, 800.0, &stand);
    let choices = a.map.choices();
    let _ = a.update(mp(Mp::Label(choices[0])));
    let asked = a.map.model.as_ref().unwrap().name(choices[0]).to_string();
    let other = a.map.model.as_ref().unwrap().name(choices[1]).to_string();
    assert_ne!(asked, other);
    let task = a.update_map(Mp::SmartRegion);
    let _ = a.update(mp(Mp::Label(choices[1])));
    let answers = answers(task);
    assert!(
        matches!(answers[..], [Message::Map(Mp::Planned(_))]),
        "{answers:?}"
    );
    for m in answers {
        let _ = a.update(m);
    }
    assert_eq!(a.playing_from(), asked);
    let _ = std::fs::remove_dir_all(&root);
}

/// "SMART from here" on the Map and a planned start of For You's, one after the other: the later
/// one plays, whichever plan comes first.
#[test]
fn the_later_of_two_planned_starts_plays() {
    use super::smart_shots::{player_caught_up, player_until, queue_ids};
    let stand = synthetic(200, 4, 5);
    for (map_last, last_answers_first) in
        [(true, true), (true, false), (false, true), (false, false)]
    {
        let case = format!("map last: {map_last}, its plan first: {last_answers_first}");
        let root = scratch("two-planned");
        let mut a = ready(&root, true, 1280.0, 800.0, &stand);
        let region = a.map.choices()[0];
        let _ = a.update(mp(Mp::Label(region)));
        let name = a.map.model.as_ref().unwrap().name(region).to_string();
        // A song no region starts from.
        let card = (a.lib.core.iter().map(|t| t.id.0.clone()))
            .find(|id| stand.worlds.iter().all(|w| w.representative().id != *id))
            .expect("a song that starts no region");
        let (map, foryou) = if map_last {
            let foryou = a.foryou_test_ask(&card);
            (a.update_map(Mp::SmartRegion), foryou)
        } else {
            let map = a.update_map(Mp::SmartRegion);
            (map, a.foryou_test_ask(&card))
        };
        let (map, foryou) = (answers(map), answers(foryou));
        assert_eq!(foryou.len(), 1, "{case}");
        let (first, from) = if map_last {
            (planned_seed(&map), name)
        } else {
            (card, crate::strings::tab_for_you().to_string())
        };
        let in_turn = if map_last == last_answers_first {
            [map, foryou]
        } else {
            [foryou, map]
        };
        for m in in_turn.into_iter().flatten() {
            let _ = a.update(m);
        }
        let s = player_until(&a, |s| !s.queue.is_empty());
        assert_eq!(queue_ids(&s).first(), Some(&first), "{case}");
        player_caught_up(&a);
        let s = a.deps.player.state();
        assert_eq!(queue_ids(&s).first(), Some(&first), "{case}");
        assert_eq!(s.user_starts, 1, "{case}");
        assert_eq!(a.playing_from(), from, "{case}");
        let _ = std::fs::remove_dir_all(&root);
    }
}

/// Other music started while SMART plans from a region: the plan plays nothing.
#[test]
fn a_region_planned_from_gives_way_to_other_music() {
    use super::smart_shots::{player_caught_up, player_until, queue_ids};
    let root = scratch("planned-late");
    let stand = synthetic(200, 4, 5);
    let mut a = ready(&root, true, 1280.0, 800.0, &stand);
    let region = a.map.choices()[0];
    let _ = a.update(mp(Mp::Label(region)));
    let task = a.update_map(Mp::SmartRegion);
    let songs: Vec<_> = (a.lib.core.iter().take(3))
        .map(lj_player::TrackDescriptor::from)
        .collect();
    let want: Vec<String> = songs.iter().map(|t| t.id.0.clone()).collect();
    a.deps.player.send(lj_player::Command::PlayTracks {
        tracks: songs,
        index: 0,
    });
    a.ps = player_until(&a, |s| s.user_starts == 1 && !s.queue.is_empty());
    for m in answers(task) {
        let _ = a.update(m);
    }
    player_caught_up(&a);
    assert_eq!(queue_ids(&a.deps.player.state()), want);
    assert_eq!(a.playing_from(), "");
    let _ = std::fs::remove_dir_all(&root);
}

/// SMART switched off while it plans from a region: the region's song and the library on from it
/// play, as For You's planned starts do, and not SMART's plan.
#[test]
fn a_region_planned_from_plays_the_library_when_smart_was_switched_off() {
    use super::smart_shots::{player_until, queue_ids};
    use crate::app::extra::X;
    let root = scratch("planned-off");
    let stand = synthetic(200, 4, 5);
    let mut a = ready(&root, true, 1280.0, 800.0, &stand);
    let region = a.map.choices()[0];
    let _ = a.update(mp(Mp::Label(region)));
    let name = a.map.model.as_ref().unwrap().name(region).to_string();
    let task = a.update_map(Mp::SmartRegion);
    let _ = a.update(Message::X(X::SmartEnabled(false)));
    let answers = answers(task);
    let seed = planned_seed(&answers);
    for m in answers {
        let _ = a.update(m);
    }
    let s = player_until(&a, |s| !s.queue.is_empty());
    let mut queue = queue_ids(&s);
    assert!(queue.contains(&seed));
    queue.sort();
    let mut library: Vec<String> = a.lib.core.iter().map(|t| t.id.0.clone()).collect();
    library.sort();
    assert_eq!(queue, library);
    assert_ne!(s.shuffle_mode, lj_player::ShuffleMode::Smart);
    assert_eq!(a.playing_from(), name);
    let _ = std::fs::remove_dir_all(&root);
}

/// Enter plays the region chosen, or the queue's row when that was picked after it.
#[test]
fn enter_on_the_map_plays_what_was_picked_last() {
    use iced::keyboard::{key::Named, Key, Modifiers};
    let root = scratch("enter");
    let stand = synthetic(200, 4, 5);
    let mut r = renderer("tiny-skia").expect("the software renderer");
    let mut a = ready(&root, true, 1280.0, 800.0, &stand);
    settle(&mut r, &mut a);
    let rows: Vec<_> = (a.lib.core.iter().take(3))
        .map(lj_player::TrackDescriptor::from)
        .collect();
    a.ps.queue = Arc::from(rows);
    a.panel = Some(crate::app::Panel::Queue);
    let enter = Key::Named(Named::Enter);
    let _ = a.update(Message::Queue(crate::app::QueueEvent::Press(1)));
    assert_eq!(a.map_key_for(&enter, Modifiers::empty()), None);
    let _ = a.update(Message::Key(Key::Named(Named::Tab), Modifiers::empty()));
    assert!(a.map_key_for(&enter, Modifiers::empty()).is_some());
    let _ = std::fs::remove_dir_all(&root);
}

/// The Map's keys are its own only while the map is drawn: not when a message has its place, nor
/// under the queue or the lyrics of a narrow window, where its picture is let go as well.
#[test]
fn a_map_out_of_sight_takes_no_keys() {
    use iced::keyboard::{key::Named, Key, Modifiers};
    let root = scratch("keys-hidden");
    let stand = synthetic(200, 4, 5);
    let mut r = renderer("tiny-skia").expect("the software renderer");
    let mut a = ready(&root, true, 1280.0, 800.0, &stand);
    settle(&mut r, &mut a);
    let takes = |a: &App| {
        let took = |k| a.map_key_for(&Key::Named(k), Modifiers::empty()).is_some();
        let keys = [Named::Enter, Named::Tab, Named::ArrowLeft].map(took);
        assert!(keys.iter().all(|k| *k == keys[0]), "{keys:?}");
        keys[0]
    };
    assert!(takes(&a));
    a.settings.smart_enabled = false;
    assert!(a.map.model.is_some() && !takes(&a), "SMART off");
    a.settings.smart_enabled = true;
    for (phase, drawn) in [
        (MapPhase::TooLarge { tracks: 12_480 }, false),
        (MapPhase::MemoryLimited, false),
        (MapPhase::Ready { rebuilding: true }, true),
    ] {
        a.map.snapshot = snapshot(&stand, phase.clone());
        assert_eq!(takes(&a), drawn, "{phase:?}");
    }

    let wide = a.size;
    assert!(a.map.picture.is_some());
    a.size = Size::new(700.0, 600.0);
    for panel in [crate::app::Panel::Queue, crate::app::Panel::Lyrics] {
        a.panel = Some(panel);
        assert!(!takes(&a), "{panel:?}");
    }
    let _ = a.update(Message::Nothing);
    assert!(a.map.picture.is_none(), "kept under the panel");
    a.size = wide;
    assert!(takes(&a), "beside the panel");
    let _ = std::fs::remove_dir_all(&root);
}

/// The map drawn before a scan stays until its new one is built: its dots are the same songs.
#[test]
fn a_dot_stays_its_song_when_the_library_changes_under_the_map() {
    let root = scratch("rescan");
    let stand = synthetic(200, 4, 5);
    let mut a = ready(&root, true, 1280.0, 800.0, &stand);
    let dots = a.map.model.clone().unwrap().dots.clone();
    let left: Vec<Track> = core_tracks(&stand).split_off(10);
    let lib = Lib::build(Arc::from(left));
    let _ = a.update(Message::LibraryReady(a.scan_generation, Arc::new(lib)));
    let mut gone = 0;
    for (i, dot) in dots.iter().enumerate() {
        a.menu = None;
        let _ = a.update(mp(Mp::Context(i as u32, Point::new(300.0, 300.0))));
        let of = (super::library_shots::items(&a).into_iter()).find_map(|i| match &i.action {
            Some(crate::app::Act::Play(songs, n)) => Some(a.lib.core[songs[*n]].id.0.clone()),
            _ => None,
        });
        match of {
            Some(id) => assert_eq!(id, *dot.id),
            None => gone += 1,
        }
    }
    assert_eq!(gone, 10, "the songs that left have no menu");
    let _ = std::fs::remove_dir_all(&root);
}

/// A region named by what it holds is called by the app's own word for it: on the map, in the
/// list of regions and by "Playing from".
#[test]
fn a_region_named_by_what_it_holds_has_the_windows_word() {
    use crate::i18n::{self, Lang};
    use lj_smart::cluster::LibraryWorldSemanticTitle;
    let root = scratch("semantic-name");
    let mut stand = synthetic(200, 1, 5);
    stand.worlds = vec![LibraryWorld::new("Spoken Audio", stand.tracks.clone())
        .with_source(LibraryWorldNameSource::Semantic)
        .with_semantic_title(LibraryWorldSemanticTitle::SpokenAudio)];
    let mut a = ready(&root, true, 1280.0, 800.0, &stand);
    i18n::set(Lang::Ru);
    a.map_build_now();
    let word = crate::strings::for_you_mix_spoken_audio();
    assert_ne!(word, "Spoken audio");
    assert_eq!(a.map.model.as_ref().unwrap().names(), [word]);
    let _ = a.update(mp(Mp::RegionMenu(Rectangle::new(
        Point::new(1000.0, 260.0),
        Size::new(200.0, 32.0),
    ))));
    assert_eq!(menu_labels(&a), [word]);
    let _ = a.update(mp(Mp::PlayRegion));
    assert_eq!(a.playing_from(), word);
    i18n::set(Lang::En);
    let _ = std::fs::remove_dir_all(&root);
}

/// The language changed: the regions are named anew, once.
#[test]
fn a_new_language_names_the_regions_anew() {
    use crate::i18n::Lang;
    let root = scratch("new-language");
    let mut stand = synthetic(200, 1, 5);
    stand.worlds = vec![LibraryWorld::new("Discovery mix", stand.tracks.clone())
        .with_source(LibraryWorldNameSource::Generic)];
    let mut a = ready(&root, true, 1280.0, 800.0, &stand);
    let names = |a: &App| a.map.model.as_ref().unwrap().names().to_vec();
    assert_eq!(names(&a), ["Discovery mix"]);
    let before = a.map.counters.builds;
    let task = a.update(Message::SetLanguage(Some(Lang::Ru)));
    assert_eq!(a.map.counters.builds, before + 1);
    for m in super::transfer_shots::finish(task) {
        let _ = a.update(m);
    }
    let word = crate::strings::for_you_discovery_mix();
    assert_ne!(word, "Discovery mix");
    assert_eq!(names(&a), [word]);
    let _ = a.update(Message::Nothing);
    assert_eq!(a.map.counters.builds, before + 1, "built once");
    let _ = a.update(Message::SetLanguage(Some(Lang::En)));
    let _ = std::fs::remove_dir_all(&root);
}

/// The map is built again under the open list of regions: an entry selects the region it names,
/// and nothing when that one is gone.
#[test]
fn the_list_of_regions_keeps_to_its_regions_when_the_map_changes() {
    let root = scratch("region-menu");
    let stand = synthetic(200, 4, 5);
    let mut a = ready(&root, true, 1280.0, 800.0, &stand);
    let selected = |a: &App| {
        let m = a.map.model.as_ref().unwrap();
        m.name(a.map.selected()).to_string()
    };
    let list = |a: &mut App| {
        let _ = a.update(mp(Mp::RegionMenu(Rectangle::new(
            Point::new(1000.0, 260.0),
            Size::new(200.0, 32.0),
        ))));
        let entries = a.menu.as_ref().expect("the list").entries.iter();
        entries
            .filter_map(|e| match e {
                Entry::Item(i) => Some((i.label.clone(), i.action.clone().expect("a region"))),
                Entry::Divider => None,
            })
            .collect::<Vec<_>>()
    };
    let turn = |a: &mut App, worlds: Vec<LibraryWorld>| {
        let mut other = synthetic(200, 4, 5);
        other.worlds = worlds;
        let phase = MapPhase::Ready { rebuilding: false };
        let _ = a.update(mp(Mp::Snapshot(snapshot(&other, phase))));
        a.map_build_now();
    };
    let mut turned = stand.worlds.clone();
    turned.reverse();
    let entries = list(&mut a);
    assert!(entries.len() > 1);
    turn(&mut a, turned.clone());
    for (name, act) in entries {
        let _ = a.update(Message::Act(act));
        assert_eq!(selected(&a), name);
        assert!(a.menu.is_none());
    }

    let (gone, act) = list(&mut a).remove(0);
    turned.retain(|w| w.name != gone);
    turn(&mut a, turned);
    let before = selected(&a);
    let _ = a.update(Message::Act(act));
    assert_eq!(selected(&a), before);
    let _ = std::fs::remove_dir_all(&root);
}

/// A still map does no work: messages that change nothing the page shows build nothing and
/// draw no picture, and there is nothing in the page that wakes the window by itself.
#[test]
fn a_still_map_builds_and_draws_nothing() {
    let root = scratch("idle");
    let mut r = renderer("tiny-skia").expect("the software renderer");
    let stand = synthetic(800, 8, 9);
    let mut a = ready(&root, true, 1280.0, 800.0, &stand);
    settle(&mut r, &mut a);
    let _ = frame(&mut r, &a, None);
    let before = a.map.counters;
    assert!(before.pictures_drawn >= 1);
    let ps = a.ps.clone();
    for _ in 0..50 {
        let _ = a.update(Message::Player(Box::new(ps.clone())));
        let _ = a.update(Message::Nothing);
        let _ = a.update(mp(Mp::Hover(None)));
        let _ = a.update(mp(Mp::Canvas(a.map.canvas)));
    }
    settle(&mut r, &mut a);
    let _ = frame(&mut r, &a, None);
    assert_eq!(
        a.map.counters, before,
        "no build and no picture while still"
    );

    // A hovered dot changes the rings, not the picture.
    let _ = a.update(mp(Mp::Hover(Some(3))));
    assert_eq!(a.map.counters.pictures_asked, before.pictures_asked);
    // A lens does.
    let _ = a.update(mp(Mp::Lens(MapLens::NeverPlayed)));
    let _ = a.update(mp(Mp::Lens(MapLens::Worlds)));
    let _ = a.update(Message::Nothing);
    assert!(a.map.counters.pictures_asked <= before.pictures_asked + 1);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn the_dots_picture_is_let_go_off_the_page_and_drawn_again_on_return() {
    let root = scratch("release");
    let mut r = renderer("tiny-skia").expect("the software renderer");
    let stand = synthetic(800, 8, 9);
    let mut a = ready(&root, true, 1280.0, 800.0, &stand);
    settle(&mut r, &mut a);
    assert!(a.map.picture.is_some(), "a picture on the page");
    let _ = a.update(Message::Go(Page::Tracks));
    assert!(a.map.picture.is_none(), "kept off the page");
    let _ = a.update(Message::Go(Page::Map));
    settle(&mut r, &mut a);
    assert!(a.map.picture.is_some(), "drawn again on return");
    let _ = std::fs::remove_dir_all(&root);
}

/// What a frame costs at 3k, 10k and 30k dots on each renderer: a still frame (the picture
/// shown as drawn), a frame while the view moves (the last picture moved and scaled; the
/// picture itself is drawn on its worker, measured apart). Only with `LATENTJAM_MAP_SHOTS`.
#[test]
fn frame_costs() {
    let Some(dir) = out_dir() else {
        return;
    };
    let root = scratch("frames");
    let three = eclectic(Some(&dir)).unwrap_or_else(|| synthetic(3_030, 14, 11));
    let sets = [
        ("3k", three.clone()),
        ("10k", synthetic(10_000, 14, 13)),
        ("30k", tiled(&three, 10)),
    ];
    let mut table = String::from(
        "renderer\tdots\tstill frame ms (median)\tmoving frame ms (median)\tpicture ms (zoom 1)\tpicture ms (zoom 3)\n",
    );
    for backend in ["tiny-skia", "wgpu"] {
        let Some(mut r) = renderer(backend) else {
            table.push_str(&format!("{backend}\t-\tnot available headless\n"));
            continue;
        };
        for (name, s) in &sets {
            let mut a = ready(&root, true, 1280.0, 800.0, s);
            settle(&mut r, &mut a);
            let median = |v: &mut Vec<f32>| {
                v.sort_by(f32::total_cmp);
                v[v.len() / 2]
            };
            let mut still = Vec::new();
            for _ in 0..15 {
                let t = Instant::now();
                let _ = frame(&mut r, &a, None);
                still.push(t.elapsed().as_secs_f32() * 1000.0);
            }
            let job = |a: &App, zoom: f32| {
                let model = a.map.model.clone().unwrap();
                let look = raster::Look {
                    model: model.serial,
                    lens: a.map.lens(),
                    selected: a.map.selected(),
                    palette: a.map_palette(),
                    plot: a.map.plot().unwrap(),
                    scale: 2.0,
                };
                let view = look.plot.zoom_at(
                    Viewport::HOME,
                    (look.plot.width / 2.0, look.plot.height / 2.0),
                    zoom,
                );
                raster::draw(&raster::Job {
                    id: 0,
                    model,
                    look,
                    view,
                    settle: std::time::Duration::ZERO,
                })
                .ms
            };
            let p1 = median(&mut (0..5).map(|_| job(&a, 1.0)).collect());
            let p3 = median(&mut (0..5).map(|_| job(&a, 3.0)).collect());
            // Moving: the picture stays, the view pans; no picture is drawn on this thread.
            a.map.draw_here = false;
            let _ = a.update(mp(Mp::ZoomBy(2.0)));
            let mut moving = Vec::new();
            for i in 0..15 {
                let _ = a.update(mp(Mp::Pan(if i % 2 == 0 { 9.0 } else { -7.0 }, 3.0)));
                let t = Instant::now();
                let _ = frame(&mut r, &a, None);
                moving.push(t.elapsed().as_secs_f32() * 1000.0);
            }
            table.push_str(&format!(
                "{backend}\t{name}\t{:.2}\t{:.2}\t{:.1}\t{:.1}\n",
                median(&mut still),
                median(&mut moving),
                p1,
                p3
            ));
        }
    }
    eprintln!("{table}");
    std::fs::write(dir.join("frames.tsv"), table).expect("table written");
    let _ = std::fs::remove_dir_all(&root);
}

/// For You with the regions as the window gets them: the stand's eclectic library (3,030 tracks)
/// with its sound and text rows copied into the data folder in the analysis' own files, the
/// analysis finished, and the map service (the window's own, on its own thread) finding the
/// regions while only For You is open; the page is built again when they come, and shows them
/// as "Your mixes". Without the stand folder it passes without checking anything.
#[test]
fn for_you_shows_the_regions_the_map_service_finds() {
    use lj_analysis::store::{FileStore, IndexStore, Snapshot};
    use lj_foryou::ForYouSectionKind as K;
    use lj_smart::chain::engine_config::AUDIO_MODEL_VERSION;
    use lj_smart::engine::TEXT_INDEX_VERSION;
    use lj_smart::golden::inputs::read_all;
    use lj_smart::golden::Golden;
    use std::time::Duration;

    let Some(golden) = Golden::locate() else {
        eprintln!("note: the stand folder is absent (set LJ_SMART_GOLDEN); skipped");
        return;
    };
    let lib = "L08_eclectic";
    let tracks: Vec<TrackDescriptor> =
        read_all(&golden, &format!("inputs/{lib}/library.jsonl")).expect("the stand's library");
    let root = scratch("foryou-regions");
    let stand_dir = golden.root().join("inputs").join(lib);
    let mut stores = lj_analysis::library::Stores::in_dir(&root.join("data"));
    for (file, version, store) in [
        ("audio_index.ljix", AUDIO_MODEL_VERSION, &mut stores.audio),
        ("text_index.ljix", TEXT_INDEX_VERSION, &mut stores.text),
    ] {
        let rows = FileStore::new(&stand_dir, file, false)
            .load_snapshot(version)
            .expect("the stand's rows read")
            .expect("the stand's rows")
            .rows;
        store
            .save_snapshot(
                version,
                &Snapshot {
                    rows,
                    failed: Vec::new(),
                },
            )
            .expect("rows written");
    }
    let s = Stand {
        ids: tracks.iter().map(|t| t.id.clone()).collect(),
        tracks,
        xy: Vec::new(),
        worlds: Vec::new(),
    };
    let n = s.tracks.len();
    let (mut a, _) = App::boot(deps(&root));
    let lib = Lib::build(Arc::from(core_tracks(&s)));
    let _ = a.update(Message::LibraryReady(a.scan_generation, Arc::new(lib)));
    let _ = a.update(Message::SetTheme(ThemePref::Dark));
    a.size = Size::new(1280.0, 800.0);
    a.x.analysis.state = lj_app_analysis::State::Done;
    a.x.analysis.done = n;
    a.x.analysis.total = n;
    let _ = a.update(Message::Go(Page::ForYou));
    a.foryou_build_now();
    let kinds = |a: &App| -> Vec<K> {
        a.fy.shown
            .as_ref()
            .map(|x| x.page.sections.iter().map(|s| s.kind).collect())
            .unwrap_or_default()
    };
    assert!(
        !kinds(&a).contains(&K::Worlds),
        "no regions before the service finds them"
    );
    // The service publishes; the window reads each snapshot as its updates would bring it.
    let until = Instant::now() + Duration::from_secs(300);
    loop {
        let snapshot = a.map_service.snapshot();
        let found = !snapshot.worlds.is_empty();
        let _ = a.update(mp(Mp::Snapshot(snapshot)));
        if found {
            break;
        }
        assert!(Instant::now() < until, "the map service found no regions");
        std::thread::sleep(Duration::from_millis(100));
    }
    let worlds = a.map.snapshot.worlds.clone();
    eprintln!(
        "[map shots] the service's regions: {}",
        worlds
            .iter()
            .map(|w| format!("{} ({:?}, {})", w.name, w.name_source, w.tracks.len()))
            .collect::<Vec<_>>()
            .join(", ")
    );
    assert!(worlds.len() >= 3, "{} regions", worlds.len());
    // A change of the regions builds the page again while it is in view (as App.kt's key).
    assert!(a.foryou_building(), "the regions build the page again");
    a.foryou_build_now();
    let page = &a.fy.shown.as_ref().expect("a page").page;
    let mixes = page
        .sections
        .iter()
        .find(|x| x.kind == K::Worlds)
        .expect("Your mixes");
    assert!(mixes.cards.len() >= 3, "{} mixes", mixes.cards.len());
    for card in &mixes.cards {
        let c = card.collection.as_ref().expect("a mix is a collection");
        assert!(!c.title.is_empty() && c.tracks.len() >= 2, "{}", c.title);
        // A region's own name; a region with only a generic name is a numbered Discovery mix,
        // and one named by what it holds has the app's word for it.
        let named = worlds.iter().any(|w| match w.semantic_title {
            Some(_) => false,
            None => w.name == c.title,
        });
        let generic = c.title.starts_with(crate::strings::for_you_discovery_mix());
        let semantic = [
            crate::strings::for_you_mix_meme_viral(),
            crate::strings::for_you_mix_sound_effects(),
            crate::strings::for_you_mix_spoken_audio(),
            crate::strings::for_you_mix_instrumental(),
        ]
        .contains(&c.title.as_str())
            && worlds.iter().any(|w| w.semantic_title.is_some());
        assert!(
            named || generic || semantic,
            "{} is no region the service found",
            c.title
        );
    }
    eprintln!(
        "[map shots] For You mixes: {}",
        mixes
            .cards
            .iter()
            .filter_map(|c| c.collection.as_ref())
            .map(|c| format!("{} ({})", c.title, c.tracks.len()))
            .collect::<Vec<_>>()
            .join(", ")
    );
    // The row in view: the page scrolled to it.
    let at = page
        .sections
        .iter()
        .position(|x| x.kind == K::Worlds)
        .expect("its row");
    a.list.scroll = crate::app::foryou::section_top(page.hero.is_some(), at).max(0.0);
    if let Some(mut r) = renderer("tiny-skia") {
        shot(&mut r, &mut a, "for-you-regions-dark");
    }
    a.map_service.shutdown();
    let _ = std::fs::remove_dir_all(root);
}

/// The map with its regions and headline in every language the phone speaks, and in the
/// pseudo-locale (every text half as long again), wide and narrow. The regions' own names stay
/// the engine's, as on the phone; the pictures are for looking at the words around them.
#[test]
fn the_map_reads_in_every_language() {
    use crate::i18n::{self, Lang};
    let root = scratch("langs");
    let mut r = renderer("tiny-skia").expect("the software renderer");
    let stand = synthetic(1_200, 12, 7);
    listen(&root, &stand);
    let mut a = ready(&root, true, 1280.0, 800.0, &stand);
    let mut langs: Vec<(String, Lang, bool)> = Lang::ALL
        .into_iter()
        .map(|l| (l.code().to_string(), l, false))
        .collect();
    langs.push(("pseudo".to_string(), Lang::En, true));
    for (code, l, pseudo) in langs {
        i18n::set(l);
        i18n::set_pseudo(pseudo);
        for (w, h, size) in [(1280.0, 800.0, ""), (900.0, 640.0, "-narrow")] {
            a.size = Size::new(w, h);
            a.map_build_now();
            settle(&mut r, &mut a);
            let px = frame(&mut r, &a, Some(&format!("lang-{code}-map{size}")));
            assert!(px.iter().any(|&b| b != 0), "{code}");
        }
    }
    i18n::set_pseudo(false);
    i18n::set(Lang::En);
    let _ = std::fs::remove_dir_all(&root);
}

/// Another music folder in place of the old one: the map of the songs that are gone gives way to
/// the analysis' progress.
#[test]
fn a_map_of_songs_that_are_all_gone_is_not_shown() {
    let root = scratch("map-replaced");
    let stand = synthetic(60, 3, 7);
    let mut a = ready(&root, true, 1280.0, 800.0, &stand);
    assert!(a.map_shown());
    let mut other = synthetic(60, 3, 8);
    other.ids = other.ids.iter().map(|id| format!("other-{id}")).collect();
    for t in &mut other.tracks {
        t.id = format!("other-{}", t.id);
    }
    let b = app(&root.join("other"), true, 1280.0, 800.0, &other);
    a.lib = b.lib.clone();
    let indexing = MapPhase::Indexing {
        analysed: 0,
        total: 60,
        running: true,
    };
    // The service still holds the old layout.
    let _ = a.update(mp(Mp::Snapshot(snapshot(&stand, indexing))));
    assert!(!a.map_shown());
    assert!(a.map_indexing());
    let phase = MapPhase::Ready { rebuilding: false };
    let _ = a.update(mp(Mp::Snapshot(snapshot(&other, phase))));
    a.map_build_now();
    assert!(a.map_shown());
    drop((a, b));
    let _ = std::fs::remove_dir_all(&root);
}
