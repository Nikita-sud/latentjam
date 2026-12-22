// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Windows: Rust's `eprintln!` asks `GetStdHandle(STD_ERROR_HANDLE)` afresh on every write (the
//! standard library keeps no handle of its own, and a missing one makes the write a silent
//! no-op), and `Command` with `Stdio::inherit` gives a started process a duplicate of that same
//! handle. So `SetStdHandle` with the pipe's write end catches this program's notes and those of
//! the analysis process started afterwards. The C runtime's own `stderr` is not followed (it
//! keeps the handle it found at its start); no code of ours or of our dependencies writes to it.
//!
//! A release build is a window program: started from Explorer or a shortcut it has no standard
//! error at all (a null handle). Started from a console with `2> file` or `| more`, it has a
//! file or a pipe, which still receives everything. A console (only a debug build, a console
//! program, has one) is left alone: the pump would write it bytes, while the standard library
//! writes a console in UTF-16, so it is not tee'd; the log then has its header and any panic.

use std::fs::File;
use std::io::{self, PipeReader, PipeWriter};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{BorrowedHandle, FromRawHandle, IntoRawHandle};
use std::path::Path;

use windows_sys::Win32::Foundation::{HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{
    GetFileType, GetShortPathNameW, FILE_TYPE_DISK, FILE_TYPE_PIPE,
};
use windows_sys::Win32::System::Console::{
    GetConsoleMode, GetStdHandle, SetStdHandle, STD_ERROR_HANDLE,
};
use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};

pub(super) enum Redirect {
    /// The pipe; `original`: the file or pipe the standard error was, if it was one.
    Piped {
        reader: PipeReader,
        writer: PipeWriter,
        original: Option<File>,
    },
    /// A console: left as it is.
    LeftAlone,
}

pub(super) fn redirect_stderr() -> io::Result<Redirect> {
    // SAFETY: no arguments to get wrong; the handle is only looked at here.
    let handle: HANDLE = unsafe { GetStdHandle(STD_ERROR_HANDLE) };
    let mut original = None;
    if !handle.is_null() && handle != INVALID_HANDLE_VALUE {
        let mut mode = 0;
        // SAFETY: a handle of the process and a place for the answer.
        if unsafe { GetConsoleMode(handle, &mut mode) } != 0 {
            return Ok(Redirect::LeftAlone);
        }
        // SAFETY: as above.
        let kind = unsafe { GetFileType(handle) };
        if kind == FILE_TYPE_DISK || kind == FILE_TYPE_PIPE {
            // A second handle: should a later step of the start fail and drop it, the first one
            // is still the standard error.
            // SAFETY: the handle is open, and nothing of the process closes it.
            let borrowed = unsafe { BorrowedHandle::borrow_raw(handle) };
            original = Some(File::from(borrowed.try_clone_to_owned()?));
        }
        // Anything else (the `NUL` device) is dropped from use without being closed.
    }
    let (reader, writer) = io::pipe()?;
    Ok(Redirect::Piped {
        reader,
        writer,
        original,
    })
}

/// The pipe's write end becomes the standard error, for the rest of the process's life.
pub(super) fn make_stderr(writer: PipeWriter) -> io::Result<()> {
    let handle = writer.into_raw_handle();
    // SAFETY: an open handle of ours, kept open (never closed) from here on.
    if unsafe { SetStdHandle(STD_ERROR_HANDLE, handle as HANDLE) } == 0 {
        let e = io::Error::last_os_error();
        // SAFETY: still ours, and not the standard error.
        drop(unsafe { PipeWriter::from_raw_handle(handle) });
        return Err(e);
    }
    Ok(())
}

/// `Windows 11 24H2 (build 26100.2605)`, from the registry. The product name there says
/// "Windows 10" on Windows 11 too, so the number of the build decides.
pub(super) fn windows_version() -> Option<String> {
    const KEY: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
    let build = string(KEY, "CurrentBuildNumber")?;
    let ubr = number(KEY, "UBR");
    let display = string(KEY, "DisplayVersion");
    let major = if build.parse::<u32>().is_ok_and(|b| b >= 22_000) {
        "11"
    } else {
        "10"
    };
    let mut text = format!("Windows {major}");
    if let Some(d) = display {
        text.push_str(&format!(" {d}"));
    }
    text.push_str(&format!(" (build {build}"));
    if let Some(u) = ubr {
        text.push_str(&format!(".{u}"));
    }
    text.push(')');
    Some(text)
}

/// The ways the programs of this system write the path `home`, added to `out`.
pub(super) fn spellings(home: &Path, out: &mut Vec<Vec<u8>>) {
    out.push(home.to_string_lossy().into_owned().into_bytes());
    // `C:\Users\NICHIT~1`: how `TEMP` names the folder of a user with a long name or a space in it.
    let long: Vec<u16> = home.as_os_str().encode_wide().chain([0]).collect();
    let mut short = [0u16; 512];
    // SAFETY: a NUL-terminated path, and a buffer with its length, both alive for the call.
    let length =
        unsafe { GetShortPathNameW(long.as_ptr(), short.as_mut_ptr(), short.len() as u32) };
    // 0: it has none; more than the buffer: it did not fit.
    if let Some(short) = short.get(..length as usize).filter(|s| !s.is_empty()) {
        out.push(String::from_utf16_lossy(short).into_bytes());
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn string(key: &str, name: &str) -> Option<String> {
    let (key, name) = (wide(key), wide(name));
    let mut buf = [0u16; 128];
    let mut size = std::mem::size_of_val(&buf) as u32;
    // SAFETY: NUL-terminated names, a buffer with its size in bytes, all alive for the call.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buf.as_mut_ptr().cast(),
            &mut size,
        )
    };
    if status != 0 {
        return None;
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..end]))
}

fn number(key: &str, name: &str) -> Option<u32> {
    use windows_sys::Win32::System::Registry::RRF_RT_REG_DWORD;
    let (key, name) = (wide(key), wide(name));
    let mut value = 0u32;
    let mut size = std::mem::size_of::<u32>() as u32;
    // SAFETY: NUL-terminated names, and a u32 with its size, all alive for the call.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            (&raw mut value).cast(),
            &mut size,
        )
    };
    (status == 0).then_some(value)
}
