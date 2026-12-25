// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! One running copy per data folder. A second start of the program hands the files it was given
//! to the copy that already runs (which opens them as if it had been started with them, and comes
//! to the front) and ends; a second start without files only brings the first window forward.
//!
//! Which copy is "the same" is decided by the data folder (`LATENTJAM_HOME`, or the system's
//! folder for the program): two copies with different data folders never talk to each other.
//! The way between them is local only: a Unix-domain socket in a folder only the user can open
//! (Linux, macOS), a named pipe only the user can open (Windows). Nothing here ever refuses the
//! program its start: when anything fails, the program starts on its own as before.
//!
//! The pure parts (the message, the folder's name, who is first) are here and in `wire`; each
//! system's way is in its own file.

use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};

pub mod lock;
pub mod wire;

pub use lock::{lock_data_folder, DataLock, Locked};

#[cfg(unix)]
mod unix;
#[cfg(unix)]
use unix as os;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as os;

/// Set (to anything but empty or `0`), the program takes no part in this: it neither hands its
/// files over nor waits for those of later starts. For starting a second copy on purpose.
pub const NEW_INSTANCE_ENV: &str = "LATENTJAM_NEW_INSTANCE";

/// The program's bundle id on macOS (`tools/desktop/macos/Info.plist.in`). Launch Services puts
/// the id of the bundle it starts in `__CFBundleIdentifier`.
pub const MACOS_BUNDLE_ID: &str = "io.github.nikitasud.latentjam.desktop";

/// How long a second copy tries to reach a first one that is still between taking its place
/// and listening: tries × pause.
const TRIES: u32 = 20;
const PAUSE: std::time::Duration = std::time::Duration::from_millis(100);
/// How often two copies that change places try again, with the same pause: the one that got the
/// data folder to take the place ([`listen_late`]), the other to reach it ([`hand_over_late`]).
const LATE_TRIES: u32 = 10;

/// What a start is to do.
pub enum Start {
    /// This is the first copy: [`Listener::serve`] takes the paths later starts hand over.
    First(Listener),
    /// The files went to the running copy: end now, with success.
    HandedOver,
    /// Run on its own, as without this (asked to, or something did not work).
    Alone,
}

/// How a start takes part.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Part {
    /// Hands over when a copy runs, else listens.
    Full,
    /// Listens when no copy runs, but never hands over: started by macOS's Launch Services,
    /// which hands files to a running bundle itself, so a second bundle copy (`open -n`) is
    /// one asked for on purpose. Its files arrive as events, after this decision.
    ListenOnly,
    /// No part at all ([`NEW_INSTANCE_ENV`]).
    None,
}

/// The part for a start with these environment values: [`NEW_INSTANCE_ENV`] and macOS's
/// `__CFBundleIdentifier` (pass `None` on the other systems).
pub fn part(new_instance: Option<&OsStr>, launched_bundle: Option<&OsStr>) -> Part {
    if new_instance.is_some_and(|v| !v.is_empty() && v != "0") {
        Part::None
    } else if launched_bundle.is_some_and(|id| id == MACOS_BUNDLE_ID) {
        Part::ListenOnly
    } else {
        Part::Full
    }
}

/// The part for this process, from its environment.
pub fn part_from_env() -> Part {
    let bundle = if cfg!(target_os = "macos") {
        std::env::var_os("__CFBundleIdentifier")
    } else {
        None
    };
    part(
        std::env::var_os(NEW_INSTANCE_ENV).as_deref(),
        bundle.as_deref(),
    )
}

