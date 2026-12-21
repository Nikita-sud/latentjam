// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The program's log: a file in the cache folder that a person can attach to a bug report.
//!
//! Everything the program writes to its standard error goes there: its own notes (`eprintln!`),
//! those of the analysis process (which inherits the same standard error), and a panic's message
//! and place, written by a panic hook before a release build aborts. A packaged app has no
//! standard error anyone sees (Finder and the Dock give it `/dev/null`, a Linux launcher the
//! journal, a Windows window program none at all), so without this a failure is a silent exit.
//!
//! How: at start the standard error is replaced by a pipe, and one thread reads the pipe and
//! writes what comes to the file. The thread sleeps in its read while nothing is written, so it
//! costs nothing at rest; there is no timer and no flushing (every chunk is written as it comes).
//! When the standard error was already somewhere a person put it (a terminal, a file or a pipe of
//! theirs, `2> file`, a console), the same bytes still go there as well: nothing is taken away.
//! On Windows a console is left alone altogether (only debug builds have one); see `windows.rs`.
//!
//! Files, in `<cache>/log/`: `latentjam.log` for this run, and `latentjam.previous.log`, the
//! run before (a crash's log survives the start after it). Each run starts its file afresh, and
//! a file stops growing at [`CAP`]; a panic is still written past it.
//!
//! Nothing here sends anything anywhere: the file stays on the machine until the person attaches
//! it. It holds only what the program wrote to standard error before, plus the header.

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(unix)]
#[path = "unix.rs"]
mod os;
#[cfg(windows)]
#[path = "windows.rs"]
mod os;

#[cfg(test)]
mod tests;

/// The folder under the cache folder.
pub const LOG_DIR: &str = "log";
/// This run's file.
pub const LOG_FILE: &str = "latentjam.log";
/// The run before.
pub const PREVIOUS_LOG_FILE: &str = "latentjam.previous.log";

/// The most a file takes of the program's notes: 1 MiB. A start writes about 1 KB and a normal
/// hour a few lines; a run with trouble (a file that cannot be played, a lost device) adds about
/// a hundred bytes per occurrence, so 1 MiB holds some ten thousand such lines, far more than a
/// bug report needs, and is small enough to attach anywhere (GitHub takes files up to 25 MB).
/// With the previous run's file the log never takes more than about 2 MiB of disk. A note that
/// would cross it is not written, nor any after it; one line says so.
pub const CAP: u64 = 1 << 20;

/// What the header says besides what is read here (the system, the time).
pub struct Header<'a> {
    /// The program's version.
    pub app_version: &'a str,
    /// What draws the window, as far as it is known before the window opens.
    pub renderer: &'a str,
    pub data: &'a Path,
    pub cache: &'a Path,
}

/// Where this OS's log is, for a given cache folder.
pub fn log_path(cache: &Path) -> PathBuf {
    cache.join(LOG_DIR).join(LOG_FILE)
}

/// Where the previous run's log is.
pub fn previous_log_path(cache: &Path) -> PathBuf {
    cache.join(LOG_DIR).join(PREVIOUS_LOG_FILE)
}

/// What [`start`] did.
#[derive(Debug)]
pub struct Started {
    /// The log of this run.
    pub path: PathBuf,
    /// Whether the standard error now goes to it (`false`: a Windows console, left alone; the
    /// file has the header and any panic only).
    pub captures_stderr: bool,
}

static STARTED: OnceLock<()> = OnceLock::new();

