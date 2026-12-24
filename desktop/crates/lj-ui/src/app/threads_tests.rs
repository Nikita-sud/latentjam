// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! No thread is left behind by a closed window: twenty windows are opened over a synthetic
//! library and closed, and the process has as many threads after as before (give or take the
//! test harness's own). The count is taken in a process of its own, so that no other test's
//! windows are counted.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use lj_core::{AppDirs, Track, TrackId};
use lj_player::{Player, PlayerConfig, PlayerCore};

use crate::app::library::Lib;
use crate::app::{App, Message};
use crate::Deps;

const CHILD: &str = "LJ_UI_THREADS_CHILD";
const WINDOWS: usize = 20;
/// Threads the runtime may keep after the windows are gone, whatever they did: the standard
/// library's own (none today) and a wake of the allocator's; a leak of one per window is 20.
const SLACK: usize = 2;

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("lj-threads-{}-{name}", std::process::id()));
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

fn tracks(folder: &Path) -> Vec<Track> {
    (0..40)
        .map(|n| {
            let path = folder.join(format!("t{n:02}.mp3"));
            Track {
                id: TrackId(path.to_string_lossy().into_owned()),
                path,
                title: format!("Piece {n}"),
                artists: vec![format!("Ensemble {}", n % 5)],
                credit: None,
                album: Some(format!("Album {}", n % 7)),
                album_artist: None,
                track_number: Some(1),
                disc_number: None,
                year: Some(1980 + n % 30),
                original_year: None,
                genre: Some("Rock".to_string()),
                duration_ms: 200_000,
                file_size: 1,
                mtime_ms: 0,
                added_ms: 0,
            }
        })
        .collect()
}

/// One window over the library, its start-up work done, then closed.
fn open_and_close(root: &Path) {
    let (mut a, _tasks) = App::boot(deps(root));
    let lib = Lib::build(Arc::from(tracks(&root.join("music"))));
    let _ = a.update(Message::LibraryReady(a.scan_generation, Arc::new(lib)));
    a.search_run_all();
    let _ = a.update(Message::Nothing);
}

#[cfg(target_os = "linux")]
fn threads() -> (usize, Vec<String>) {
    let mut names = Vec::new();
    for entry in std::fs::read_dir("/proc/self/task").expect("the task list") {
        let path = entry.expect("a task").path().join("comm");
        names.push(
            std::fs::read_to_string(path)
                .unwrap_or_default()
                .trim()
                .to_string(),
        );
    }
    (names.len(), names)
}

#[cfg(target_os = "macos")]
fn threads() -> (usize, Vec<String>) {
    // Mach's own list of the task's threads; the names through pthreads.
    unsafe extern "C" {
        static mach_task_self_: u32;
        fn task_threads(task: u32, list: *mut *mut u32, count: *mut u32) -> i32;
        fn mach_port_deallocate(task: u32, name: u32) -> i32;
        fn vm_deallocate(task: u32, address: usize, size: usize) -> i32;
        fn pthread_from_mach_thread_np(port: u32) -> usize;
        fn pthread_getname_np(thread: usize, name: *mut u8, len: usize) -> i32;
    }
    let mut list: *mut u32 = std::ptr::null_mut();
    let mut count: u32 = 0;
    // SAFETY: the calls are given the task's own port and out-pointers to fill; the list the
    // kernel returns is read within its length and given back.
    unsafe {
        let task = mach_task_self_;
        assert_eq!(task_threads(task, &mut list, &mut count), 0, "task_threads");
        let ports = std::slice::from_raw_parts(list, count as usize);
        let mut names = Vec::with_capacity(ports.len());
        for &port in ports {
            let mut buf = [0u8; 64];
            let thread = pthread_from_mach_thread_np(port);
            if thread != 0 {
                pthread_getname_np(thread, buf.as_mut_ptr(), buf.len());
            }
            let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
            names.push(String::from_utf8_lossy(&buf[..end]).into_owned());
            mach_port_deallocate(task, port);
        }
        vm_deallocate(
            task,
            list as usize,
            count as usize * std::mem::size_of::<u32>(),
        );
        (count as usize, names)
    }
}

#[test]
fn closed_windows_leave_no_thread_behind() {
    if std::env::var_os(CHILD).is_none() {
        // The count in a process of its own: the other tests open windows of their own.
        let out = std::process::Command::new(std::env::current_exe().expect("this test"))
            .args([
                "app::threads_tests::closed_windows_leave_no_thread_behind",
                "--exact",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(CHILD, "1")
            .output()
            .expect("the test in a process of its own");
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(out.status.success(), "{text}");
        assert!(text.contains("1 passed"), "{text}");
        return;
    }
    let root = scratch("windows");
    // One window first: what a process keeps for good once any window was open (the font
    // system, iced's own pools) is not a window's leak.
    open_and_close(&root);
    let (start, start_names) = settle(usize::MAX);
    for _ in 0..WINDOWS {
        open_and_close(&root);
    }
    let (end, end_names) = settle(start + SLACK);
    let _ = std::fs::remove_dir_all(&root);
    eprintln!("threads: {start} before, {end} after {WINDOWS} windows");
    assert!(
        end <= start + SLACK,
        "{end} threads after {WINDOWS} windows, {start} before\nbefore: {start_names:?}\nafter: {end_names:?}"
    );
}

/// The count once the closed windows' threads had their time to end (at most
/// [`crate::test_wait::SLOW_MACHINE`]), or at once when it is already at most `enough`.
fn settle(enough: usize) -> (usize, Vec<String>) {
    let deadline = Instant::now() + crate::test_wait::SLOW_MACHINE;
    let mut last = threads();
    let mut steady = 0;
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
        let now = threads();
        if enough != usize::MAX && now.0 <= enough {
            return now;
        }
        steady = if now.0 == last.0 { steady + 1 } else { 0 };
        last = now;
        // A steady count for two seconds while no bound was asked for: settled.
        if enough == usize::MAX && steady >= 20 {
            break;
        }
    }
    last
}