/// Decides for this start, with the data folder `data` (made if missing), the cache folder
/// `cache` (a fallback place for the socket), and the files `paths` from the command line. Call
/// it before anything else is started; it returns within a few seconds at worst.
pub fn start(data: &Path, cache: &Path, paths: &[PathBuf], part: Part) -> Start {
    if part == Part::None {
        return Start::Alone;
    }
    let key = match identity(data) {
        Ok(k) => k,
        Err(e) => {
            eprintln!("[instance] no data folder to go by ({e}): running alone");
            return Start::Alone;
        }
    };
    let mut transport = match os::Transport::new(&key, cache) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("[instance] {e}: running alone");
            return Start::Alone;
        }
    };
    let decision = decide(&mut transport, part == Part::Full, TRIES, |_| {
        std::thread::sleep(PAUSE)
    });
    match decision {
        Decision::First(server) => Start::First(Listener(server)),
        Decision::Second(mut client) => {
            let native = native_paths(paths);
            match wire::hand_over(&mut client, &native) {
                Ok(()) => Start::HandedOver,
                Err(e) => {
                    eprintln!(
                        "[instance] the running copy did not take the files ({e}): running alone"
                    );
                    Start::Alone
                }
            }
        }
        Decision::Alone => Start::Alone,
    }
}

/// Hands `paths` (none: only the window to the front) to a copy that runs on the data folder
/// `data`, whatever this start's part: for a start that found the folder held by another
/// process. Whether that copy took them.
pub fn hand_over_to_running(data: &Path, cache: &Path, paths: &[PathBuf]) -> bool {
    matches!(start(data, cache, paths, Part::Full), Start::HandedOver)
}

/// [`hand_over_to_running`] for a start that had the place of the first copy but not the data
/// folder, and has let go of the place: the copy that got the folder takes the place about now.
pub fn hand_over_late(data: &Path, cache: &Path, paths: &[PathBuf]) -> bool {
    (0..LATE_TRIES).any(|round| {
        if round > 0 {
            std::thread::sleep(PAUSE);
        }
        hand_over_to_running(data, cache, paths)
    })
}

/// The place of the first copy for a start that ran alone and then got the data folder: whoever
/// held the place is ending, or waits for the folder in vain and lets go soon. `None` with
/// [`Part::None`], or when the place stays taken.
pub fn listen_late(data: &Path, cache: &Path, part: Part) -> Option<Listener> {
    if part == Part::None {
        return None;
    }
    let mut transport = os::Transport::new(&identity(data).ok()?, cache).ok()?;
    claim_late(&mut transport, LATE_TRIES, |_| std::thread::sleep(PAUSE)).map(Listener)
}

/// Takes the place as soon as it is free, within `tries` rounds with `pause(round)` between them.
fn claim_late<T: Transport>(
    t: &mut T,
    tries: u32,
    mut pause: impl FnMut(u32),
) -> Option<T::Server> {
    for round in 0..tries {
        if round > 0 {
            pause(round - 1);
        }
        match t.claim() {
            Ok(Some(server)) => return Some(server),
            Ok(None) => {}
            Err(e) => {
                eprintln!("[instance] cannot listen for later starts: {e}");
                return None;
            }
        }
    }
    eprintln!("[instance] not listening for later starts: another copy holds the place");
    None
}

/// The first copy's way in for later starts.
pub struct Listener(os::Server);

/// Kept while the first copy serves; dropped (first of all when the program ends) it stops later
/// starts from handing anything to this copy.
pub struct Serving(#[allow(dead_code)] os::Guard);

impl Listener {
    /// Serves later starts on a thread of its own, which waits in the system and does nothing
    /// until one comes: `take` gets the existing local files and folders each one handed over
    /// (absolute; an empty list asks only for the window).
    pub fn serve(self, take: impl FnMut(Vec<PathBuf>) + Send + 'static) -> io::Result<Serving> {
        let mut take = take;
        os::serve(self.0, move |native| {
            let sent = native.len();
            let paths = usable_paths(native);
            eprintln!(
                "[instance] a later start handed over {sent} path(s), {} usable",
                paths.len()
            );
            take(paths)
        })
        .map(Serving)
    }
}

/// The key of a data folder: FNV-1a 64 of its full, resolved path's native bytes, as 16 hex
/// digits. The folder is made if missing (the program makes it anyway), so both copies resolve
/// it the same way (links, `..`, `/var` and `/private/var` on macOS).
pub fn identity(data: &Path) -> io::Result<String> {
    std::fs::create_dir_all(data)?;
    let resolved = std::fs::canonicalize(data)?;
    Ok(key_of(&native_bytes(&resolved)))
}

/// FNV-1a 64 of `bytes`, as 16 hex digits.
pub fn key_of(bytes: &[u8]) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}

