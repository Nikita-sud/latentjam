// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The player on a thread of its own: commands go in through a channel, states come out to the
//! listeners and to [`Player::state`].
//!
//! While sound plays (or a fade, or the half second of quiet before the stream pauses) the thread
//! ticks every [`BUSY_TICK`]. At rest it does no work at all: it sleeps on its channel with no
//! timeout until a command comes or another thread wakes it with news ([`Command::Wake`]: the
//! device, a loudness scan, a cover read), or, when something really waits on the clock (a pause
//! settling in the listening history, the sleep timer), exactly until then.

use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

use lj_history::files::FileHistoryStore;
use lj_history::ListeningHistory;

use crate::core::{Listener, PlayerCore};
use crate::state::{Command, PlayerState};

/// How often the thread wakes while sound plays: the session's decoders are fed then
/// (`PlaybackSession::poll` wants 10–50 ms).
const BUSY_TICK: Duration = Duration::from_millis(20);

/// The running player. Dropping it shuts the player down (saves, writes the listen in progress).
pub struct Player {
    commands: Sender<Command>,
    state: Arc<Mutex<PlayerState>>,
    listeners: Arc<Mutex<Vec<Listener>>>,
    thread: Mutex<Option<JoinHandle<()>>>,
    /// The log the player writes, shared (`None` when it writes none).
    history: Option<Arc<ListeningHistory<FileHistoryStore>>>,
    /// How many times the thread has woken (tests).
    #[cfg(test)]
    iterations: Arc<std::sync::atomic::AtomicU64>,
}

impl Player {
    /// Runs `core` on a new thread.
    pub fn start(mut core: PlayerCore) -> Player {
        let history = core.history().map(|h| h.shared_history());
        let state = Arc::new(Mutex::new(core.state().clone()));
        let shared = state.clone();
        let listeners: Arc<Mutex<Vec<Listener>>> = Arc::new(Mutex::new(Vec::new()));
        let theirs = listeners.clone();
        core.add_listener(Box::new(move |s: &PlayerState| {
            *shared.lock().unwrap_or_else(PoisonError::into_inner) = s.clone();
            for listener in theirs
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .iter_mut()
            {
                listener(s);
            }
        }));
        let (tx, rx) = mpsc::channel::<Command>();
        let waker = tx.clone();
        core.set_wake(Arc::new(move || {
            let _ = waker.send(Command::Wake);
        }));
        #[cfg(test)]
        let iterations = Arc::new(std::sync::atomic::AtomicU64::new(0));
        #[cfg(test)]
        let counted = iterations.clone();
        let thread = std::thread::Builder::new()
            .name("player".into())
            .spawn(move || loop {
                let received = if !core.idle() {
                    rx.recv_timeout(BUSY_TICK)
                } else {
                    match core.idle_wait_ms() {
                        Some(ms) => rx.recv_timeout(Duration::from_millis(ms as u64)),
                        None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
                    }
                };
                #[cfg(test)]
                counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                match received {
                    Ok(Command::Shutdown) | Err(RecvTimeoutError::Disconnected) => {
                        core.handle(Command::Shutdown);
                        return;
                    }
                    Ok(command) => {
                        core.handle(command);
                        // Commands that came together are handled together, then time moves.
                        while let Ok(command) = rx.try_recv() {
                            if matches!(command, Command::Shutdown) {
                                core.handle(Command::Shutdown);
                                return;
                            }
                            core.handle(command);
                        }
                        core.tick();
                    }
                    Err(RecvTimeoutError::Timeout) => core.tick(),
                }
            })
            .expect("the player thread starts");
        Player {
            commands: tx,
            state,
            listeners,
            thread: Mutex::new(Some(thread)),
            history,
            #[cfg(test)]
            iterations,
        }
    }

    /// How many times the thread has woken so far.
    #[cfg(test)]
    fn iterations(&self) -> u64 {
        self.iterations.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// The listening history the player writes, the same copy (an import folds into it under
    /// its lock, so no listen recorded meanwhile is lost).
    pub fn shared_history(&self) -> Option<Arc<ListeningHistory<FileHistoryStore>>> {
        self.history.clone()
    }

    pub fn send(&self, command: Command) {
        let _ = self.commands.send(command);
    }

    /// A sender for other threads (the media keys' handler).
    pub fn sender(&self) -> Sender<Command> {
        self.commands.clone()
    }

    /// Calls `listener` with the state now and with every new one (on the player's thread: it
    /// must not block).
    pub fn subscribe(&self, mut listener: Listener) {
        let mut listeners = self
            .listeners
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        listener(&self.state());
        listeners.push(listener);
    }

    /// The latest state.
    pub fn state(&self) -> PlayerState {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Saves, writes the listen in progress, stops the sound and waits for the thread.
    pub fn shutdown(&self) {
        let _ = self.commands.send(Command::Shutdown);
        let thread = self
            .thread
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(t) = thread {
            let _ = t.join();
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests;
