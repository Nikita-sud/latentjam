// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Where the window's memory goes with SMART over a 3,000-track library: the real window and
//! SMART service in one process, the software renderer, a player that plays into nothing and no
//! analysis models (the analysis runs in its own process in the app anyway).
//!
//! Not run by default. To run it, write the stand's rows with the SMART scale tool
//! (`smart_scale write 3000 <dir>`), then run this test with `LATENTJAM_MEMORY_PROBE=<dir>`,
//! `LJ_SMART_GOLDEN` and `--ignored --nocapture` (and `LJ_SMART_STAGES=1` for SMART's own steps).
//! `LATENTJAM_MEMORY_PROBE_TRACKS=<n>` measures a stand of `n` tracks instead (rows written for
//! `n`), for how the heap grows with the library.
//! It prints the live heap (macOS' malloc statistics), the resident size and the footprint after
//! each step:
//! the library, the first frame, SMART off, the knowledge pack alone, SMART on (tables,
//! snapshot), 30 top-ups, and SMART switched off again.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use iced::advanced::layout::{Layout, Limits};
use iced::advanced::renderer::{Headless, Style};
use iced::advanced::widget::Tree;
use iced::{mouse, Color, Pixels, Rectangle, Size};
use lj_core::{AppDirs, Track, TrackId};
use lj_player::{Command, Player, PlayerConfig, PlayerCore, SmartRequest, TrackDescriptor as Row};
use lj_smart::TrackDescriptor;

use crate::app::extra::X;
use crate::app::library::Lib;
use crate::app::{App, Message};
use crate::Deps;

#[cfg(target_os = "macos")]
#[repr(C)]
#[derive(Default)]
struct MallocStatistics {
    blocks_in_use: u32,
    size_in_use: usize,
    max_size_in_use: usize,
    size_allocated: usize,
}

#[cfg(target_os = "macos")]
extern "C" {
    fn malloc_zone_statistics(zone: *mut std::ffi::c_void, stats: *mut MallocStatistics);
}

/// Bytes the allocator has handed out and not got back, in every zone.
#[cfg(target_os = "macos")]
fn heap_live() -> usize {
    let mut s = MallocStatistics::default();
    // SAFETY: a null zone asks for every zone's statistics, written into `s`.
    unsafe { malloc_zone_statistics(std::ptr::null_mut(), &mut s) };
    s.size_in_use
}

#[cfg(not(target_os = "macos"))]
fn heap_live() -> usize {
    0
}

/// The footprint macOS charges the process (Activity Monitor's "Memory"): resident pages less
/// those the allocator has given back.
#[cfg(target_os = "macos")]
fn footprint_mb() -> f64 {
    extern "C" {
        fn proc_pid_rusage(pid: i32, flavor: i32, buffer: *mut u64) -> i32;
    }
    // `rusage_info_v2`: a 16-byte uuid, then u64 fields; `ri_phys_footprint` is the eighth.
    let mut info = [0u64; 32];
    // SAFETY: flavor 2 (`RUSAGE_INFO_V2`) writes 152 bytes, less than the buffer's 256.
    let ok = unsafe { proc_pid_rusage(std::process::id() as i32, 2, info.as_mut_ptr()) };
    if ok != 0 {
        return 0.0;
    }
    info[9] as f64 / 1_048_576.0
}

#[cfg(not(target_os = "macos"))]
fn footprint_mb() -> f64 {
    0.0
}

fn rss_mb() -> f64 {
    std::process::Command::new("ps")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|t| t.trim().parse::<f64>().ok())
        .map_or(0.0, |kb| kb / 1024.0)
}

struct Log {
    last: usize,
}

impl Log {
    fn step(&mut self, what: &str) {
        let live = heap_live();
        println!(
            "{what:<44} heap {:7.1} MB ({:+7.1} MB)  resident {:6.0} MB  footprint {:6.0} MB",
            live as f64 / 1_048_576.0,
            (live as f64 - self.last as f64) / 1_048_576.0,
            rss_mb(),
            footprint_mb()
        );
        self.last = live;
    }
}

