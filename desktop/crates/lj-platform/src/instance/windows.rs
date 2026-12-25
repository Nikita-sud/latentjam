// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Windows: a named pipe, `\\.\pipe\latentjam-<session>-<user's SID>-<key>`.
//!
//! Pipe names are one namespace for the whole machine, so the name carries the user (the SID of
//! the process's token) and the logon session, and the pipe is guarded, not only named:
//!
//! - it is made with an explicit security descriptor, `O:<SID>D:P(A;;GA;;;<SID>)`: owned by the
//!   user, and only the user may open it (no inherited entries, nothing for other users,
//!   Everyone or anonymous logons, which the default descriptor lets read);
//! - it is made with `FILE_FLAG_FIRST_PIPE_INSTANCE`, which fails if a pipe of that name exists:
//!   taking the place is one atomic step, and the pipe goes away with its process however it ends;
//! - `PIPE_REJECT_REMOTE_CLIENTS`: nothing from another machine;
//! - a second copy opens it for identification only (no impersonation by the server) and checks
//!   that the pipe's owner is its own user before sending anything, so a pipe made first by
//!   someone else under that name gets no paths.
//!
//! One instance of the pipe, kept while the program serves: while it serves one start, the next
//! one waits (`WaitNamedPipeW`) and the name never disappears in between.
//!
//! Nothing here waits without an end. The pipe is opened for overlapped work on both sides, and
//! every read and write is given up after [`TIMEOUT_MS`] (the same limit as the Unix socket's):
//! a copy that is stopped whole, or one that connects and says nothing, costs a later start a
//! few seconds, after which it runs alone with its own window and its files. When the first copy
//! stops serving ([`Guard`] dropped, its window has closed) the thread is woken, whatever it
//! waits in, and the pipe is closed: a start in that moment finds no pipe, or a broken one, and
//! opens its files itself.
//!
//! Not run on a developer's machine: built and linted for both Windows targets, run only by CI.

use std::io;
use std::ptr::{null, null_mut};
use std::sync::Arc;
use std::time::Instant;

use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, LocalFree, ERROR_ACCESS_DENIED, ERROR_BROKEN_PIPE, ERROR_IO_PENDING,
    ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, GENERIC_READ, GENERIC_WRITE, HANDLE,
    INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo,
    SDDL_REVISION_1, SE_KERNEL_OBJECT,
};
use windows_sys::Win32::Security::{
    EqualSid, GetTokenInformation, TokenUser, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR,
    PSID, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, ReadFile, WriteFile, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED,
    OPEN_EXISTING, PIPE_ACCESS_DUPLEX, SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT,
};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, WaitNamedPipeW, PIPE_READMODE_BYTE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows_sys::Win32::System::Threading::{
    CreateEventW, GetCurrentProcess, GetCurrentProcessId, OpenProcessToken, SetEvent,
    WaitForMultipleObjects, WaitForSingleObject, INFINITE,
};
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};

/// How long one read or write may take: the Unix socket's `TIMEOUT`.
const TIMEOUT_MS: u32 = 5000;
/// How long a second copy waits for a busy pipe in one round.
const BUSY_WAIT_MS: u32 = 2000;
/// How long a second copy waits for a busy pipe in all its rounds together: a little more than
/// the first copy needs to give up on a start that says nothing. After it, a busy pipe is not
/// waited for at all, and the rounds that are left pass quickly.
const BUSY_BUDGET_MS: u32 = TIMEOUT_MS + 2000;
/// How long the end of the serving waits for its thread to have closed the pipe.
const END_WAIT_MS: u32 = 2000;

/// An open handle, closed when dropped.
pub struct Handle(HANDLE);

// SAFETY: a handle may be used from any thread; each is used by one thread at a time.
unsafe impl Send for Handle {}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: the handle is open and owned here.
        unsafe { CloseHandle(self.0) };
    }
}

