// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Linux and macOS: the standard error is file descriptor 2, which Rust's `eprintln!` writes to
//! on every call (its standard error is unbuffered and keeps no descriptor of its own). `dup2`
//! puts the pipe's write end in its place: from then on every write to descriptor 2 goes into
//! the pipe, this program's and those of the processes it starts afterwards, which inherit
//! descriptor 2 (`Stdio::inherit`). Rust's runtime makes sure descriptors 0 to 2 are open before
//! `main`, so the pipe never takes number 2 itself.

use std::ffi::c_int;
use std::fs::File;
use std::io::{self, IsTerminal, PipeReader, PipeWriter};
use std::os::fd::{AsFd, AsRawFd};
use std::os::unix::fs::FileTypeExt;

extern "C" {
    // POSIX; in the C library the standard library itself links.
    fn dup2(from: c_int, to: c_int) -> c_int;
}

pub(super) enum Redirect {
    /// The pipe; `original`: where the standard error went before, when a person reads it there
    /// (a terminal, a file, a pipe or a socket: `2> file`, `| tee`, the journal), not `/dev/null`.
    Piped {
        reader: PipeReader,
        writer: PipeWriter,
        original: Option<File>,
    },
    /// Never on these systems.
    #[allow(dead_code)]
    LeftAlone,
}

pub(super) fn redirect_stderr() -> io::Result<Redirect> {
    let stderr = io::stderr();
    let terminal = stderr.is_terminal();
    let original = stderr
        .as_fd()
        .try_clone_to_owned()
        .ok()
        .map(File::from)
        .filter(|f| terminal || f.metadata().is_ok_and(|m| read_by_someone(m.file_type())));
    let (reader, writer) = io::pipe()?;
    Ok(Redirect::Piped {
        reader,
        writer,
        original,
    })
}

/// A file, a pipe or a socket: somewhere a person (or the journal) takes the bytes. A device
/// that is not a terminal is `/dev/null` in practice.
fn read_by_someone(t: std::fs::FileType) -> bool {
    t.is_file() || t.is_fifo() || t.is_socket()
}

/// The pipe's write end becomes descriptor 2; its own descriptor is closed.
pub(super) fn make_stderr(writer: PipeWriter) -> io::Result<()> {
    // SAFETY: two open descriptors; dup2 replaces 2 atomically and leaves `writer`'s open.
    if unsafe { dup2(writer.as_raw_fd(), 2) } == -1 {
        return Err(io::Error::last_os_error());
    }
    drop(writer);
    Ok(())
}
