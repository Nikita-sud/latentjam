// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The window's commands to the player, in the order they were given. One that names a whole
//! library's songs is made on a thread, as copying them takes the window's thread for several
//! frames; whatever is sent meanwhile goes after it.

use std::collections::VecDeque;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use lj_player::Command;

/// Songs a command may name and still be made at once.
pub const AT_ONCE: usize = 2_000;

type Make = Box<dyn FnOnce() -> Command + Send>;

#[derive(Default)]
struct Line {
    waiting: VecDeque<Make>,
    /// A thread makes them.
    running: bool,
}

#[derive(Clone)]
pub struct Outbox {
    player: Sender<Command>,
    line: Arc<Mutex<Line>>,
}

impl Outbox {
    pub fn new(player: Sender<Command>) -> Outbox {
        Outbox {
            player,
            line: Arc::default(),
        }
    }

    fn line(&self) -> MutexGuard<'_, Line> {
        self.line.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn send(&self, command: Command) {
        let mut line = self.line();
        if line.running {
            line.waiting.push_back(Box::new(move || command));
        } else {
            let _ = self.player.send(command);
        }
    }

    /// Sends what `make` gives, made at once when it names few `songs`.
    pub fn send_made(&self, songs: usize, make: impl FnOnce() -> Command + Send + 'static) {
        if songs <= AT_ONCE {
            return self.send(make());
        }
        let mut line = self.line();
        line.waiting.push_back(Box::new(make));
        if std::mem::replace(&mut line.running, true) {
            return;
        }
        drop(line);
        let outbox = self.clone();
        let started = std::thread::Builder::new()
            .name("lj-commands".into())
            .spawn(move || outbox.run());
        if started.is_err() {
            self.run();
        }
    }

    fn run(&self) {
        loop {
            let make = {
                let mut line = self.line();
                match line.waiting.pop_front() {
                    Some(make) => make,
                    None => {
                        line.running = false;
                        return;
                    }
                }
            };
            let _ = self.player.send(make());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;

    #[test]
    fn a_large_command_is_made_on_a_thread_and_what_follows_waits_for_it() {
        let (tx, rx) = channel();
        let outbox = Outbox::new(tx);
        let (go, gate) = channel::<()>();
        outbox.send(Command::Next);
        outbox.send_made(AT_ONCE + 1, move || {
            gate.recv().unwrap();
            Command::SeekTo(1)
        });
        outbox.send(Command::SeekTo(2));
        outbox.send_made(1, || Command::SeekTo(3));
        assert!(matches!(rx.recv().unwrap(), Command::Next));
        assert!(rx.try_recv().is_err(), "nothing overtakes it");
        go.send(()).unwrap();
        for want in 1..=3 {
            let got = rx.recv().unwrap();
            assert!(matches!(got, Command::SeekTo(at) if at == want), "{got:?}");
        }
        // Few songs again: at once.
        while outbox.line().running {
            std::thread::yield_now();
        }
        outbox.send_made(1, || Command::Previous);
        assert!(matches!(rx.try_recv().unwrap(), Command::Previous));
    }
}
