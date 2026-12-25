// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The data folder's lock: one process at a time reads and writes a data folder. Every other
//! guard of its files (the backup's data lock, the tag journal's, the order of the settings'
//! saves, the copies the window keeps) holds inside one process only; two processes on one folder
//! would tear and overwrite each other's files, and the second one's start-up sweeps would remove
//! files the first is still using. So the program takes this lock before it reads a file of the
//! folder and keeps it until it ends.
//!
//! It is the system's own lock on an open file ([`File::try_lock`]: `flock` on Linux and macOS,
//! `LockFileEx` on Windows), held by the open file: the system lets go of it when the process
//! ends in any way, a crash or a kill included, so no stale lock is ever left behind (a file with
//! a process number in it would be). The file is opened so that a program started by this one
//! (the analysis worker) does not inherit it. (A process being started shares it only until its
//! program runs: a lock dropped in that moment stays held a moment longer, never shorter.)
//!
//! A folder on a file system that keeps no such locks (some network shares) cannot be guarded:
//! the program then runs as before this lock, and says so in its log. On Linux an NFS share
//! keeps `flock` locks through the server's lock manager when it runs, and locally only (seen by
//! the processes of this machine, not of another one) when it is mounted with `nolock`.

use std::fs::{File, OpenOptions, TryLockError};
use std::io;
use std::path::{Path, PathBuf};

/// The lock file in the data folder. Its content is nothing: only its lock means something.
pub const LOCK_FILE: &str = "latentjam.lock";

/// Held for as long as the process uses the data folder; dropped, the folder is free.
#[derive(Debug)]
pub struct DataLock {
    _file: File,
    path: PathBuf,
}

