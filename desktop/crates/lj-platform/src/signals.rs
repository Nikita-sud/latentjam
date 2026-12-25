// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Being asked to end by a signal: `kill` and a session's end (SIGTERM), Ctrl+C in the terminal
//! (SIGINT), the terminal or the session gone (SIGHUP). Unanswered they stop the program where it
//! stands; here they ask it to end as Quit does.
//!
//! The handler itself only writes a byte to a pipe and gives SIGTERM and SIGINT back to the
//! system, so a second one ends a program that does not end by itself. SIGHUP is no such second
//! one, nor does it make the next one so: at the end of a session systemd sends it together with
//! SIGTERM, in either order.

use std::io::{self, Read};
use std::os::fd::{FromRawFd, OwnedFd, RawFd};
use std::sync::atomic::{AtomicI32, Ordering};

// Where the system keeps the calling thread's error number.
#[cfg(target_os = "linux")]
use libc::__errno_location as errno;
#[cfg(not(target_os = "linux"))]
use libc::__error as errno;

const SIGNALS: [libc::c_int; 3] = [libc::SIGTERM, libc::SIGINT, libc::SIGHUP];

/// The pipe's writing end, open for the life of the program.
static ASKED: AtomicI32 = AtomicI32::new(-1);

/// Only calls a signal handler may make: `signal` and `write`. Both may set the error number, which
/// the code this interrupts may be about to read: it gets its own back.
extern "C" fn asked(signal: libc::c_int) {
    // SAFETY: the calls are async-signal-safe; the byte outlives the call; the error number's place
    // is this thread's own.
    unsafe {
        let before = *errno();
        if signal != libc::SIGHUP {
            libc::signal(libc::SIGTERM, libc::SIG_DFL);
            libc::signal(libc::SIGINT, libc::SIG_DFL);
        }
        libc::write(ASKED.load(Ordering::Relaxed), [0u8].as_ptr().cast(), 1);
        *errno() = before;
    }
}

fn pipe() -> io::Result<(OwnedFd, RawFd)> {
    let mut ends: [RawFd; 2] = [-1; 2];
    // SAFETY: a valid place for the two descriptors, which are then this function's own; the
    // programs this one starts get neither.
    unsafe {
        if libc::pipe(ends.as_mut_ptr()) != 0 {
            return Err(io::Error::last_os_error());
        }
        for end in ends {
            libc::fcntl(end, libc::F_SETFD, libc::FD_CLOEXEC);
        }
        Ok((OwnedFd::from_raw_fd(ends[0]), ends[1]))
    }
}

