// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Whether an error says that another program has the file open. Only Windows refuses a file for
//! that; the other systems let a file in use be changed and moved.

use std::io;

/// `ERROR_SHARING_VIOLATION`: another program has the file open and does not share it.
const SHARING_VIOLATION: i32 = 32;
/// `ERROR_LOCK_VIOLATION`: another program has locked the part of the file asked for.
const LOCK_VIOLATION: i32 = 33;

/// Whether `e` means that another program is using the file: the system's own refusal, or an
/// error made by [`error`].
pub fn is(e: &io::Error) -> bool {
    match e.raw_os_error() {
        Some(code) => cfg!(windows) && is_code(code),
        None => e.kind() == io::ErrorKind::ResourceBusy,
    }
}

/// Whether Windows' error `code` says so (the numbers mean other things on other systems).
pub(crate) fn is_code(code: i32) -> bool {
    matches!(code, SHARING_VIOLATION | LOCK_VIOLATION)
}

/// An error of our own that [`is`] knows, for where the system's was put into words.
pub fn error(words: String) -> io::Error {
    io::Error::new(io::ErrorKind::ResourceBusy, words)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_two_windows_codes_and_our_own_error_say_so_and_nothing_else_does() {
        for code in [SHARING_VIOLATION, LOCK_VIOLATION] {
            assert_eq!(is(&io::Error::from_raw_os_error(code)), cfg!(windows));
        }
        for code in [2, 5, 16, 26, 80, 112] {
            assert!(!is(&io::Error::from_raw_os_error(code)), "{code}");
        }
        assert!(is(&error("held".into())));
        assert!(!is(&io::Error::other("held")));
        assert!(!is(&io::ErrorKind::PermissionDenied.into()));
    }

    /// The real refusals, from a file held open here as another program holds it.
    #[cfg(windows)]
    #[test]
    fn a_file_held_open_or_locked_is_told_as_in_use() {
        use std::io::Read;
        use std::os::windows::fs::OpenOptionsExt;
        let file = std::env::temp_dir().join(format!("lj-in-use-{}.txt", std::process::id()));
        std::fs::write(&file, "held").unwrap();
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&file)
            .unwrap();
        let e = std::fs::File::open(&file).expect_err("not shared");
        assert!(is(&e), "{e}");
        drop(held);
        let held = std::fs::File::options().write(true).open(&file).unwrap();
        held.lock().unwrap();
        let mut other = std::fs::File::open(&file).unwrap();
        let e = other.read(&mut [0u8; 4]).expect_err("locked");
        assert!(is(&e), "{e}");
        drop(held);
        drop(other);
        std::fs::remove_file(&file).unwrap();
    }
}