/// The stand library tiled to `n` tracks, as `smart_scale` tiles it (ids `<id>#<copy>`).
fn stand(n: usize) -> Vec<TrackDescriptor> {
    let golden = lj_smart::golden::Golden::locate().expect("LJ_SMART_GOLDEN");
    let base = golden
        .stream()
        .expect("golden stream")
        .map(|r| r.expect("scenario"))
        .find(|r| r.scenario.library == "L08_eclectic")
        .expect("the L08 stand")
        .library
        .tracks
        .clone();
    (0..n)
        .map(|i| {
            let t = &base[i % base.len()];
            let k = i / base.len();
            if k == 0 {
                t.clone()
            } else {
                TrackDescriptor {
                    id: format!("{}#{k}", t.id),
                    audio_uri: t.audio_uri.as_ref().map(|u| format!("{u}#{k}")),
                    ..t.clone()
                }
            }
        })
        .collect()
}

fn track_of(d: &TrackDescriptor) -> Track {
    Track {
        id: TrackId(d.id.clone()),
        path: PathBuf::from(format!("/music/{}.flac", d.id.replace('#', "-"))),
        title: d.title.clone().unwrap_or_default(),
        artists: d.artist.iter().cloned().collect(),
        credit: None,
        album: d.album.clone(),
        album_artist: d.album_artist.clone(),
        track_number: d.track_number.and_then(|n| u32::try_from(n).ok()),
        disc_number: d.disc_number.and_then(|n| u32::try_from(n).ok()),
        year: d.year,
        original_year: None,
        genre: d.genre.clone(),
        duration_ms: d
            .duration_ms
            .and_then(|n| u64::try_from(n).ok())
            .unwrap_or(0),
        file_size: 1,
        mtime_ms: 0,
        added_ms: 0,
    }
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("data folder");
    for e in std::fs::read_dir(from).expect("the written rows") {
        let e = e.expect("entry");
        std::fs::copy(e.path(), to.join(e.file_name())).expect("copied");
    }
}

fn draw(renderer: &mut iced::Renderer, app: &App) {
    let window = app.size;
    let mut root = app.view();
    let mut tree = Tree::new(&root);
    let node = root
        .as_widget_mut()
        .layout(&mut tree, renderer, &Limits::new(Size::ZERO, window));
    iced::advanced::Renderer::reset(renderer, Rectangle::with_size(window));
    root.as_widget().draw(
        &tree,
        renderer,
        &iced::Theme::Dark,
        &Style {
            text_color: Color::WHITE,
        },
        Layout::new(&node),
        mouse::Cursor::Unavailable,
        &Rectangle::with_size(window),
    );
}

/// Waits until SMART's status satisfies `ready` (and a little more, for its warm-up).
fn settle(app: &App, ready: impl Fn(&lj_smart_service::SmartStatus) -> bool) {
    let until = Instant::now() + Duration::from_secs(120);
    while !ready(&app.deps.smart.status()) {
        assert!(Instant::now() < until, "SMART did not get ready");
        std::thread::sleep(Duration::from_millis(50));
    }
    std::thread::sleep(Duration::from_secs(2));
}