/// Calls `quit` once, on a thread of its own, when a signal asks the program to end. A signal the
/// program was started without (`nohup`) stays ignored. Call once.
pub fn on_quit_signal(quit: impl FnOnce() + Send + 'static) -> io::Result<()> {
    let (reading, writing) = pipe()?;
    ASKED.store(writing, Ordering::Relaxed);
    std::thread::Builder::new()
        .name("quit-signal".into())
        .spawn(move || {
            let mut byte = [0u8; 1];
            if std::fs::File::from(reading).read_exact(&mut byte).is_ok() {
                eprintln!("[app] a signal asks the program to end");
                quit();
                // The reading end closes: later bytes go nowhere (SIGPIPE is ignored in Rust).
            }
        })?;
    for signal in SIGNALS {
        // SAFETY: all-zero is a valid empty description; `asked` is a handler as the system
        // calls it and lives for the whole program.
        unsafe {
            let mut now: libc::sigaction = std::mem::zeroed();
            if libc::sigaction(signal, std::ptr::null(), &mut now) == 0
                && now.sa_sigaction == libc::SIG_IGN
            {
                continue;
            }
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = asked as extern "C" fn(libc::c_int) as libc::sighandler_t;
            action.sa_flags = libc::SA_RESTART;
            libc::sigemptyset(&mut action.sa_mask);
            if libc::sigaction(signal, &action, std::ptr::null_mut()) != 0 {
                return Err(io::Error::last_os_error());
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Lines, Write};
    use std::os::unix::process::{CommandExt, ExitStatusExt};
    use std::process::{Child, ChildStdout, Command, Stdio};
    use std::time::{Duration, Instant};

    const CHILD_ENV: &str = "LJ_SIGNAL_TEST_CHILD";

    /// Not a test of its own: the process the tests below start. It says when it listens, when it
    /// was asked to end, and answers each line it is given, so a test knows it is alive.
    #[test]
    fn signal_child_entry() {
        if std::env::var_os(CHILD_ENV).is_none() {
            return;
        }
        on_quit_signal(|| println!("\nasked")).unwrap();
        println!("\nlistening");
        for line in std::io::stdin().lines() {
            println!("\nheard {}", line.unwrap());
        }
    }

    struct Started {
        child: Child,
        said: Lines<BufReader<ChildStdout>>,
    }

    impl Started {
        /// `ignoring`: a signal it is started without, as `nohup` does.
        fn new(ignoring: Option<libc::c_int>) -> Started {
            let module = module_path!().split_once("::").unwrap().1;
            let mut command = Command::new(std::env::current_exe().unwrap());
            command
                .args(["--exact", &format!("{module}::signal_child_entry")])
                .arg("--nocapture")
                .env(CHILD_ENV, "1")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped());
            // SAFETY: only `signal` is called between the fork and the start.
            unsafe {
                command.pre_exec(move || {
                    for s in SIGNALS {
                        libc::signal(s, libc::SIG_DFL);
                    }
                    if let Some(s) = ignoring {
                        libc::signal(s, libc::SIG_IGN);
                    }
                    Ok(())
                });
            }
            let mut child = command.spawn().unwrap();
            let said = BufReader::new(child.stdout.take().unwrap()).lines();
            let mut started = Started { child, said };
            assert!(started.says("listening"));
            started
        }

        fn send(&self, signal: libc::c_int) {
            // SAFETY: a process this test started and has not waited for yet.
            unsafe { libc::kill(self.child.id() as libc::pid_t, signal) };
        }

        /// Whether it says `words` before it ends.
        fn says(&mut self, words: &str) -> bool {
            self.said.by_ref().any(|l| l.is_ok_and(|l| l == words))
        }

        fn alive(&mut self, n: u32) -> bool {
            let input = self.child.stdin.as_mut().unwrap();
            writeln!(input, "{n}").is_ok() && self.says(&format!("heard {n}"))
        }

        /// The signal that ends it while its input stays open; `None` when it goes on. The system
        /// may let it run on a little after the signal is sent.
        fn ended_soon_by(mut self) -> Option<i32> {
            let until = Instant::now() + Duration::from_secs(30);
            while Instant::now() < until {
                if let Some(status) = self.child.try_wait().unwrap() {
                    return status.signal();
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            None
        }

        /// The signal that ended it, once its input is closed.
        fn ended_by(mut self) -> Option<i32> {
            drop(self.child.stdin.take());
            self.child.wait().unwrap().signal()
        }
    }

    /// The handler called as a function: this process has no pipe, so its `write` fails and sets
    /// an error number. SIGHUP, for which it changes no signal of the process.
    #[test]
    fn the_code_a_signal_interrupts_keeps_its_error_number() {
        assert_eq!(ASKED.load(Ordering::Relaxed), -1);
        // SAFETY: this thread's own error number; the handler may be called from anywhere.
        let after = unsafe {
            *errno() = libc::ENOENT;
            asked(libc::SIGHUP);
            *errno()
        };
        assert_eq!(after, libc::ENOENT);
    }

    #[test]
    fn a_first_signal_asks_and_a_second_ends_the_program() {
        for (first, second) in [
            (libc::SIGTERM, libc::SIGTERM),
            (libc::SIGINT, libc::SIGTERM),
            (libc::SIGTERM, libc::SIGINT),
        ] {
            let mut program = Started::new(None);
            program.send(first);
            assert!(program.says("asked"), "{first}");
            assert!(program.alive(1), "{first}");
            program.send(second);
            assert_eq!(program.ended_soon_by(), Some(second), "{first}");
        }
    }

    #[test]
    fn the_end_of_a_session_sends_two_signals_and_both_ask_once() {
        for pair in [[libc::SIGTERM, libc::SIGHUP], [libc::SIGHUP, libc::SIGTERM]] {
            let mut program = Started::new(None);
            program.send(pair[0]);
            assert!(program.says("asked"), "{pair:?}");
            program.send(pair[1]);
            assert!(program.alive(1), "{pair:?}");
            assert_eq!(program.ended_by(), None, "{pair:?}");
        }
    }

    #[test]
    fn a_signal_the_program_was_started_without_stays_ignored() {
        let mut program = Started::new(Some(libc::SIGHUP));
        program.send(libc::SIGHUP);
        assert!(program.alive(1));
        program.send(libc::SIGTERM);
        assert!(program.says("asked"));
        assert_eq!(program.ended_by(), None);
    }
}
