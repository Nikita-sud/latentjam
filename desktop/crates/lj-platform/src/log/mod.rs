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
//! What was written last is still in the pipe for a moment, and a process that ends takes the
//! reading thread with it: [`finish`], called where the program ends, waits (within
//! [`FINISH_BOUND`]) until everything written so far is in the file. The panic hook does the same.
//!
//! Files, in `<cache>/log/`: `latentjam.log` for this run, and `latentjam.previous.log`, the
//! run before (a crash's log survives the start after it). A run that cannot move those (another
//! program holds one of them) writes `latentjam.extra.log` instead, until a start can again; that
//! one then is the run before. Each run starts its file afresh, and a file stops growing at [`CAP`]; a panic is still written past it.
//!
//! Nothing here sends anything anywhere: the file stays on the machine until the person attaches
//! it. It holds only what the program wrote to standard error before, plus the header, with the
//! user's home folder as `~` ([`home`]): the names of songs and folders stay, the user's does not.

use std::fs::{File, OpenOptions};
use std::io::{self, PipeWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use home::{Home, Masking};

#[cfg(unix)]
#[path = "unix.rs"]
mod os;
#[cfg(windows)]
#[path = "windows.rs"]
mod os;

mod home;

#[cfg(test)]
mod tests;

/// The folder under the cache folder.
pub const LOG_DIR: &str = "log";
/// This run's file.
pub const LOG_FILE: &str = "latentjam.log";
/// The run before.
pub const PREVIOUS_LOG_FILE: &str = "latentjam.previous.log";
/// This run's file while the other two cannot be moved (see [`open_rotated`]).
pub const EXTRA_LOG_FILE: &str = "latentjam.extra.log";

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

/// Where this OS's log is, for a given cache folder (unless it had to go to [`EXTRA_LOG_FILE`]).
pub fn log_path(cache: &Path) -> PathBuf {
    cache.join(LOG_DIR).join(LOG_FILE)
}

/// Where the previous run's log is.
pub fn previous_log_path(cache: &Path) -> PathBuf {
    cache.join(LOG_DIR).join(PREVIOUS_LOG_FILE)
}

/// What to show of the log in the file manager: this run's file; the log's folder when this run
/// has none (it could not be opened, or was removed meanwhile), so that an earlier run's is not
/// taken for it; `None` when there is no folder either.
pub fn to_show(cache: &Path) -> Option<PathBuf> {
    to_show_of(THIS_RUN.get().map(PathBuf::as_path), cache)
}

fn to_show_of(this_run: Option<&Path>, cache: &Path) -> Option<PathBuf> {
    if let Some(file) = this_run.filter(|f| f.is_file()) {
        return Some(file.to_path_buf());
    }
    Some(cache.join(LOG_DIR)).filter(|d| d.is_dir())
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

/// The file this run's log is in, once there is one.
static THIS_RUN: OnceLock<PathBuf> = OnceLock::new();

/// The capture of this process's standard error, once it runs.
static CAPTURE: OnceLock<Capture> = OnceLock::new();

/// The longest [`finish`] waits. The pipe holds at most 64 KiB (Linux, macOS; 4 KiB on Windows):
/// a cache folder that takes 1 MiB/s, slow for a network share, has them in 62 ms, and this is
/// eight times that. A reader that has not caught up by then is stuck (a share that went away, a
/// terminal stopped with Ctrl+S), and a quit does not wait for it; half a second is little beside
/// the five seconds Windows gives a program at the end of a session.
pub const FINISH_BOUND: Duration = Duration::from_millis(500);

/// Waits until everything written to the standard error so far is in the log (and where the
/// standard error went before), at most [`FINISH_BOUND`]. Call it where the program ends, after
/// its last words. Without a log, or with a console left alone, it does nothing. What is written
/// afterwards still goes to the log, as before.
pub fn finish() {
    if let Some(capture) = CAPTURE.get() {
        capture.drain(finish_bound());
    }
}

fn finish_bound() -> Duration {
    #[cfg(test)]
    if let Some(longer) = tests::LONGER_BOUND.get() {
        return *longer;
    }
    FINISH_BOUND
}

/// What [`finish`] puts into the pipe: the pump takes it out again and writes it nowhere. One
/// write of fewer than 512 bytes (POSIX's least `PIPE_BUF`) is never mixed with another
/// process's; it can land between two pieces of a line another thread or process is writing, and
/// taking it out joins them again. It begins with a byte no note holds.
const MARK: &[u8] = b"\0\x01latentjam-log-mark\x01\0";

/// How many marks the pump has met.
#[derive(Default)]
pub(crate) struct Marks {
    seen: Mutex<u64>,
    more: Condvar,
}

impl Marks {
    fn met(&self) {
        *self.seen.lock().unwrap_or_else(PoisonError::into_inner) += 1;
        self.more.notify_all();
    }
}

/// A pipe with a pump at its other end, and the marks that go through it.
pub(crate) struct Capture {
    writer: Arc<PipeWriter>,
    marks: Arc<Marks>,
    /// Marks asked for.
    asked: Mutex<u64>,
    /// The pump's thread, which cannot wait for itself.
    pump: Option<std::thread::ThreadId>,
}

impl Capture {
    pub(crate) fn new(
        writer: PipeWriter,
        marks: Arc<Marks>,
        pump: Option<std::thread::ThreadId>,
    ) -> Capture {
        Capture {
            writer: Arc::new(writer),
            marks,
            asked: Mutex::new(0),
            pump,
        }
    }

    /// Puts a mark into the pipe and waits until the pump met it: then everything written
    /// before is out. `false`: not within `bound`.
    pub(crate) fn drain(&self, bound: Duration) -> bool {
        if self.pump == Some(std::thread::current().id()) {
            return false;
        }
        // The number is taken before the mark is written: whichever marks are met first, once
        // this many are, one of them was written after what this caller wrote.
        let number = {
            let mut asked = self.asked.lock().unwrap_or_else(PoisonError::into_inner);
            *asked += 1;
            *asked
        };
        // On a thread of its own: a full pipe no one empties blocks the write for good.
        let writer = Arc::clone(&self.writer);
        let sent = std::thread::Builder::new()
            .name("lj-log-end".into())
            .stack_size(64 * 1024)
            .spawn(move || {
                let _ = (&*writer).write_all(MARK);
            });
        if sent.is_err() {
            return false;
        }
        let seen = self
            .marks
            .seen
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let (seen, _) = self
            .marks
            .more
            .wait_timeout_while(seen, bound, |seen| *seen < number)
            .unwrap_or_else(PoisonError::into_inner);
        *seen >= number
    }
}

/// Starts the log, once per process: moves the last run's file aside, writes the header,
/// sends the standard error to the file and puts the panic hook in place. Call once the data
/// folder is held (a second copy must not move the first one's file aside), after the
/// environment is settled (it starts a thread), and before the analysis process is started (so
/// that it inherits the new standard error). An error leaves the standard error as it was.
pub fn start(header: &Header) -> io::Result<Started> {
    if STARTED.set(()).is_err() {
        return Err(io::Error::other("the log was started already"));
    }
    let (file, path) = open_rotated(&header.cache.join(LOG_DIR))?;
    let _ = THIS_RUN.set(path.clone());
    let home = Arc::new(Home::of_this_user());
    mask_previous(&header.cache.join(LOG_DIR), &home);
    let file = LogFile { file, home };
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
            let marks = Arc::new(Marks::default());
            let for_marks = writer.try_clone()?;
            let spawned = {
                let marks = Arc::clone(&marks);
                std::thread::Builder::new()
                    .name("lj-log".into())
                    .stack_size(64 * 1024)
                    .spawn(move || pump(reader, capped, original, &marks))
            };
            match spawned {
                Ok(thread) => {
                    os::make_stderr(writer)?;
                    let _ = CAPTURE.set(Capture::new(for_marks, marks, Some(thread.thread().id())));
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
/// opens a new, empty [`LOG_FILE`] for appending; with the file's path.
///
/// When one of the two cannot be moved (on Windows a program that shows or uploads it may hold
/// it), nothing of them is lost: this run goes to [`EXTRA_LOG_FILE`], after what earlier such runs
/// left there. The next start that can move the files makes that one the previous log.
pub(crate) fn open_rotated(dir: &Path) -> io::Result<(File, PathBuf)> {
    std::fs::create_dir_all(dir)?;
    let current = dir.join(LOG_FILE);
    match rotate(dir) {
        // A new file (the cap counts from an empty one), for appending: the panic hook writes
        // through a second handle of the same file, and every write lands at its end.
        Ok(()) => OpenOptions::new()
            .create_new(true)
            .append(true)
            .open(&current)
            .map(|file| (file, current)),
        Err(refused) => {
            let extra = dir.join(EXTRA_LOG_FILE);
            // Full of earlier such runs: started afresh, so it stays within twice the cap.
            let full = std::fs::metadata(&extra).is_ok_and(|m| m.len() >= CAP);
            if full {
                File::create(&extra)?;
            }
            let mut file = OpenOptions::new().create(true).append(true).open(&extra)?;
            let dropped = if full {
                "; the earlier runs in this file were dropped, it was full"
            } else {
                ""
            };
            let _ = file.write_all(
                format!(
                    "[log] {LOG_FILE} and {PREVIOUS_LOG_FILE} are older: they could not be moved \
                     ({refused}){dropped}\n"
                )
                .as_bytes(),
            );
            Ok((file, extra))
        }
    }
}

/// The last run's file becomes [`PREVIOUS_LOG_FILE`], and [`LOG_FILE`] is free. The last run's is
/// [`EXTRA_LOG_FILE`] when there is one (then [`LOG_FILE`] is of an older run, and goes).
fn rotate(dir: &Path) -> io::Result<()> {
    let missing_is_fine = |r: io::Result<()>| match r {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        r => r,
    };
    let (current, previous) = (dir.join(LOG_FILE), dir.join(PREVIOUS_LOG_FILE));
    let extra = dir.join(EXTRA_LOG_FILE);
    if std::fs::symlink_metadata(&extra).is_ok() {
        std::fs::rename(&extra, &previous)?;
        missing_is_fine(std::fs::remove_file(&current))
    } else {
        missing_is_fine(std::fs::rename(&current, &previous))
    }
}

/// Writes the user's home folder as `~` in the log of the run before, where it is not yet: a
/// version of the program from before [`home`] left that one.
fn mask_previous(dir: &Path, home: &Home) {
    let path = dir.join(PREVIOUS_LOG_FILE);
    let Ok(text) = std::fs::read(&path) else {
        return;
    };
    if let std::borrow::Cow::Owned(masked) = home.mask(&text) {
        // Beside it first: a full disk must not cost a crash's log.
        let new = dir.join("latentjam.previous.log.new");
        if std::fs::write(&new, masked)
            .and_then(|()| std::fs::rename(&new, &path))
            .is_err()
        {
            let _ = std::fs::remove_file(&new);
        }
    }
}

/// The log's file. What is written to it goes through here ([`write_whole`](Self::write_whole)) or
/// through [`Capped`], and both write the user's home folder as `~`.
pub(crate) struct LogFile {
    file: File,
    home: Arc<Home>,
}

impl LogFile {
    fn try_clone(&self) -> io::Result<LogFile> {
        Ok(LogFile {
            file: self.file.try_clone()?,
            home: Arc::clone(&self.home),
        })
    }

    /// Writes a text that is complete in itself. No lock and no wait: the panic hook calls it.
    fn write_whole(&self, text: &str) {
        // `Write` for `&File`: the hook may run on several threads at once.
        let _ = (&self.file).write_all(&self.home.mask(text.as_bytes()));
    }
}

/// A file that takes at most `cap` bytes; the write that would cross it is refused, and so is
/// every later one, and one line says so.
pub(crate) struct Capped {
    file: File,
    masking: Masking,
    written: u64,
    cap: u64,
    full: bool,
}

impl Capped {
    pub(crate) fn new(LogFile { file, home }: LogFile, cap: u64) -> Capped {
        Capped {
            file,
            masking: Masking::new(home),
            written: 0,
            cap,
            full: false,
        }
    }

    /// Writes `bytes`, which may end anywhere. An end that may be the beginning of the home folder's
    /// path goes with the bytes after it.
    pub(crate) fn write(&mut self, bytes: &[u8]) {
        self.take(|masking| masking.next(bytes));
    }

    /// Nothing more comes.
    fn end(&mut self) {
        self.take(|masking| masking.end());
    }

    fn take<'a>(&'a mut self, next: impl FnOnce(&'a mut Masking) -> &'a [u8]) {
        if self.full {
            return;
        }
        let bytes = next(&mut self.masking);
        if bytes.is_empty() {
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
         (a panic of the program itself still is)\n",
        cap / 1024
    )
}

/// The pipe's reader: every chunk to the file, and to where the standard error went before (if
/// that is somewhere a person reads), without the [`MARK`]s, which it only counts. Ends when every
/// write end is closed (never, in practice: the process holds one until it ends).
pub(crate) fn pump(
    mut reader: impl Read,
    mut log: Capped,
    mut original: Option<File>,
    marks: &Marks,
) {
    let mut write = |bytes: &[u8]| {
        if bytes.is_empty() {
            return;
        }
        log.write(bytes);
        if let Some(o) = original.as_mut() {
            // A pipe whose reader went away (`| head`): no longer written to.
            if o.write_all(bytes).is_err() {
                original = None;
            }
        }
    };
    let mut buf = vec![0u8; 8 * 1024];
    // Bytes at the front of `buf` kept from the last read: the beginning of a mark, perhaps.
    let mut held = 0;
    loop {
        let n = match reader.read(&mut buf[held..]) {
            Ok(0) => break,
            Ok(n) => held + n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        };
        let mut from = 0;
        while let Some(at) = buf[from..n].windows(MARK.len()).position(|w| w == MARK) {
            write(&buf[from..from + at]);
            marks.met();
            from += at + MARK.len();
        }
        // A read may end inside a mark: what could be its beginning waits for the next read.
        held = (1..MARK.len().min(n - from + 1))
            .rev()
            .find(|&k| buf[from..n].ends_with(&MARK[..k]))
            .unwrap_or(0);
        write(&buf[from..n - held]);
        buf.copy_within(n - held..n, 0);
    }
    write(&buf[..held]);
    log.end();
}

/// The panic hook: the panic's message, place and (when `RUST_BACKTRACE` asks for it) the
/// backtrace, straight to the file (past the cap, and not through the pipe, which no one may
/// empty before the abort that follows in a release build) and to where the standard error went
/// before (waited for within [`FINISH_BOUND`] too: its reader may have stopped reading); the
/// lines written before the panic go first, waited for as [`finish`] waits. `chain`:
/// the standard hook too (when the standard error was left alone).
fn install_panic_hook(file: LogFile, original: Option<File>, chain: bool) {
    let previous = chain.then(std::panic::take_hook);
    let original = original.map(Arc::new);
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
        // The lines before it first (within the bound), so that it neither cuts one in two nor
        // leaves the last of them in the pipe of a process that aborts.
        finish();
        file.write_whole(&text);
        if let Some(o) = original.clone() {
            write_within(finish_bound(), o, text);
        }
        if let Some(previous) = &previous {
            previous(info);
        }
    }));
}

/// Writes `text` to `to`, waiting at most `bound` for it: on a thread of its own, as a full pipe
/// no one empties (or a terminal stopped with Ctrl+S) blocks the write for good.
fn write_within(bound: Duration, to: Arc<File>, text: String) {
    let (done, wait) = std::sync::mpsc::channel();
    let writing = std::thread::Builder::new()
        .name("lj-log-panic".into())
        .stack_size(64 * 1024)
        .spawn(move || {
            let _ = (&*to).write_all(text.as_bytes());
            let _ = done.send(());
        });
    if writing.is_ok() {
        let _ = wait.recv_timeout(bound);
    }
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
