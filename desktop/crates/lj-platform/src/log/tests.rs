// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

use super::*;
use std::process::{Command, Stdio};
use std::time::Duration;

fn log_file(file: File, home: &str) -> LogFile {
    LogFile {
        file,
        home: Arc::new(Home::new(&[home], home::System::HERE)),
    }
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("lj-log-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn a_start_moves_the_last_log_aside_and_drops_the_one_before() {
    let dir = scratch("rotate");
    let log = dir.join(LOG_DIR);
    let (mut f, _) = open_rotated(&log).unwrap();
    f.write_all(b"first run\n").unwrap();
    drop(f);
    let (mut f, _) = open_rotated(&log).unwrap();
    f.write_all(b"second run\n").unwrap();
    drop(f);
    assert_eq!(
        std::fs::read_to_string(log.join(PREVIOUS_LOG_FILE)).unwrap(),
        "first run\n"
    );
    assert_eq!(
        std::fs::read_to_string(log.join(LOG_FILE)).unwrap(),
        "second run\n"
    );
    let (f, _) = open_rotated(&log).unwrap();
    drop(f);
    // Two generations only: the first run's file is gone, the new one is empty.
    assert_eq!(
        std::fs::read_to_string(log.join(PREVIOUS_LOG_FILE)).unwrap(),
        "second run\n"
    );
    assert_eq!(std::fs::read_to_string(log.join(LOG_FILE)).unwrap(), "");
    assert_eq!(std::fs::read_dir(&log).unwrap().count(), 2);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The logs of earlier runs cannot be moved (here a folder stands where the older one goes; on
/// Windows a program holds one of them open): this run is logged all the same, no earlier run's
/// lines are touched, and once they can be moved the extra file is the previous log.
#[test]
fn a_run_that_cannot_move_the_older_logs_is_logged_beside_them() {
    let dir = scratch("rotate-refused");
    let log = dir.join(LOG_DIR);
    let read = |name: &str| std::fs::read_to_string(log.join(name)).unwrap();
    let start = |line: &str| {
        let (mut f, path) = open_rotated(&log).unwrap();
        writeln!(f, "{line}").unwrap();
        path
    };
    let blocked = log.join(PREVIOUS_LOG_FILE);
    std::fs::create_dir_all(blocked.join("busy")).unwrap();
    std::fs::write(log.join(LOG_FILE), "first run\n").unwrap();
    assert_eq!(start("second run"), log.join(EXTRA_LOG_FILE));
    assert_eq!(start("third run"), log.join(EXTRA_LOG_FILE));
    assert_eq!(read(LOG_FILE), "first run\n");
    let extra = read(EXTRA_LOG_FILE);
    assert!(
        extra.contains("second run\n") && extra.ends_with("third run\n"),
        "{extra}"
    );
    // Never without bound, and never emptied without a word.
    std::fs::write(log.join(EXTRA_LOG_FILE), vec![b'x'; CAP as usize]).unwrap();
    start("fourth run");
    let extra = read(EXTRA_LOG_FILE);
    assert!(
        extra.len() < 1024 && extra.contains("were dropped"),
        "{extra}"
    );
    // The files can be moved again.
    std::fs::remove_dir_all(&blocked).unwrap();
    assert_eq!(start("fifth run"), log.join(LOG_FILE));
    assert_eq!(read(LOG_FILE), "fifth run\n");
    assert_eq!(read(PREVIOUS_LOG_FILE), extra);
    assert_eq!(std::fs::read_dir(&log).unwrap().count(), 2);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_file_stops_at_its_cap_and_says_so_once() {
    let dir = scratch("cap");
    let path = dir.join("capped.log");
    let file = File::create(&path).unwrap();
    let mut capped = Capped::new(log_file(file, ""), 100);
    capped.write(&[b'a'; 60]);
    capped.write(&[b'b'; 40]);
    // The cap exactly: written. One byte more: refused, and every later write too.
    capped.write(b"c");
    capped.write(b"d");
    capped.write(&[b'e'; 500]);
    drop(capped);
    let text = std::fs::read_to_string(&path).unwrap();
    let expected = format!("{}{}{}", "a".repeat(60), "b".repeat(40), full_line(100));
    assert_eq!(text, expected);
    assert_eq!(text.matches("reached its cap").count(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_cap_is_one_mebibyte() {
    assert_eq!(CAP, 1024 * 1024);
    assert!(full_line(CAP).contains("1024 KiB"));
}

#[test]
fn the_header_names_the_version_the_system_the_renderer_and_the_folders() {
    let data = PathBuf::from("/d/data");
    let cache = PathBuf::from("/d/cache");
    let h = Header {
        app_version: "0.1.0-alpha.9",
        renderer: "tiny-skia (asked for)",
        data: &data,
        cache: &cache,
    };
    // 2026-12-21 14:03:07 UTC.
    let t = UNIX_EPOCH + Duration::from_secs(1_797_861_787);
    let text = header_text(&h, "macos 27.2", t);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(
        lines[0],
        "[log] LatentJam 0.1.0-alpha.9 started 2026-12-21 14:03:07 UTC"
    );
    assert!(lines[1].starts_with(&format!(
        "[log] system: macos 27.2, {} (",
        std::env::consts::ARCH
    )));
    assert_eq!(lines[2], "[log] renderer: tiny-skia (asked for)");
    assert_eq!(
        lines[3],
        format!("[log] data {} | cache {}", data.display(), cache.display())
    );
    assert_eq!(lines.len(), 4);
}

#[test]
fn utc_dates_are_right_around_leap_days() {
    assert_eq!(utc(UNIX_EPOCH), "1970-01-01 00:00:00 UTC");
    // 2024-02-29 23:59:59 and the second after.
    let t = UNIX_EPOCH + Duration::from_secs(1_709_251_199);
    assert_eq!(utc(t), "2024-02-29 23:59:59 UTC");
    assert_eq!(utc(t + Duration::from_secs(1)), "2024-03-01 00:00:00 UTC");
}

#[test]
fn the_system_is_described() {
    let d = os_description();
    assert!(d.starts_with(std::env::consts::OS), "{d}");
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    assert!(d.len() > std::env::consts::OS.len(), "no version read: {d}");
}

#[test]
fn version_files_are_read() {
    let plist = "<dict>\n\t<key>ProductName</key>\n\t<string>macOS</string>\n\t\
                 <key>ProductVersion</key>\n\t<string>27.2</string>\n</dict>";
    assert_eq!(
        plist_string(plist, "ProductVersion").as_deref(),
        Some("27.2")
    );
    assert_eq!(plist_string(plist, "Missing"), None);
    let release = "NAME=\"Ubuntu\"\nPRETTY_NAME=\"Ubuntu 24.04.1 LTS\"\nID=ubuntu\n";
    assert_eq!(
        os_release_name(release).as_deref(),
        Some("Ubuntu 24.04.1 LTS")
    );
    assert_eq!(
        os_release_name("PRETTY_NAME=Arch Linux\n").as_deref(),
        Some("Arch Linux")
    );
    assert_eq!(os_release_name("ID=x\n"), None);
}

#[test]
fn a_panic_is_written_with_its_place() {
    let bt = std::backtrace::Backtrace::disabled();
    let text = panic_text("main", "src/x.rs:3:9", "boom", &bt, UNIX_EPOCH);
    assert_eq!(
        text,
        "[panic] 1970-01-01 00:00:00 UTC thread 'main' panicked at src/x.rs:3:9:\nboom\n"
    );
}

// A process of its own (this test binary, started again) starts the log, writes a line, has a
// process of its own write one (as the analysis process does), and panics. Both lines and the
// panic must be in the file, and, when its standard error was a pipe, in the pipe too.

const CHILD_ENV: &str = "LJ_LOG_TEST_CHILD";
const GRANDCHILD_ENV: &str = "LJ_LOG_TEST_GRANDCHILD";
const CHILD_TEST: &str = "log::tests::child_process_entry";
const EXIT_ENV: &str = "LJ_LOG_TEST_EXIT";
const CHILD_LINE: &str = "a line of the child";
const GRANDCHILD_LINE: &str = "a line of the child's own process";
const PANIC_MESSAGE: &str = "the child panics on purpose";

/// Not a test of its own: the body of the processes the tests below start.
#[test]
fn child_process_entry() {
    if let Some(what) = std::env::var_os(GRANDCHILD_ENV) {
        if what == "home" {
            // What a library prints, in as many writes as it likes.
            let home = std::env::home_dir().unwrap();
            let line = format!("other at {}\n", home.join("Music").display());
            for piece in line.as_bytes().chunks(3) {
                io::stderr().write_all(piece).unwrap();
            }
            return;
        }
        if what == "many" {
            for i in 0..OTHER_LINES {
                eprintln!("other says line {i} of its last ones");
            }
            return;
        }
        eprintln!("{GRANDCHILD_LINE}");
        return;
    }
    let Some(home) = std::env::var_os(CHILD_ENV) else {
        return;
    };
    let home = PathBuf::from(home);
    let (data, cache) = (home.join("data"), home.join("cache"));
    let started = start(&Header {
        app_version: "test",
        renderer: "none",
        data: &data,
        cache: &cache,
    })
    .unwrap();
    assert!(started.captures_stderr);
    if let Some(how) = std::env::var_os(EXIT_ENV) {
        return end_at_once(&how.to_string_lossy());
    }
    eprintln!("{CHILD_LINE}");
    let status = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", CHILD_TEST, "--nocapture"])
        .env(GRANDCHILD_ENV, "1")
        .env_remove(CHILD_ENV)
        .stdout(Stdio::null())
        .status()
        .unwrap();
    assert!(status.success());
    // The lines pass through the pipe's thread: wait until they are in the file, so the test
    // sees what the capture does and not how fast that thread is.
    for _ in 0..1000 {
        let text = std::fs::read_to_string(&started.path).unwrap_or_default();
        if text.contains(CHILD_LINE) && text.contains(GRANDCHILD_LINE) {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("{PANIC_MESSAGE}");
}

fn run_child(name: &str, stderr: Stdio) -> (PathBuf, std::process::Output) {
    let home = scratch(name);
    let out = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", CHILD_TEST, "--nocapture"])
        .env(CHILD_ENV, &home)
        .env_remove(GRANDCHILD_ENV)
        .env_remove("RUST_BACKTRACE")
        .stdout(Stdio::null())
        .stderr(stderr)
        .output()
        .unwrap();
    (home, out)
}

fn assert_logged(text: &str) {
    assert!(text.starts_with("[log] LatentJam test started "), "{text}");
    assert!(text.contains(CHILD_LINE), "{text}");
    assert!(text.contains(GRANDCHILD_LINE), "{text}");
    assert!(text.contains(PANIC_MESSAGE), "{text}");
    let place = format!("log{}tests.rs:", std::path::MAIN_SEPARATOR);
    assert!(
        text.contains("[panic] ") && text.contains(&place),
        "no place in: {text}"
    );
}

#[test]
fn a_child_that_panics_leaves_its_lines_and_its_panic_in_the_file() {
    let (home, out) = run_child("child-null", Stdio::null());
    assert!(!out.status.success());
    let text = std::fs::read_to_string(log_path(&home.join("cache"))).unwrap();
    assert_logged(&text);
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn a_standard_error_someone_reads_gets_everything_too() {
    let (home, out) = run_child("child-pipe", Stdio::piped());
    assert!(!out.status.success());
    let text = std::fs::read_to_string(log_path(&home.join("cache"))).unwrap();
    assert_logged(&text);
    let piped = String::from_utf8_lossy(&out.stderr);
    assert!(piped.contains(CHILD_LINE), "{piped}");
    assert!(piped.contains(GRANDCHILD_LINE), "{piped}");
    assert!(piped.contains(PANIC_MESSAGE), "{piped}");
    // The header is the file's, not the pipe's.
    assert!(!piped.contains("[log] LatentJam"), "{piped}");
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn a_second_start_in_one_process_is_refused() {
    // The test process itself never starts the log (it would take the harness's standard
    // error): only the guard is checked, through a start the guard already refuses.
    let _ = STARTED.set(());
    let dir = scratch("twice");
    let r = start(&Header {
        app_version: "test",
        renderer: "none",
        data: &dir,
        cache: &dir,
    });
    assert!(r.is_err());
    assert!(!log_path(&dir).exists());
    let _ = std::fs::remove_dir_all(&dir);
}

// ----- the last lines of a process that ends -----

const LAST_LINES: usize = 20;

fn last_line(who: &str, i: usize) -> String {
    format!("{who} says line {i} of its last ones")
}

/// In a child whose last lines are all asked for: how long it waits for them. A machine busy with
/// other tests can hold a write up for longer than [`FINISH_BOUND`], after which a program may
/// lose them: one run in two hundred did on a hosted Windows machine.
pub(super) static LONGER_BOUND: OnceLock<Duration> = OnceLock::new();

/// The child's body for the tests below: its last lines, and it ends without waiting for them.
fn end_at_once(how: &str) {
    if how != "panic-unread" {
        let _ = LONGER_BOUND.set(20 * FINISH_BOUND);
    }
    match how {
        // A process of its own keeps writing while this one ends, each line in several writes.
        "with-other" => {
            let mut other = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", CHILD_TEST, "--nocapture"])
                .env(GRANDCHILD_ENV, "many")
                .env_remove(CHILD_ENV)
                .stdout(Stdio::null())
                .spawn()
                .unwrap();
            while other.try_wait().unwrap().is_none() {
                finish();
            }
        }
        // The home folder in everything that gets into the log, a panic's message too.
        "home" => {
            let other = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", CHILD_TEST, "--nocapture"])
                .env(GRANDCHILD_ENV, "home")
                .env_remove(CHILD_ENV)
                .stdout(Stdio::null())
                .status();
            assert!(other.unwrap().success());
            let home = std::env::home_dir().unwrap();
            let song = home.join("Music").join("Song.mp3");
            eprintln!("child at {}", song.display());
            eprintln!("child debug {song:?}");
            std::panic::set_hook({
                let hook = std::panic::take_hook();
                Box::new(move |info| {
                    hook(info);
                    std::process::exit(3);
                })
            });
            panic!("{PANIC_MESSAGE} at {}", song.display());
        }
        "panic" => {
            for i in 0..LAST_LINES {
                eprintln!("{}", last_line("child", i));
            }
            std::panic::set_hook({
                let hook = std::panic::take_hook();
                // As a release build: the process ends with the hook.
                Box::new(move |info| {
                    hook(info);
                    std::process::exit(3);
                })
            });
            panic!("{PANIC_MESSAGE}");
        }
        // Notes on another thread until nothing takes them any more, and then a panic.
        "panic-unread" => {
            std::thread::spawn(|| loop {
                eprintln!("{}", "x".repeat(1023));
            });
            std::thread::sleep(Duration::from_millis(500));
            std::panic::set_hook({
                let hook = std::panic::take_hook();
                Box::new(move |info| {
                    hook(info);
                    std::process::exit(3);
                })
            });
            panic!("{PANIC_MESSAGE}");
        }
        _ => {}
    }
    for i in 0..LAST_LINES {
        eprintln!("{}", last_line("child", i));
    }
    finish();
    std::process::exit(3);
}

fn run_ending(name: &str, how: &str) -> (String, String) {
    let home = scratch(name);
    let out = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", CHILD_TEST, "--nocapture"])
        .env(CHILD_ENV, &home)
        .env(EXIT_ENV, how)
        .env_remove(GRANDCHILD_ENV)
        .env_remove("RUST_BACKTRACE")
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(3));
    let text = std::fs::read(log_path(&home.join("cache"))).unwrap();
    let _ = std::fs::remove_dir_all(&home);
    (
        String::from_utf8(text).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
    )
}

/// Every one of a process's last lines is in the file and in the terminal, whichever way it
/// ends. Without the wait one run in some twenty lost its last line.
#[test]
fn the_last_lines_of_a_process_that_ends_are_kept() {
    for run in 0..100 {
        for how in ["exit", "panic"] {
            let (file, terminal) = run_ending("last-lines", how);
            for text in [&file, &terminal] {
                for i in 0..LAST_LINES {
                    let line = last_line("child", i);
                    assert!(text.lines().any(|l| l == line), "{how} {run}: {text}");
                }
                assert!(!text.contains("log-mark") && !text.contains('\0'), "{text}");
            }
        }
    }
}

/// A panic while whoever reads the terminal's end has stopped reading (`2>&1 | less`, Ctrl+S) and
/// every pipe is full: the panic is in the file and the process ends all the same. It used to
/// wait for that reader for good, a window that no longer answers instead of a crash.
#[test]
fn a_panic_ends_the_process_though_no_one_reads_its_standard_error() {
    let home = scratch("panic-unread");
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", CHILD_TEST, "--nocapture"])
        .env(CHILD_ENV, &home)
        .env(EXIT_ENV, "panic-unread")
        .env_remove(GRANDCHILD_ENV)
        .env_remove("RUST_BACKTRACE")
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // Its standard error stays open and unread.
    let began = std::time::Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break Some(status);
        }
        if began.elapsed() > Duration::from_secs(20) {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let text = std::fs::read(log_path(&home.join("cache"))).unwrap();
    let _ = std::fs::remove_dir_all(&home);
    assert!(String::from_utf8_lossy(&text).contains(PANIC_MESSAGE));
    let status = status.expect("the process still ran 20 s after its panic");
    assert_eq!(status.code(), Some(3));
}

/// The user's home folder is `~` in the log of a real process: in its header, in the lines of the
/// process and of one it started, and in the panic; and in the log an older version left. Where
/// the standard error went before, it is as it was written.
#[test]
fn the_home_folder_is_a_tilde_everywhere_in_the_log() {
    let root = scratch("home");
    let home = root.join("Ann Lee");
    let cache = home.join("cache");
    std::fs::create_dir_all(cache.join(LOG_DIR)).unwrap();
    let older = format!("older {}\n", home.join("a.mp3").display());
    std::fs::write(log_path(&cache), &older).unwrap();
    let out = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", CHILD_TEST, "--nocapture"])
        .env(CHILD_ENV, &home)
        .env(EXIT_ENV, "home")
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .env_remove(GRANDCHILD_ENV)
        .env_remove("RUST_BACKTRACE")
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(3));
    let text = std::fs::read_to_string(log_path(&cache)).unwrap();
    let previous = std::fs::read_to_string(previous_log_path(&cache)).unwrap();
    let files = std::fs::read_dir(cache.join(LOG_DIR)).unwrap().count();
    let _ = std::fs::remove_dir_all(&root);
    let sep = std::path::MAIN_SEPARATOR;
    for line in [
        format!("[log] data ~{sep}data | cache ~{sep}cache\n"),
        format!("other at ~{sep}Music\n"),
        format!("child at ~{sep}Music{sep}Song.mp3\n"),
        format!("child debug {:?}\n", format!("~{sep}Music{sep}Song.mp3")),
        format!("\n{PANIC_MESSAGE} at ~{sep}Music{sep}Song.mp3\n"),
    ] {
        assert!(text.contains(&line), "no {line:?} in: {text}");
    }
    assert!(!text.contains("Ann"), "{text}");
    assert_eq!(previous, format!("older ~{sep}a.mp3\n"));
    assert_eq!(files, 2);
    let terminal = String::from_utf8(out.stderr).unwrap();
    assert!(terminal.contains(&format!("child at {}", home.display())));
}

/// Marks that go in while another process writes its lines in pieces split none of them.
#[test]
fn the_wait_splits_no_line_of_another_process() {
    let (file, terminal) = run_ending("other-lines", "with-other");
    for text in [&file, &terminal] {
        let others: Vec<&str> = text.lines().filter(|l| l.contains("other says")).collect();
        let expected: Vec<String> = (0..OTHER_LINES).map(|i| last_line("other", i)).collect();
        assert_eq!(others, expected);
        assert!(!text.contains("log-mark") && !text.contains('\0'));
    }
}

const OTHER_LINES: usize = 2_000;

/// A mark cut anywhere by the reads is taken out whole, and what only begins like one stays.
#[test]
fn a_mark_is_taken_out_however_the_reads_cut_it() {
    struct Pieces(Vec<Vec<u8>>);
    impl Read for Pieces {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if self.0.is_empty() {
                return Ok(0);
            }
            let piece = self.0.remove(0);
            buf[..piece.len()].copy_from_slice(&piece);
            Ok(piece.len())
        }
    }
    let dir = scratch("marks");
    let mut stream = b"one ".to_vec();
    stream.extend_from_slice(MARK);
    stream.extend_from_slice(b"line\n");
    stream.extend_from_slice(MARK);
    stream.extend_from_slice(MARK);
    stream.extend_from_slice(&MARK[..5]);
    stream.extend_from_slice(b"\n");
    stream.extend_from_slice(&MARK[..3]);
    let mut expected = b"one line\n".to_vec();
    expected.extend_from_slice(&MARK[..5]);
    expected.extend_from_slice(b"\n");
    expected.extend_from_slice(&MARK[..3]);
    for size in 1..=stream.len() {
        let path = dir.join(format!("{size}.log"));
        let marks = Marks::default();
        pump(
            Pieces(stream.chunks(size).map(<[u8]>::to_vec).collect()),
            Capped::new(log_file(File::create(&path).unwrap(), ""), CAP),
            None,
            &marks,
        );
        assert_eq!(std::fs::read(&path).unwrap(), expected, "pieces of {size}");
        assert_eq!(*marks.seen.lock().unwrap(), 3);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A pump that is stuck, with the pipe full: the wait ends at its bound.
#[test]
fn a_stuck_pump_does_not_hold_the_end_up() {
    let (reader, writer) = io::pipe().unwrap();
    let mut filling = writer.try_clone().unwrap();
    std::thread::spawn(move || while filling.write_all(&[b'x'; 1024]).is_ok() {});
    std::thread::sleep(Duration::from_millis(200));
    let capture = Capture::new(writer, Arc::default(), None);
    let began = std::time::Instant::now();
    assert!(!capture.drain(Duration::from_millis(100)));
    assert!(began.elapsed() < Duration::from_secs(5));
    drop(reader);
}

#[test]
fn the_log_shown_is_this_runs_then_the_folder_then_nothing() {
    let cache = scratch("to-show");
    let dir = cache.join(LOG_DIR);
    assert_eq!(to_show_of(None, &cache), None, "no folder");
    // An earlier run's log is there, this run has none: the folder, not that file.
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(LOG_FILE), "an earlier run\n").unwrap();
    assert_eq!(to_show_of(None, &cache), Some(dir.clone()));
    // This run's own file, whichever name it had to take.
    for name in [LOG_FILE, EXTRA_LOG_FILE] {
        let file = dir.join(name);
        std::fs::write(&file, "this run\n").unwrap();
        assert_eq!(to_show_of(Some(&file), &cache), Some(file.clone()));
        std::fs::remove_file(&file).unwrap();
        assert_eq!(to_show_of(Some(&file), &cache), Some(dir.clone()));
    }
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(to_show_of(Some(&dir.join(LOG_FILE)), &cache), None);
    let _ = std::fs::remove_dir_all(&cache);
}