/// An event of the system: unset when made, and it stays set once set. Closed when dropped.
struct Event(HANDLE);

// SAFETY: an event is an object of the system made to be set by one thread and waited for by
// another; the calls here take no memory of ours.
unsafe impl Send for Event {}
// SAFETY: as above.
unsafe impl Sync for Event {}

impl Drop for Event {
    fn drop(&mut self) {
        // SAFETY: the handle is open and owned here.
        unsafe { CloseHandle(self.0) };
    }
}

impl Event {
    fn new() -> io::Result<Event> {
        // SAFETY: no attributes and no name; reset by hand (1), unset at first (0).
        let h = unsafe { CreateEventW(null(), 1, 0, null()) };
        if h.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Event(h))
    }

    fn set(&self) {
        // SAFETY: an open event.
        unsafe { SetEvent(self.0) };
    }

    /// Whether it is set, waiting for that up to `ms`.
    fn is_set_within(&self, ms: u32) -> bool {
        // SAFETY: an open event.
        unsafe { WaitForSingleObject(self.0, ms) == WAIT_OBJECT_0 }
    }
}

/// One end of the pipe, opened for overlapped work: each read and write is started, then waited
/// for with a limit, and given up (cancelled) when the limit passes or the serving ends.
pub struct Pipe {
    pipe: Handle,
    /// Set by the system when the operation in hand is done.
    done: Event,
    /// The first copy's end only, once it serves: set when the serving is to end.
    stop: Option<Arc<Event>>,
}

impl Pipe {
    fn new(pipe: Handle) -> io::Result<Pipe> {
        Ok(Pipe {
            pipe,
            done: Event::new()?,
            stop: None,
        })
    }

    /// Whether the serving is to end.
    fn stopped(&self) -> bool {
        self.stop.as_ref().is_some_and(|s| s.is_set_within(0))
    }

    /// A fresh record for one operation, which sets `done` when it is over.
    fn operation(&self) -> OVERLAPPED {
        // SAFETY: a plain record of numbers and handles, for which all zeros is "nothing yet".
        let mut o: OVERLAPPED = unsafe { std::mem::zeroed() };
        o.hEvent = self.done.0;
        o
    }

    /// Waits for the operation started with `o` on this pipe, for `limit` milliseconds at most,
    /// and gives the bytes it moved. When the limit passes, or the serving is to end, the
    /// operation is cancelled and waited out (the system no longer touches `o` or the buffer
    /// after that) and an error is returned. Never the kind `Interrupted`, which `read_exact`
    /// and `write_all` take as "try again".
    fn finish(&self, o: &mut OVERLAPPED, limit: u32) -> io::Result<u32> {
        let stop = self.stop.as_ref().map(|s| s.0);
        // The stop first: when both are set, the stop is what is reported.
        let both = [stop.unwrap_or(self.done.0), self.done.0];
        let waited_for = if stop.is_some() {
            &both[..]
        } else {
            &both[1..]
        };
        let done_at = WAIT_OBJECT_0 + u32::from(stop.is_some());
        // SAFETY: `waited_for` holds one or two open events; any one of them ends the wait (0).
        let waited = unsafe {
            WaitForMultipleObjects(waited_for.len() as u32, waited_for.as_ptr(), 0, limit)
        };
        let mut moved = 0u32;
        if waited != done_at {
            // SAFETY: our pipe and the record of the operation started on it. The wait (1) ends
            // when the operation is over, cancelled or not; it is over at once if it already was.
            unsafe {
                CancelIoEx(self.pipe.0, o);
                GetOverlappedResult(self.pipe.0, o, &mut moved, 1);
            }
            return Err(if stop.is_some() && waited == WAIT_OBJECT_0 {
                io::Error::new(io::ErrorKind::ConnectionAborted, "the serving is ending")
            } else if waited == WAIT_TIMEOUT {
                io::Error::new(io::ErrorKind::TimedOut, "the other copy does not answer")
            } else {
                io::Error::other("the wait for the pipe failed")
            });
        }
        // SAFETY: as above; the operation is over, so nothing is waited for (0).
        if unsafe { GetOverlappedResult(self.pipe.0, o, &mut moved, 0) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(moved)
    }
}

impl io::Read for Pipe {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut o = self.operation();
        let len = buf.len().min(u32::MAX as usize) as u32;
        // SAFETY: `buf` is valid for `len` bytes, and it and `o` outlive the operation: `finish`
        // returns only when it is over.
        let started = unsafe { ReadFile(self.pipe.0, buf.as_mut_ptr(), len, null_mut(), &mut o) };
        // SAFETY: no call in between.
        let read = if started == 0 && unsafe { GetLastError() } != ERROR_IO_PENDING {
            Err(io::Error::last_os_error())
        } else {
            self.finish(&mut o, TIMEOUT_MS)
        };
        match read {
            Ok(n) => Ok(n as usize),
            // The other end closed: the end of what it sent.
            Err(e) if e.raw_os_error() == Some(ERROR_BROKEN_PIPE as i32) => Ok(0),
            Err(e) => Err(e),
        }
    }
}

