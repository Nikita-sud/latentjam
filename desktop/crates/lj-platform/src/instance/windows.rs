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
//! One instance of the pipe, kept for the program's life: while it serves one start, the next one
//! waits (`WaitNamedPipeW`) and the name never disappears in between.
//!
//! Not run on a developer's machine: built and linted for both Windows targets, run only by CI.

use std::io;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, LocalFree, ERROR_ACCESS_DENIED, ERROR_BROKEN_PIPE, ERROR_PIPE_BUSY,
    ERROR_PIPE_CONNECTED, GENERIC_READ, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE,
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
    CreateFileW, FlushFileBuffers, ReadFile, WriteFile, FILE_FLAG_FIRST_PIPE_INSTANCE,
    OPEN_EXISTING, PIPE_ACCESS_DUPLEX, SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT,
};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, WaitNamedPipeW, PIPE_READMODE_BYTE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, OpenProcessToken,
};

/// How long a second copy waits for a busy pipe in one round.
const BUSY_WAIT_MS: u32 = 2000;

/// An open handle, closed when dropped.
pub struct Handle(HANDLE);

// SAFETY: a pipe handle may be used from any thread; each is used by one thread at a time.
unsafe impl Send for Handle {}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: the handle is open and owned here.
        unsafe { CloseHandle(self.0) };
    }
}

impl io::Read for Handle {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut n = 0u32;
        let len = buf.len().min(u32::MAX as usize) as u32;
        // SAFETY: `buf` is valid for `len` bytes; a synchronous read.
        if unsafe { ReadFile(self.0, buf.as_mut_ptr(), len, &mut n, null_mut()) } == 0 {
            // SAFETY: no call in between.
            if unsafe { GetLastError() } == ERROR_BROKEN_PIPE {
                return Ok(0);
            }
            return Err(io::Error::last_os_error());
        }
        Ok(n as usize)
    }
}

impl io::Write for Handle {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let mut n = 0u32;
        let len = buf.len().min(u32::MAX as usize) as u32;
        // SAFETY: `buf` is valid for `len` bytes; a synchronous write.
        if unsafe { WriteFile(self.0, buf.as_ptr(), len, &mut n, null_mut()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(n as usize)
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
}

pub type Server = Handle;
/// Nothing to undo: the pipe goes with the process.
pub struct Guard;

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
        })
    }
}

impl super::Transport for Transport {
    type Server = Handle;
    type Client = Handle;

    fn claim(&mut self) -> io::Result<Option<Handle>> {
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
                PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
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
        Ok(Some(Handle(h)))
    }

    fn connect(&mut self) -> io::Result<Handle> {
        // SAFETY: the name is NUL-terminated.
        let h = unsafe {
            CreateFileW(
                self.name.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                0,
                null(),
                OPEN_EXISTING,
                SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                null_mut(),
            )
        };
        if h == INVALID_HANDLE_VALUE {
            let e = io::Error::last_os_error();
            if e.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) {
                // Serving another start: wait for it here (`decide` tries again).
                // SAFETY: the name is NUL-terminated.
                unsafe { WaitNamedPipeW(self.name.as_ptr(), BUSY_WAIT_MS) };
            }
            return Err(e);
        }
        let pipe = Handle(h);
        if !owned_by(&pipe, user_sid(&self.user))? {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "the pipe belongs to another user",
            ));
        }
        Ok(pipe)
    }
}

/// One thread blocked in `ConnectNamedPipe` until a later start opens the pipe; nothing runs while
/// none does. The same pipe instance serves one start after the other.
pub fn serve(
    pipe: Handle,
    mut take: impl FnMut(Vec<Vec<u8>>) + Send + 'static,
) -> io::Result<Guard> {
    std::thread::Builder::new()
        .name("instance".into())
        .spawn(move || {
            let mut pipe = pipe;
            let mut failures = 0;
            while failures < 8 {
                // SAFETY: a synchronous wait on our pipe.
                let connected = unsafe { ConnectNamedPipe(pipe.0, null_mut()) } != 0
                    // SAFETY: no call in between.
                    || unsafe { GetLastError() } == ERROR_PIPE_CONNECTED;
                if connected {
                    failures = 0;
                    match super::wire::serve_one(&mut pipe, &mut take) {
                        // SAFETY: waits until the answer is read, so disconnecting loses nothing.
                        Ok(()) => unsafe {
                            FlushFileBuffers(pipe.0);
                        },
                        Err(e) => {
                            eprintln!("[instance] a later start's message was not taken: {e}")
                        }
                    }
                } else {
                    failures += 1;
                }
                // SAFETY: our pipe; ready for the next start.
                unsafe { DisconnectNamedPipe(pipe.0) };
            }
        })?;
    Ok(Guard)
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
    use super::super::{decide, wire, Decision};
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    /// Two real endpoints over a real pipe (a name of this test's own): the first takes the
    /// place, the second checks the owner and hands over a path that is not valid UTF-16; while
    /// the first runs, a start that never hands over runs alone. Runs only on Windows (CI).
    #[test]
    fn a_second_start_hands_its_paths_to_the_first() {
        let key = format!("test-{}", std::process::id());
        let mut first = Transport::new(&key, std::path::Path::new("")).unwrap();
        let Decision::First(server) = decide(&mut first, true, 1, |_| {}) else {
            panic!("the first start is first");
        };
        let (tx, rx) = mpsc::channel();
        let _guard = serve(server, move |p| tx.send(p).unwrap()).unwrap();

        let mut second = Transport::new(&key, std::path::Path::new("")).unwrap();
        // A lone surrogate: not UTF-16 text, but a valid Windows path.
        let odd: Vec<u8> = [0x43u16, 0x3a, 0x5c, 0xd800, 0x61]
            .iter()
            .flat_map(|u| u.to_le_bytes())
            .collect();
        for sent in [vec![odd.clone()], Vec::new()] {
            let Decision::Second(mut c) = decide(&mut second, true, 5, |_| {}) else {
                panic!("the second start reaches the first");
            };
            wire::hand_over(&mut c, &sent).unwrap();
            assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), sent);
        }
        let mut third = Transport::new(&key, std::path::Path::new("")).unwrap();
        assert!(matches!(
            decide(&mut third, false, 3, |_| {}),
            Decision::Alone
        ));
    }
}