/// Starts the log, once per process: moves the last run's file aside, writes the header,
/// sends the standard error to the file and puts the panic hook in place. Call once the data
/// folder is held (a second copy must not move the first one's file aside), after the
/// environment is settled (it starts a thread), and before the analysis process is started (so
/// that it inherits the new standard error). An error leaves the standard error as it was.
pub fn start(header: &Header) -> io::Result<Started> {
    if STARTED.set(()).is_err() {
        return Err(io::Error::other("the log was started already"));
    }
    let path = log_path(header.cache);
    let file = open_rotated(&header.cache.join(LOG_DIR))?;
    let mut capped = Capped::new(file.try_clone()?, CAP);
    capped.write(header_text(header, &os_description(), SystemTime::now()).as_bytes());
    let hook_file = file;
    match os::redirect_stderr()? {
        os::Redirect::Piped {
            reader,
            writer,
            original,
        } => {
            let hook_original = match &original {
                Some(o) => Some(o.try_clone()?),
                None => None,
            };
            install_panic_hook(hook_file, hook_original, false);
            // The pipe's write end is the standard error only once this thread reads it, so
            // nothing writes into a pipe no one empties.
            let spawned = std::thread::Builder::new()
                .name("lj-log".into())
                .stack_size(64 * 1024)
                .spawn(move || pump(reader, capped, original));
            match spawned {
                Ok(_) => {
                    os::make_stderr(writer)?;
                    Ok(Started {
                        path,
                        captures_stderr: true,
                    })
                }
                Err(e) => Err(e),
            }
        }
        os::Redirect::LeftAlone => {
            install_panic_hook(hook_file, None, true);
            Ok(Started {
                path,
                captures_stderr: false,
            })
        }
    }
}

/// Makes `dir`, moves its [`LOG_FILE`] to [`PREVIOUS_LOG_FILE`] (replacing the older one), and
/// opens a new, empty [`LOG_FILE`] for appending.
pub(crate) fn open_rotated(dir: &Path) -> io::Result<File> {
    std::fs::create_dir_all(dir)?;
    let current = dir.join(LOG_FILE);
    match std::fs::rename(&current, dir.join(PREVIOUS_LOG_FILE)) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    // A new file (the cap counts from an empty one), for appending: the panic hook writes
    // through a second handle of the same file, and every write lands at its end.
    OpenOptions::new()
        .create_new(true)
        .append(true)
        .open(&current)
}

/// A file that takes at most `cap` bytes; the write that would cross it is refused, and so is
/// every later one, and one line says so.
pub(crate) struct Capped {
    file: File,
    written: u64,
    cap: u64,
    full: bool,
}

impl Capped {
    pub(crate) fn new(file: File, cap: u64) -> Capped {
        Capped {
            file,
            written: 0,
            cap,
            full: false,
        }
    }

    pub(crate) fn write(&mut self, bytes: &[u8]) {
        if self.full || bytes.is_empty() {
            return;
        }
        if self.written + bytes.len() as u64 > self.cap {
            self.full = true;
            let _ = self.file.write_all(full_line(self.cap).as_bytes());
            return;
        }
        // A failed write (a full disk) loses that note only.
        if self.file.write_all(bytes).is_ok() {
            self.written += bytes.len() as u64;
        }
    }
}

/// The last line of a full log.
pub(crate) fn full_line(cap: u64) -> String {
    format!(
        "\n[log] this file reached its cap of {} KiB: nothing more of this run is written to it \
         (a panic still is)\n",
        cap / 1024
    )
}

/// The pipe's reader: every chunk to the file, and to where the standard error went before (if
/// that is somewhere a person reads). Ends when every write end is closed (never, in practice: the
/// process holds one as its standard error until it ends).
fn pump(mut reader: impl Read, mut log: Capped, mut original: Option<File>) {
    let mut buf = vec![0u8; 8 * 1024];
    loop {
        let n = match reader.read(&mut buf) {
            Ok(0) => return,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return,
        };
        log.write(&buf[..n]);
        if let Some(o) = original.as_mut() {
            // A pipe whose reader went away (`| head`): no longer written to.
            if o.write_all(&buf[..n]).is_err() {
                original = None;
            }
        }
    }
}

