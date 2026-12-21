// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

use super::*;
use std::process::{Command, Stdio};
use std::time::Duration;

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
    let mut f = open_rotated(&log).unwrap();
    f.write_all(b"first run\n").unwrap();
    drop(f);
    let mut f = open_rotated(&log).unwrap();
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
    let f = open_rotated(&log).unwrap();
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

#[test]
fn the_file_stops_at_its_cap_and_says_so_once() {
    let dir = scratch("cap");
    let path = dir.join("capped.log");
    let file = File::create(&path).unwrap();
    let mut capped = Capped::new(file, 100);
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
const CHILD_LINE: &str = "a line of the child";
const GRANDCHILD_LINE: &str = "a line of the child's own process";
const PANIC_MESSAGE: &str = "the child panics on purpose";

/// Not a test of its own: the body of the processes the tests below start.
#[test]
fn child_process_entry() {
    if std::env::var_os(GRANDCHILD_ENV).is_some() {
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
