// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Ending the process where it stands.

/// Ends this process at once with `code`: nothing registered to run at the end runs (neither ours
/// nor a library's, which might wait for something that never comes), and the system takes it for
/// an ordinary end, not for a crash. Everything to be kept must be saved before.
pub fn end_now(code: i32) -> ! {
    #[cfg(unix)]
    // SAFETY: ends the process; touches no memory of ours.
    unsafe {
        libc::_exit(code)
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
        // SAFETY: this process's own handle, which needs no closing.
        unsafe { TerminateProcess(GetCurrentProcess(), code as u32) };
        // Not reached: a process may always end itself.
        std::process::abort()
    }
    #[cfg(not(any(unix, windows)))]
    {
        std::process::exit(code)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};

    const CHILD_ENV: &str = "LJ_END_NOW_TEST_CHILD";

    /// Not a test of its own: the process the test below starts.
    #[test]
    fn end_now_child_entry() {
        if std::env::var_os(CHILD_ENV).is_some() {
            end_now(7);
        }
    }

    #[test]
    fn the_process_ends_with_the_code_given() {
        let status = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "end_now::tests::end_now_child_entry"])
            .env(CHILD_ENV, "1")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(7));
    }
}