impl io::Write for Pipe {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let mut o = self.operation();
        let len = buf.len().min(u32::MAX as usize) as u32;
        // SAFETY: `buf` is valid for `len` bytes, and it and `o` outlive the operation: `finish`
        // returns only when it is over.
        let started = unsafe { WriteFile(self.pipe.0, buf.as_ptr(), len, null_mut(), &mut o) };
        // SAFETY: no call in between.
        if started == 0 && unsafe { GetLastError() } != ERROR_IO_PENDING {
            return Err(io::Error::last_os_error());
        }
        self.finish(&mut o, TIMEOUT_MS).map(|n| n as usize)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub struct Transport {
    /// The pipe's name, NUL-terminated.
    name: Vec<u16>,
    /// The security descriptor's text, NUL-terminated.
    sddl: Vec<u16>,
    /// The user's TOKEN_USER (the SID points into it).
    user: Vec<u64>,
    /// How long this start has waited for a busy pipe so far, in all its rounds.
    busy_waited_ms: u32,
}

pub type Server = Pipe;

/// Kept while the first copy serves. Dropped, it wakes the serving thread, whatever it waits in,
/// and waits (a moment at most) until the thread has closed the pipe: after that a later start
/// finds no pipe and is the first copy itself.
pub struct Guard {
    stop: Arc<Event>,
    ended: Arc<Event>,
}

impl Drop for Guard {
    fn drop(&mut self) {
        self.stop.set();
        self.ended.is_set_within(END_WAIT_MS);
    }
}

impl Transport {
    pub fn new(key: &str, _cache: &std::path::Path) -> io::Result<Self> {
        let user = token_user()?;
        let sid = sid_string(user_sid(&user))?;
        let mut session = 0u32;
        // SAFETY: an out-parameter.
        if unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut session) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let name = format!(r"\\.\pipe\latentjam-{session}-{sid}-{key}");
        let sddl = format!("O:{sid}D:P(A;;GA;;;{sid})");
        Ok(Transport {
            name: wide(&name),
            sddl: wide(&sddl),
            user,
            busy_waited_ms: 0,
        })
    }
}

impl super::Transport for Transport {
    type Server = Pipe;
    type Client = Pipe;

