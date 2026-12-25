// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The window's work on music files (tag saves, finished and forgotten saves, moves to the
//! Trash, merges, a song copied in) and the end of the program.
//!
//! Such work runs on threads of its own, which the end of the program would stop in the middle of
//! a file. So the end asks for no further file ([`Writing::end`]) and waits for the ones being
//! written ([`Writing::wait`]), without a limit: a file is never left half written to save a few
//! seconds. What a job did not come to, and what it could not do, has no window left to say it:
//! its words are kept in the data folder and said at the next start ([`take_last_words`]).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

/// The words for the next start, in the data folder.
const LAST_WORDS: &str = "last-words.txt";

#[derive(Default)]
struct State {
    ending: bool,
    jobs: usize,
    /// How often a job asked whether it may go on.
    #[cfg(test)]
    asked: usize,
}

/// The jobs on music files under way, and whether the program is ending; every clone is the same.
#[derive(Clone, Default)]
pub struct Writing(Arc<(Mutex<State>, Condvar)>);

impl Writing {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0 .0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A job on music files starts; `None` once the program is ending.
    pub(crate) fn begin(&self) -> Option<Job> {
        let mut state = self.state();
        if state.ending {
            return None;
        }
        state.jobs += 1;
        Some(Job(self.clone()))
    }

    /// Whether the program is ending: a job begins no further file.
    pub(crate) fn ending(&self) -> bool {
        #[cfg_attr(not(test), allow(unused_mut))]
        let mut state = self.state();
        #[cfg(test)]
        {
            state.asked += 1;
        }
        state.ending
    }

    /// Returns once a job was told that it may go on to a file.
    #[cfg(all(test, unix))]
    pub(crate) fn wait_for_a_file(&self) {
        while self.state().asked == 0 {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    /// The program is ending: no job starts from now on, and one under way stops after the file
    /// it is at.
    pub fn end(&self) {
        self.state().ending = true;
    }

    /// Whether a job is under way.
    pub fn busy(&self) -> bool {
        self.state().jobs > 0
    }

    /// Returns once no job is under way.
    pub fn wait(&self) {
        let mut state = self.state();
        while state.jobs > 0 {
            state = self
                .0
                 .1
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }
}

/// One job on music files: the end of the program waits until it is dropped.
pub(crate) struct Job(Writing);

impl Job {
    pub fn writing(&self) -> &Writing {
        &self.0
    }

    /// The job is over. When the program is ending, what it has to say (`words`) is kept in the
    /// data folder for the next start.
    pub fn done(self, data: &Path, words: impl FnOnce() -> Option<String>) {
        if self.0.ending() {
            if let Some(words) = words() {
                keep_last_words(data, &words);
            }
        }
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        self.0.state().jobs -= 1;
        self.0 .0 .1.notify_all();
    }
}

fn last_words(data: &Path) -> PathBuf {
    data.join(LAST_WORDS)
}

/// Adds `words` to those the next start says.
pub(crate) fn keep_last_words(data: &Path, words: &str) {
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
    eprintln!("[ui] for the next start: {words}");
    let path = last_words(data);
    let text = match std::fs::read_to_string(&path) {
        Ok(before) if !before.is_empty() => format!("{before}\n{words}"),
        _ => words.to_string(),
    };
    if let Err(e) = lj_core::atomic_file::write(&path, text.as_bytes()) {
        eprintln!("[ui] not kept for the next start: {e}");
    }
}

/// What the last run's jobs had to say once its window was gone, said once.
pub(crate) fn take_last_words(data: &Path) -> Option<String> {
    let path = last_words(data);
    let text = std::fs::read_to_string(&path).ok()?;
    if let Err(e) = std::fs::remove_file(&path) {
        eprintln!("[ui] {} stays: {e}", path.display());
    }
    (!text.trim().is_empty()).then_some(text)
}