impl DataLock {
    /// The lock file.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

/// What [`lock_data_folder`] found.
#[derive(Debug)]
pub enum Locked {
    /// This process has the folder.
    Held(DataLock),
    /// Another process has it: this one must not read or write a file of it.
    Busy,
    /// The folder's file system keeps no lock (or the lock file cannot be made): nothing guards
    /// the folder, as before this lock.
    Unguarded(io::Error),
}

/// Takes the lock of the data folder `data` (made if missing). While another process holds it,
/// `wait(round)` is asked whether to try again (after waiting itself, e.g. while a copy that
/// closed its window saves its last files and ends): `false` gives up with [`Locked::Busy`].
pub fn lock_data_folder(data: &Path, mut wait: impl FnMut(u32) -> bool) -> Locked {
    let path = data.join(LOCK_FILE);
    let file = std::fs::create_dir_all(data).and_then(|()| {
        // Read and write: Windows locks only a file opened for one of them; std opens it so a
        // child process does not inherit it (O_CLOEXEC, a handle not inheritable).
        OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
    });
    let file = match file {
        Ok(f) => f,
        Err(e) => return Locked::Unguarded(e),
    };
    let mut round = 0;
    loop {
        match file.try_lock() {
            Ok(()) => return Locked::Held(DataLock { _file: file, path }),
            Err(TryLockError::WouldBlock) => {
                if !wait(round) {
                    return Locked::Busy;
                }
                round += 1;
            }
            Err(TryLockError::Error(e)) => return Locked::Unguarded(e),
        }
    }
}

/// How long a start waits for a copy that holds the folder to end (rounds × pause): the time a
/// copy whose window has closed takes to save the queue and its last listen and end, with room.
pub const WAIT_ROUNDS: u32 = 50;
pub const WAIT_PAUSE: std::time::Duration = std::time::Duration::from_millis(100);

/// The wait [`lock_data_folder`] uses at the program's start: [`WAIT_ROUNDS`] × [`WAIT_PAUSE`].
pub fn wait_at_start(round: u32) -> bool {
    wait_for(round, WAIT_ROUNDS)
}

/// The wait of a process started in the place of one that lost its graphics device and is ending:
/// six times as long, as the system lets go of a process only when its graphics driver has.
pub fn wait_after_restart(round: u32) -> bool {
    wait_for(round, 6 * WAIT_ROUNDS)
}

fn wait_for(round: u32, rounds: u32) -> bool {
    if round >= rounds {
        return false;
    }
    std::thread::sleep(WAIT_PAUSE);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    const CHILD_DIR: &str = "LATENTJAM_TEST_LOCK_DIR";
    const CHILD_MODE: &str = "LATENTJAM_TEST_LOCK_MODE";

    fn temp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("lj-data-lock-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    /// The other half of the tests below: does nothing unless started by them.
    ///
    /// The lock that a test lets go of is held in a process like this one, which starts nothing
    /// while it lets go: a process started meanwhile by another thread shares the open files of
    /// the one that starts it until it runs its own program (the descriptors kept from it are
    /// closed only then), and so holds their locks for that moment. The tests of this binary run
    /// side by side and start processes all the time, so a lock dropped in the test binary itself
    /// is now and then still held a moment later; that only ever keeps a lock longer, never
    /// gives one to a second holder.
    #[test]
    fn the_lock_in_a_process_of_its_own() {
        let (Some(dir), Some(mode)) = (std::env::var_os(CHILD_DIR), std::env::var_os(CHILD_MODE))
        else {
            return;
        };
        let dir = PathBuf::from(dir);
        let mode = mode.to_string_lossy().into_owned();
        match mode.as_str() {
            // Tries the lock once and says what it found.
            "try" => say(&dir, &mode, word(&lock_data_folder(&dir, |_| false))),
            // Takes it, says so, and waits to be killed (a crash: nothing of this process lets
            // go of the lock).
            "hold" => {
                let found = lock_data_folder(&dir, |_| false);
                say(&dir, &mode, word(&found));
                loop {
                    std::thread::sleep(Duration::from_secs(1));
                }
            }
            // Takes it and starts a process that lives on (`idle`); at `go` lets go of the lock
            // and says so, and lives on itself until `end`: the drop frees the folder, not the
            // end of this process or of the one it started.
            "let-go" => {
                let found = lock_data_folder(&dir, |_| false);
                let mut idle = child(&dir, "idle");
                say(&dir, &mode, word(&found));
                wait_for(&dir.join("go"));
                drop(found);
                say(&dir, &mode, "let go");
                wait_for(&dir.join("end"));
                idle.wait().unwrap();
            }
            // Started by `let-go` while it holds the lock: lives until `end`.
            "idle" => {
                say(&dir, &mode, "idle");
                wait_for(&dir.join("end"));
            }
            // The waits of one process on a lock it holds itself (see the test that starts it).
            "wait" => say(&dir, &mode, &waits_in_one_process(&dir)),
            _ => panic!("no such mode: {mode}"),
        }
    }

    fn word(found: &Locked) -> &'static str {
        match found {
            Locked::Held(_) => "held",
            Locked::Busy => "busy",
            Locked::Unguarded(_) => "unguarded",
        }
    }

    /// Says `word` for `mode`: whole or not at all (written aside, then renamed).
    fn say(dir: &Path, mode: &str, word: &str) {
        let part = dir.join(format!("said-{mode}.part"));
        std::fs::write(&part, word).unwrap();
        std::fs::rename(&part, dir.join(format!("said-{mode}"))).unwrap();
    }

    /// Waits until `file` is there, as long as a slow machine may need (a minute).
    fn wait_for(file: &Path) {
        let started = Instant::now();
        while !file.exists() {
            assert!(
                started.elapsed() < Duration::from_secs(60),
                "{}: never came",
                file.display()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn child(dir: &Path, mode: &str) -> std::process::Child {
        Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "instance::lock::tests::the_lock_in_a_process_of_its_own",
                "--test-threads=1",
            ])
            .env(CHILD_DIR, dir)
            .env(CHILD_MODE, mode)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap()
    }

    /// What a child said, waiting for it as long as a slow machine may need (a minute).
    fn said(dir: &Path, mode: &str) -> String {
        let file = dir.join(format!("said-{mode}"));
        let started = Instant::now();
        loop {
            if let Ok(s) = std::fs::read_to_string(&file) {
                if !s.is_empty() {
                    let _ = std::fs::remove_file(&file);
                    return s;
                }
            }
            assert!(
                started.elapsed() < Duration::from_secs(60),
                "{mode}: no word"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn try_in_child(dir: &Path) -> String {
        let mut c = child(dir, "try");
        assert!(c.wait().unwrap().success());
        said(dir, "try")
    }

    /// A second process finds the folder busy while the first holds it, and free once it let go,
    /// while the first and a process it started when it held the lock still run.
    #[test]
    fn a_second_process_finds_the_folder_busy_until_the_first_lets_go() {
        let dir = temp("two");
        let mut first = child(&dir, "let-go");
        assert_eq!(said(&dir, "let-go"), "held");
        assert_eq!(said(&dir, "idle"), "idle");
        assert_eq!(try_in_child(&dir), "busy");
        std::fs::write(dir.join("go"), b"").unwrap();
        assert_eq!(said(&dir, "let-go"), "let go");
        assert_eq!(try_in_child(&dir), "held");
        std::fs::write(dir.join("end"), b"").unwrap();
        assert!(first.wait().unwrap().success());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The lock file is the data folder's own.
    #[test]
    fn the_lock_file_is_in_the_data_folder() {
        let dir = temp("path");
        let Locked::Held(lock) = lock_data_folder(&dir, |_| false) else {
            panic!("the lock was not taken");
        };
        assert_eq!(lock.path(), dir.join(LOCK_FILE));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A process that dies holding the lock (killed: nothing of it runs on) leaves no lock.
    #[test]
    fn the_lock_of_a_process_that_died_is_gone() {
        let dir = temp("died");
        let mut holder = child(&dir, "hold");
        assert_eq!(said(&dir, "hold"), "held");
        assert!(matches!(lock_data_folder(&dir, |_| false), Locked::Busy));
        holder.kill().unwrap();
        holder.wait().unwrap();
        assert!(matches!(lock_data_folder(&dir, |_| false), Locked::Held(_)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// In one process too a second take of the lock is refused (each open of the file is a
    /// holder of its own), and the wait is asked before each new try. Run in a process of its
    /// own, which starts nothing while it lets go of the lock (see the other half above).
    #[test]
    fn a_held_folder_is_tried_again_while_the_wait_says_so() {
        let dir = temp("wait");
        let mut c = child(&dir, "wait");
        assert!(c.wait().unwrap().success());
        assert_eq!(
            said(&dir, "wait"),
            "held after rounds [0, 1, 2]; busy after 4 rounds"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The body of the test above: what it found, in words.
    fn waits_in_one_process(dir: &Path) -> String {
        let Locked::Held(lock) = lock_data_folder(dir, |_| false) else {
            return "the first lock was not taken".into();
        };
        let mut asked = Vec::new();
        let mut lock = Some(lock);
        let found = lock_data_folder(dir, |round| {
            asked.push(round);
            if round == 2 {
                // The first holder ends while the second waits.
                lock.take();
            }
            // Never for long: a lock that stays taken ends the test with what it found.
            round < 100
        });
        let mut rounds = 0;
        let again = lock_data_folder(dir, |_| {
            rounds += 1;
            rounds < 4
        });
        format!(
            "{} after rounds {asked:?}; {} after {rounds} rounds",
            word(&found),
            word(&again)
        )
    }

    /// A data folder whose lock file cannot be made is not guarded, and says why.
    #[test]
    fn a_folder_that_cannot_hold_the_lock_file_is_unguarded() {
        let dir = temp("unguarded");
        std::fs::create_dir_all(&dir).unwrap();
        let not_a_folder = dir.join("file");
        std::fs::write(&not_a_folder, b"").unwrap();
        assert!(matches!(
            lock_data_folder(&not_a_folder, |_| false),
            Locked::Unguarded(_)
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