    fn claim(&mut self) -> io::Result<Option<Pipe>> {
        let mut sd: PSECURITY_DESCRIPTOR = null_mut();
        // SAFETY: the text is NUL-terminated; the descriptor is freed below.
        if unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                self.sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut sd,
                null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        let attributes = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd,
            bInheritHandle: 0,
        };
        // SAFETY: the name is NUL-terminated and the attributes live through the call.
        let h = unsafe {
            CreateNamedPipeW(
                self.name.as_ptr(),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE | FILE_FLAG_OVERLAPPED,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                4096,
                4096,
                0,
                &attributes,
            )
        };
        // SAFETY: no call in between.
        let error = unsafe { GetLastError() };
        // SAFETY: made by the conversion above, not used after.
        unsafe { LocalFree(sd) };
        if h == INVALID_HANDLE_VALUE {
            return match error {
                // A pipe of that name exists: another copy is first.
                ERROR_ACCESS_DENIED | ERROR_PIPE_BUSY => Ok(None),
                e => Err(io::Error::from_raw_os_error(e as i32)),
            };
        }
        Pipe::new(Handle(h)).map(Some)
    }

    fn connect(&mut self) -> io::Result<Pipe> {
        // SAFETY: the name is NUL-terminated.
        let h = unsafe {
            CreateFileW(
                self.name.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                0,
                null(),
                OPEN_EXISTING,
                SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION | FILE_FLAG_OVERLAPPED,
                null_mut(),
            )
        };
        if h == INVALID_HANDLE_VALUE {
            let e = io::Error::last_os_error();
            let wait = BUSY_BUDGET_MS
                .saturating_sub(self.busy_waited_ms)
                .min(BUSY_WAIT_MS);
            if e.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) && wait > 0 {
                // Serving another start: wait for it here (`decide` tries again), but in all
                // rounds together no longer than the budget: a first copy that is stopped whole
                // with a start in hand stays busy for good.
                let from = Instant::now();
                // SAFETY: the name is NUL-terminated.
                unsafe { WaitNamedPipeW(self.name.as_ptr(), wait) };
                let waited = from.elapsed().as_millis().min(u128::from(wait)) as u32;
                self.busy_waited_ms = self.busy_waited_ms.saturating_add(waited);
            }
            return Err(e);
        }
        let pipe = Pipe::new(Handle(h))?;
        if !owned_by(&pipe.pipe, user_sid(&self.user))? {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "the pipe belongs to another user",
            ));
        }
        Ok(pipe)
    }
}

/// One thread waiting in the system until a later start opens the pipe; nothing runs while none
/// does. The same pipe instance serves one start after the other, until the [`Guard`] is dropped.
pub fn serve(mut pipe: Pipe, take: impl FnMut(Vec<Vec<u8>>) + Send + 'static) -> io::Result<Guard> {
    let stop = Arc::new(Event::new()?);
    let ended = Arc::new(Event::new()?);
    pipe.stop = Some(stop.clone());
    let thread_ended = ended.clone();
    std::thread::Builder::new()
        .name("instance".into())
        .spawn(move || {
            // The pipe is closed when this returns: only then is the end announced.
            serve_until_stopped(pipe, take);
            thread_ended.set();
        })?;
    Ok(Guard { stop, ended })
}

fn serve_until_stopped(mut pipe: Pipe, mut take: impl FnMut(Vec<Vec<u8>>)) {
    let mut failures = 0;
    while failures < 8 && !pipe.stopped() {
        let mut o = pipe.operation();
        // SAFETY: our pipe; `o` outlives the operation: `finish` returns only when it is over.
        let started = unsafe { ConnectNamedPipe(pipe.pipe.0, &mut o) };
        let connected = started != 0
            // SAFETY: no call in between.
            || match unsafe { GetLastError() } {
                // A start opened the pipe before this wait began.
                ERROR_PIPE_CONNECTED => true,
                // The usual case: wait for a start, without a limit, or for the stop.
                ERROR_IO_PENDING => pipe.finish(&mut o, INFINITE).is_ok(),
                _ => false,
            };
        if pipe.stopped() {
            break;
        }
        if connected {
            failures = 0;
            match super::wire::serve_one(&mut pipe, &mut take) {
                // The answer is in the pipe: wait until the start has read it and closed its
                // end (a read that then gives nothing), or the limit passes, so disconnecting
                // loses nothing and no start can hold the pipe for good.
                Ok(()) => {
                    let _ = io::Read::read(&mut pipe, &mut [0u8; 1]);
                }
                Err(_) if pipe.stopped() => break,
                Err(e) => eprintln!("[instance] a later start's message was not taken: {e}"),
            }
        } else {
            failures += 1;
        }
        // SAFETY: our pipe; ready for the next start.
        unsafe { DisconnectNamedPipe(pipe.pipe.0) };
    }
}