/// The paths to hand over: absolute (a relative one is taken from this process's working
/// folder, as the first copy's is another), in native bytes, as many as fit in one message (more
/// than a command line can carry; a path longer than any system allows is left out).
fn native_paths(paths: &[PathBuf]) -> Vec<Vec<u8>> {
    let mut body = 4;
    let mut out = Vec::new();
    for p in paths.iter().filter_map(|p| std::path::absolute(p).ok()) {
        let b = native_bytes(&p);
        if b.len() > wire::MAX_PATH_BYTES {
            continue;
        }
        body += 4 + b.len();
        if out.len() == wire::MAX_PATHS || body > wire::MAX_BODY {
            break;
        }
        out.push(b);
    }
    out
}

/// What the first copy opens of what was handed to it: paths that are absolute and are an
/// existing file or folder, as the command line's are filtered at start. Anything else is left out.
fn usable_paths(native: Vec<Vec<u8>>) -> Vec<PathBuf> {
    native
        .into_iter()
        .filter_map(path_from_native)
        .filter(|p| p.is_absolute() && (p.is_file() || p.is_dir()))
        .collect()
}

#[cfg(unix)]
fn native_bytes(p: &Path) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    p.as_os_str().as_bytes().to_vec()
}

#[cfg(unix)]
fn path_from_native(b: Vec<u8>) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    (!b.is_empty() && !b.contains(&0)).then(|| PathBuf::from(std::ffi::OsString::from_vec(b)))
}

#[cfg(windows)]
fn native_bytes(p: &Path) -> Vec<u8> {
    use std::os::windows::ffi::OsStrExt;
    p.as_os_str()
        .encode_wide()
        .flat_map(u16::to_le_bytes)
        .collect()
}

#[cfg(windows)]
fn path_from_native(b: Vec<u8>) -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    let (units, rest) = b.as_chunks::<2>();
    if units.is_empty() || !rest.is_empty() {
        return None;
    }
    let wide: Vec<u16> = units.iter().map(|c| u16::from_le_bytes(*c)).collect();
    (!wide.contains(&0)).then(|| PathBuf::from(std::ffi::OsString::from_wide(&wide)))
}

/// A way between copies, as [`decide`] sees it.
pub trait Transport {
    type Server;
    type Client;
    /// Takes the place of the first copy: `Ok(None)` when a running copy holds it.
    fn claim(&mut self) -> io::Result<Option<Self::Server>>;
    /// Reaches the copy that holds the place.
    fn connect(&mut self) -> io::Result<Self::Client>;
}

/// Who this start is.
pub enum Decision<S, C> {
    First(S),
    Second(C),
    Alone,
}

/// The place is taken or reached in one step each, and the two are tried in turn: two copies
/// started at once cannot both be first (taking the place is one atomic step of the system), and
/// the one that is not reaches the other, which may need a moment between taking the place and
/// listening: up to `tries` rounds, with `pause(round)` between them. `hand_over` false: a
/// start that never hands over (it listens if it can, else runs alone).
pub fn decide<T: Transport>(
    t: &mut T,
    hand_over: bool,
    tries: u32,
    mut pause: impl FnMut(u32),
) -> Decision<T::Server, T::Client> {
    for round in 0..tries {
        match t.claim() {
            Ok(Some(server)) => return Decision::First(server),
            Ok(None) if !hand_over => return Decision::Alone,
            Ok(None) => {}
            Err(e) => {
                eprintln!("[instance] cannot listen for later starts ({e}): running alone");
                return Decision::Alone;
            }
        }
        if let Ok(client) = t.connect() {
            return Decision::Second(client);
        }
        if round + 1 < tries {
            pause(round);
        }
    }
    eprintln!("[instance] a copy holds the data folder but does not answer: running alone");
    Decision::Alone
}

#[cfg(test)]
mod tests;