#[test]
#[ignore = "a measurement: needs LATENTJAM_MEMORY_PROBE, LJ_SMART_GOLDEN and the models"]
fn memory_by_owner_with_smart_over_3000_tracks() {
    let Some(rows) = std::env::var_os("LATENTJAM_MEMORY_PROBE").map(PathBuf::from) else {
        return;
    };
    lj_smart::stage::set_heap_probe(heap_live);
    let root = std::env::temp_dir().join(format!("lj-memory-probe-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let dirs = AppDirs {
        data: root.join("data"),
        cache: root.join("cache"),
    };
    copy_dir(&rows, &dirs.data);
    std::fs::create_dir_all(&dirs.cache).expect("cache folder");
    let models = lj_app_analysis::locate_models().expect("the models (LJ_INFER_MODELS)");

    let mut renderer = {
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
    };
    let n: usize = std::env::var("LATENTJAM_MEMORY_PROBE_TRACKS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(3_000);
    let descriptors = stand(n);
    let tracks: Vec<Track> = descriptors.iter().map(track_of).collect();
    let mut log = Log { last: heap_live() };
    log.step("start (renderer, fonts, the stand's rows)");

    {
        let pack = lj_smart_service::load_knowledge(&models).expect("the knowledge pack");
        log.step("the knowledge pack alone, held");
        drop(pack);
        log.step("  and dropped");
    }

    let mut core = PlayerCore::new(
        PlayerConfig {
            data_dir: Some(dirs.data.clone()),
            ..PlayerConfig::default()
        },
        Arc::new(lj_audio::AppDecoders),
        Box::new(lj_audio::NullOutput::new(None)),
    );
    let smart = Arc::new(lj_smart_service::SmartService::start(
        lj_smart_service::ServiceConfig {
            models_dir: Some(models.clone()),
            ..lj_smart_service::ServiceConfig::new(dirs.data.clone())
        },
    ));
    core.set_smart_planner(smart.planner());
    let player = Arc::new(Player::start(core));
    let (answers, answered) = mpsc::channel();
    smart.connect(answers);
    let mut config = lj_app_analysis::Config::for_app(dirs.data.clone());
    config.models_dir = Some(root.join("no-models"));
    let analysis = Arc::new(lj_app_analysis::Analysis::start(config));
    let (mut app, _) = App::boot(Deps {
        dirs: dirs.clone(),
        tag_reader: Arc::new(lj_audio::OwnTagReader),
        player,
        analysis,
        smart,
        outside: Default::default(),
        writing: Default::default(),
    });
    let _ = app.update(Message::X(X::SmartEnabled(false)));
    app.size = Size::new(1280.0, 832.0);
    log.step("window and services started, SMART off");

    let lib = Lib::build(Arc::from(tracks));
    let _ = app.update(Message::LibraryReady(app.scan_generation, Arc::new(lib)));
    log.step(&format!("library ({n} tracks) in the window"));
    app.deps
        .smart
        .set_library_descriptors(descriptors.clone(), HashSet::new(), true);
    std::thread::sleep(Duration::from_secs(1));
    log.step("library in SMART (off)");
    draw(&mut renderer, &app);
    log.step("first frame drawn");
    std::thread::sleep(Duration::from_secs(1));
    log.step("SMART off, steady");

    let _ = app.update(Message::X(X::SmartEnabled(true)));
    settle(&app, |s| s.loaded && s.audio_rows > 0);
    let s = app.deps.smart.status();
    log.step(&format!(
        "SMART on: {} sound, {} text, {:?} Engine B rows",
        s.audio_rows, s.text_rows, s.engine_b_rows
    ));

    // 30 top-ups, each from the last row as the player asks.
    let mut queue: Vec<String> = vec![descriptors[0].id.clone()];
    for token in 1..=30u64 {
        let seed = queue.last().unwrap().clone();
        let request = SmartRequest {
            token,
            seed: Row::new(TrackId(seed)),
            recent_ids: queue
                .iter()
                .rev()
                .skip(1)
                .take(20)
                .rev()
                .map(|id| TrackId(id.clone()))
                .collect(),
            queued: queue.iter().map(|id| TrackId(id.clone())).collect(),
            removed: HashSet::new(),
            pool: None,
            may_continue: true,
            taken: Some(token - 1),
        };
        app.deps.smart.planner().plan(request);
        loop {
            match answered.recv_timeout(Duration::from_secs(120)) {
                Ok(Command::SmartAnswer(a)) if a.token == token => {
                    if let Some(t) = a.track {
                        queue.push(t.id.0);
                    }
                    break;
                }
                Ok(_) => {}
                Err(e) => panic!("no answer: {e}"),
            }
        }
        if token == 1 {
            log.step("first press answered");
        }
    }
    std::thread::sleep(Duration::from_secs(2));
    let s = app.deps.smart.status();
    log.step(&format!(
        "after 30 top-ups ({} queued, Engine B ran: {}, {:?})",
        queue.len(),
        s.engine_b,
        s.last_label
    ));
    draw(&mut renderer, &app);
    log.step("a frame with SMART on");

    let _ = app.update(Message::X(X::SmartEnabled(false)));
    std::thread::sleep(Duration::from_secs(3));
    log.step("SMART switched off again");

    app.deps.smart.shutdown();
    let _ = std::fs::remove_dir_all(&root);
}