/// The panic hook: the panic's message, place and (when `RUST_BACKTRACE` asks for it) the
/// backtrace, straight to the file (past the cap, and not through the pipe, which no one may
/// empty before the abort that follows in a release build) and to where the standard error went
/// before. `chain`: the standard hook too (when the standard error was left alone).
fn install_panic_hook(file: File, original: Option<File>, chain: bool) {
    let previous = chain.then(std::panic::take_hook);
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        let message = info
            .payload()
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| info.payload().downcast_ref::<String>().map(String::as_str))
            .unwrap_or("Box<dyn Any>");
        let place = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "an unknown place".into());
        let backtrace = std::backtrace::Backtrace::capture();
        let text = panic_text(
            thread.name().unwrap_or("<unnamed>"),
            &place,
            message,
            &backtrace,
            SystemTime::now(),
        );
        // `Write` for `&File`: the hook may run on several threads at once.
        let _ = (&file).write_all(text.as_bytes());
        if let Some(o) = &original {
            let _ = (&*o).write_all(text.as_bytes());
        }
        if let Some(previous) = &previous {
            previous(info);
        }
    }));
}

/// What the panic hook writes.
pub(crate) fn panic_text(
    thread: &str,
    place: &str,
    message: &str,
    backtrace: &std::backtrace::Backtrace,
    now: SystemTime,
) -> String {
    let mut text = format!(
        "[panic] {} thread '{thread}' panicked at {place}:\n{message}\n",
        utc(now)
    );
    if backtrace.status() == std::backtrace::BacktraceStatus::Captured {
        text.push_str(&format!("{backtrace}\n"));
    }
    text
}

/// The first lines of the file.
pub(crate) fn header_text(h: &Header, os: &str, now: SystemTime) -> String {
    format!(
        "[log] LatentJam {} started {}\n\
         [log] system: {os}, {} ({})\n\
         [log] renderer: {}\n\
         [log] data {} | cache {}\n",
        h.app_version,
        utc(now),
        std::env::consts::ARCH,
        if cfg!(debug_assertions) {
            "debug build"
        } else {
            "release build"
        },
        h.renderer,
        h.data.display(),
        h.cache.display(),
    )
}

/// `2026-12-21 14:03:07 UTC`.
pub(crate) fn utc(t: SystemTime) -> String {
    let secs = t
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let (days, rest) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    let (y, m, d) = civil_from_days(days);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02} UTC",
        rest / 3600,
        rest / 60 % 60,
        rest % 60
    )
}

/// Year, month and day of a count of days since 1970-01-01 (Howard Hinnant's algorithm).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

/// The system's name and version, as far as it can be read cheaply.
pub fn os_description() -> String {
    os_version()
        .map(|v| format!("{} {v}", std::env::consts::OS))
        .unwrap_or_else(|| std::env::consts::OS.to_string())
}

#[cfg(target_os = "macos")]
fn os_version() -> Option<String> {
    let plist = std::fs::read_to_string("/System/Library/CoreServices/SystemVersion.plist").ok()?;
    plist_string(&plist, "ProductVersion")
}

/// The string after `<key>{key}</key>` in a property list in XML.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn plist_string(plist: &str, key: &str) -> Option<String> {
    let after = &plist[plist.find(&format!("<key>{key}</key>"))?..];
    let start = after.find("<string>")? + "<string>".len();
    let end = after[start..].find("</string>")?;
    Some(after[start..start + end].trim().to_string())
}

#[cfg(target_os = "linux")]
fn os_version() -> Option<String> {
    let release = ["/etc/os-release", "/usr/lib/os-release"]
        .iter()
        .find_map(|p| std::fs::read_to_string(p).ok())
        .and_then(|t| os_release_name(&t));
    let kernel = std::fs::read_to_string("/proc/sys/kernel/osrelease")
        .ok()
        .map(|k| k.trim().to_string());
    match (release, kernel) {
        (Some(r), Some(k)) => Some(format!("{r}, kernel {k}")),
        (Some(r), None) => Some(r),
        (None, Some(k)) => Some(format!("kernel {k}")),
        (None, None) => None,
    }
}

/// `PRETTY_NAME` of an os-release file, without its quotes.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn os_release_name(text: &str) -> Option<String> {
    let value = text
        .lines()
        .find_map(|l| l.strip_prefix("PRETTY_NAME="))?
        .trim();
    let value = value
        .strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .unwrap_or(value);
    (!value.is_empty()).then(|| value.to_string())
}

#[cfg(windows)]
fn os_version() -> Option<String> {
    os::windows_version()
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
fn os_version() -> Option<String> {
    None
}