/// Whether the pipe's owner is `sid`.
fn owned_by(pipe: &Handle, sid: PSID) -> io::Result<bool> {
    let mut owner: PSID = null_mut();
    let mut sd: PSECURITY_DESCRIPTOR = null_mut();
    // SAFETY: out-parameters; the descriptor holds the owner and is freed below.
    let error = unsafe {
        GetSecurityInfo(
            pipe.0,
            SE_KERNEL_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            null_mut(),
            null_mut(),
            &mut sd,
        )
    };
    if error != 0 {
        return Err(io::Error::from_raw_os_error(error as i32));
    }
    // SAFETY: both SIDs are valid; `owner` points into `sd`, freed after.
    let same = unsafe { EqualSid(owner, sid) } != 0;
    // SAFETY: made by GetSecurityInfo.
    unsafe { LocalFree(sd) };
    Ok(same)
}

/// This process's TOKEN_USER, in a buffer aligned for it.
fn token_user() -> io::Result<Vec<u64>> {
    let mut token: HANDLE = null_mut();
    // SAFETY: the pseudo handle of this process; an out-parameter.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let token = Handle(token);
    let mut len = 0u32;
    // SAFETY: asks for the size only.
    unsafe { GetTokenInformation(token.0, TokenUser, null_mut(), 0, &mut len) };
    if len == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut buf = vec![0u64; (len as usize).div_ceil(8)];
    // SAFETY: `buf` holds `len` bytes.
    if unsafe { GetTokenInformation(token.0, TokenUser, buf.as_mut_ptr().cast(), len, &mut len) }
        == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(buf)
}

fn user_sid(user: &[u64]) -> PSID {
    // SAFETY: `user` was filled by GetTokenInformation(TokenUser) and is aligned for TOKEN_USER.
    unsafe { (*user.as_ptr().cast::<TOKEN_USER>()).User.Sid }
}

/// A SID as text (`S-1-5-21-…`).
fn sid_string(sid: PSID) -> io::Result<String> {
    let mut text: *mut u16 = null_mut();
    // SAFETY: a valid SID; the text is freed below.
    if unsafe { ConvertSidToStringSidW(sid, &mut text) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut len = 0;
    // SAFETY: the text is NUL-terminated.
    while unsafe { *text.add(len) } != 0 {
        len += 1;
    }
    // SAFETY: `len` units were just read.
    let s = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, len) });
    // SAFETY: made by ConvertSidToStringSidW.
    unsafe { LocalFree(text.cast()) };
    Ok(s)
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::super::{claim_late, decide, wire, Decision};
    use super::*;
    use std::io::Read;
    use std::sync::mpsc;
    use std::time::Duration;

    /// A pipe name of one test's own.
    fn transport(test: &str) -> Transport {
        let key = format!("test-{}-{test}", std::process::id());
        Transport::new(&key, std::path::Path::new("")).unwrap()
    }

    /// How long a test waits for the serving thread before it fails: the time after which cargo's
    /// test runner reports a test as running too long (a hand-over takes milliseconds; a slow or
    /// busy machine may take many times that and still pass).
    const WAIT: Duration = Duration::from_secs(60);

    fn pause(_round: u32) {
        std::thread::sleep(Duration::from_millis(100));
    }

    /// Two real endpoints over a real pipe (a name of this test's own): the first takes the
    /// place, the second checks the owner and hands over a path that is not valid UTF-16; while
    /// the first runs, a start that never hands over runs alone. Runs only on Windows (CI).
    #[test]
    fn a_second_start_hands_its_paths_to_the_first() {
        let mut first = transport("hands");
        let Decision::First(server) = decide(&mut first, true, 1, |_| {}) else {
            panic!("the first start is first");
        };
        let (tx, rx) = mpsc::channel();
        let _guard = serve(server, move |p| tx.send(p).unwrap()).unwrap();

        let mut second = transport("hands");
        // A lone surrogate: not UTF-16 text, but a valid Windows path.
        let odd: Vec<u8> = [0x43u16, 0x3a, 0x5c, 0xd800, 0x61]
            .iter()
            .flat_map(|u| u.to_le_bytes())
            .collect();
        for sent in [vec![odd.clone()], Vec::new()] {
            let Decision::Second(mut c) = decide(&mut second, true, 20, pause) else {
                panic!("the second start reaches the first");
            };
            wire::hand_over(&mut c, &sent).unwrap();
            assert_eq!(rx.recv_timeout(WAIT).unwrap(), sent);
        }
        let mut third = transport("hands");
        assert!(matches!(
            decide(&mut third, false, 3, |_| {}),
            Decision::Alone
        ));
    }

    /// A start that opens the pipe and says nothing holds the first copy for the limit, not for
    /// good: the first copy gives it up, and the start that waited behind it is served.
    #[test]
    fn a_start_that_says_nothing_is_given_up() {
        let mut first = transport("silent");
        let Decision::First(server) = decide(&mut first, true, 1, |_| {}) else {
            panic!("the first start is first");
        };
        let (tx, rx) = mpsc::channel();
        let _guard = serve(server, move |p| tx.send(p).unwrap()).unwrap();

        let mut silent = transport("silent");
        let Decision::Second(mut quiet) = decide(&mut silent, true, 20, pause) else {
            panic!("the silent start reaches the first");
        };

        let from = Instant::now();
        let mut next = transport("silent");
        let Decision::Second(mut c) = decide(&mut next, true, 20, pause) else {
            panic!("the start behind the silent one reaches the first");
        };
        let sent = vec![b"C\0:\0".to_vec()];
        wire::hand_over(&mut c, &sent).unwrap();
        assert_eq!(rx.recv_timeout(WAIT).unwrap(), sent);
        let took = from.elapsed();
        assert!(
            took < Duration::from_secs(12),
            "the start behind a silent one waited {took:?}"
        );
        // The silent one was disconnected: its end reads nothing more.
        assert_eq!(quiet.read(&mut [0u8; 1]).unwrap_or(0), 0);
    }

    /// A first copy that holds the pipe and does nothing (stopped whole): a second start's
    /// message is not answered, which it finds out within the limit; the start after it finds
    /// the pipe busy and runs alone within seconds.
    #[test]
    fn a_first_copy_that_is_stopped_leaves_later_starts_alone() {
        let mut first = transport("stopped");
        let Decision::First(_held) = decide(&mut first, true, 1, |_| {}) else {
            panic!("the first start is first");
        };

        let mut second = transport("stopped");
        let Decision::Second(mut c) = decide(&mut second, true, 20, pause) else {
            panic!("the pipe can be opened");
        };
        let from = Instant::now();
        let refused = wire::hand_over(&mut c, &[b"C\0:\0".to_vec()]).unwrap_err();
        let took = from.elapsed();
        assert_eq!(refused.kind(), io::ErrorKind::TimedOut, "{refused}");
        assert!(
            took >= Duration::from_secs(4) && took < Duration::from_secs(10),
            "no answer was waited for {took:?}"
        );
        drop(c);

        let from = Instant::now();
        let mut third = transport("stopped");
        assert!(matches!(
            decide(&mut third, true, 20, pause),
            Decision::Alone
        ));
        let took = from.elapsed();
        assert!(
            took < Duration::from_secs(15),
            "a busy pipe was waited for {took:?}"
        );
    }

    /// The end of the serving wakes the thread, also out of a read from a start that says
    /// nothing, and closes the pipe: that start's end is broken at once, and the next start is
    /// first, and serves.
    #[test]
    fn the_end_of_the_serving_frees_the_place() {
        let mut first = transport("end");
        let Decision::First(server) = decide(&mut first, true, 1, |_| {}) else {
            panic!("the first start is first");
        };
        let guard = serve(server, |_| {}).unwrap();

        let mut silent = transport("end");
        let Decision::Second(mut quiet) = decide(&mut silent, true, 20, pause) else {
            panic!("the silent start reaches the first");
        };
        // Time for the first copy to be in its read.
        std::thread::sleep(Duration::from_millis(300));

        let from = Instant::now();
        drop(guard);
        let took = from.elapsed();
        assert!(
            took < Duration::from_millis(END_WAIT_MS as u64),
            "the end of the serving took {took:?}"
        );
        let from = Instant::now();
        assert_eq!(quiet.read(&mut [0u8; 1]).unwrap_or(0), 0);
        assert!(from.elapsed() < Duration::from_secs(2));
        drop(quiet);

        let mut next = transport("end");
        let Decision::First(server) = decide(&mut next, true, 1, |_| {}) else {
            panic!("after the end of the serving the next start is first");
        };
        let (tx, rx) = mpsc::channel();
        let _guard = serve(server, move |p| tx.send(p).unwrap()).unwrap();
        let mut later = transport("end");
        let Decision::Second(mut c) = decide(&mut later, true, 20, pause) else {
            panic!("the new first copy is reached");
        };
        let sent = vec![b"C\0:\0".to_vec()];
        wire::hand_over(&mut c, &sent).unwrap();
        assert_eq!(rx.recv_timeout(WAIT).unwrap(), sent);
    }

    /// The first has the place and still waits for the data folder: a start that reaches it now is
    /// answered once it serves.
    #[test]
    fn a_first_that_serves_later_still_takes_what_was_handed_over() {
        let mut first = transport("later");
        let Decision::First(server) = decide(&mut first, true, 1, |_| {}) else {
            panic!("the first start is first");
        };
        let mut second = transport("later");
        let Decision::Second(mut c) = decide(&mut second, true, 20, pause) else {
            panic!("the place is reached before it serves");
        };
        let handing = std::thread::spawn(move || wire::hand_over(&mut c, &[]));
        let (tx, rx) = mpsc::channel();
        let _guard = serve(server, move |p| tx.send(p).unwrap()).unwrap();
        assert!(rx.recv_timeout(WAIT).unwrap().is_empty());
        handing.join().unwrap().unwrap();
    }

    /// The first gives up without the data folder: the start that waits for its answer learns it
    /// from the broken pipe, and can have the place itself.
    #[test]
    fn a_first_that_gives_up_leaves_its_place_to_the_start_it_kept() {
        let mut first = transport("gives");
        let Decision::First(server) = decide(&mut first, true, 1, |_| {}) else {
            panic!("the first start is first");
        };
        let mut second = transport("gives");
        let Decision::Second(mut c) = decide(&mut second, true, 20, pause) else {
            panic!("the place is reached before it serves");
        };
        drop(server);
        assert!(wire::hand_over(&mut c, &[]).is_err());
        drop(c);
        assert!(claim_late(&mut second, 20, pause).is_some());
    }

    /// A first copy that serves nobody ends its serving at once too.
    #[test]
    fn the_end_of_an_idle_serving_frees_the_place() {
        let mut first = transport("idle");
        let Decision::First(server) = decide(&mut first, true, 1, |_| {}) else {
            panic!("the first start is first");
        };
        let guard = serve(server, |_| {}).unwrap();
        std::thread::sleep(Duration::from_millis(300));
        drop(guard);
        let mut next = transport("idle");
        assert!(matches!(
            decide(&mut next, true, 1, |_| {}),
            Decision::First(_)
        ));
    }
}
