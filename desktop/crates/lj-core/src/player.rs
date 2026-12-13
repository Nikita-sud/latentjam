// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The player: one thread that owns the decoder and the audio output, driven by commands over a
//! channel, publishing its state to subscribers. Nothing here knows which decoder or device is
//! behind the traits, so the transport logic is tested with fakes.

use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::model::Track;
use crate::traits::{AudioOutput, Decoder, DecoderFactory, PcmFormat};

/// "Previous" restarts the current track when it has played longer than this.
pub const RESTART_THRESHOLD_MS: u64 = 3000;

#[derive(Clone, Debug)]
pub enum Command {
    /// Replace the queue and start playing `tracks[index]`.
    PlayQueue(Arc<[Track]>, usize),
    Toggle,
    Play,
    Pause,
    Next,
    Previous,
    Seek(u64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Status {
    #[default]
    Stopped,
    Playing,
    Paused,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlayerState {
    pub track: Option<Track>,
    pub index: Option<usize>,
    pub queue_len: usize,
    pub status: Status,
    pub position_ms: u64,
    pub duration_ms: u64,
    /// The latest failure (a file that would not play, a device error). Kept until replaced.
    pub last_error: Option<String>,
}

type Subscriber = Box<dyn Fn(&PlayerState) + Send>;

struct Shared {
    state: Mutex<PlayerState>,
    subscribers: Mutex<Vec<Subscriber>>,
}

/// Handle to the playback thread. Dropping it stops the thread.
pub struct Player {
    tx: Option<Sender<Command>>,
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl Player {
    pub fn new(factory: Box<dyn DecoderFactory>, output: Box<dyn AudioOutput>) -> Player {
        let (tx, rx) = mpsc::channel();
        let shared = Arc::new(Shared {
            state: Mutex::new(PlayerState::default()),
            subscribers: Mutex::new(Vec::new()),
        });
        let engine = Engine::new(factory, output, rx, shared.clone());
        let thread = std::thread::Builder::new()
            .name("player".into())
            .spawn(move || engine.run())
            .expect("spawn player thread");
        Player {
            tx: Some(tx),
            shared,
            thread: Some(thread),
        }
    }

    pub fn send(&self, cmd: Command) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(cmd);
        }
    }

    /// Calls `f` now with the current state and then on every change, from the player thread.
    pub fn subscribe(&self, f: impl Fn(&PlayerState) + Send + 'static) {
        // Holding the list while reading the state means no change can slip in between.
        let mut subs = self.shared.subscribers.lock().unwrap();
        let current = self.state();
        f(&current);
        subs.push(Box::new(f));
    }

    pub fn state(&self) -> PlayerState {
        self.shared.state.lock().unwrap().clone()
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        // Closing the channel ends the thread's loop.
        self.tx.take();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// What "Previous" should do, given the queue position and how far the track has played.
#[derive(Debug, PartialEq, Eq)]
pub enum PreviousAction {
    Restart,
    GoTo(usize),
}

pub fn previous_action(index: usize, position_ms: u64) -> PreviousAction {
    if position_ms > RESTART_THRESHOLD_MS || index == 0 {
        PreviousAction::Restart
    } else {
        PreviousAction::GoTo(index - 1)
    }
}

struct Engine {
    factory: Box<dyn DecoderFactory>,
    output: Box<dyn AudioOutput>,
    rx: Receiver<Command>,
    shared: Arc<Shared>,
    queue: Arc<[Track]>,
    index: Option<usize>,
    decoder: Option<Box<dyn Decoder>>,
    format: Option<PcmFormat>,
    status: Status,
    /// Track position at the last flush; the output's played frames count on top of it.
    base_ms: u64,
    duration_ms: u64,
    /// The decoder hit the end; waiting for the output to play what is queued.
    draining_since: Option<Instant>,
    last_error: Option<String>,
    buf: Vec<f32>,
    published: PlayerState,
}

impl Engine {
    fn new(
        factory: Box<dyn DecoderFactory>,
        output: Box<dyn AudioOutput>,
        rx: Receiver<Command>,
        shared: Arc<Shared>,
    ) -> Engine {
        Engine {
            factory,
            output,
            rx,
            shared,
            queue: Arc::from(Vec::new()),
            index: None,
            decoder: None,
            format: None,
            status: Status::Stopped,
            base_ms: 0,
            duration_ms: 0,
            draining_since: None,
            last_error: None,
            buf: Vec::new(),
            published: PlayerState::default(),
        }
    }

    fn run(mut self) {
        loop {
            // Block when nothing plays; poll briefly while draining; otherwise only peek, because
            // the output's blocking write already paces the loop.
            let cmd = if self.status != Status::Playing {
                match self.rx.recv() {
                    Ok(c) => Some(c),
                    Err(_) => break,
                }
            } else if self.draining_since.is_some() {
                match self.rx.recv_timeout(Duration::from_millis(10)) {
                    Ok(c) => Some(c),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            } else {
                match self.rx.try_recv() {
                    Ok(c) => Some(c),
                    Err(TryRecvError::Empty) => None,
                    Err(TryRecvError::Disconnected) => break,
                }
            };
            if let Some(cmd) = cmd {
                self.handle(cmd);
            }
            if self.status == Status::Playing {
                self.pump();
            }
            self.publish();
        }
        self.output.close();
    }

    fn handle(&mut self, cmd: Command) {
        match cmd {
            Command::PlayQueue(tracks, index) => {
                // A new choice by the user starts with a clean slate.
                self.last_error = None;
                self.queue = tracks;
                self.start_at(index);
            }
            Command::Toggle => match self.status {
                Status::Playing => self.pause(),
                Status::Paused => self.resume(),
                Status::Stopped => {
                    if let Some(i) = self.index {
                        self.start_at(i);
                    }
                }
            },
            Command::Play => match self.status {
                Status::Paused => self.resume(),
                Status::Stopped => {
                    if let Some(i) = self.index {
                        self.start_at(i);
                    }
                }
                Status::Playing => {}
            },
            Command::Pause => {
                if self.status == Status::Playing {
                    self.pause();
                }
            }
            Command::Next => {
                if let Some(i) = self.index {
                    self.start_at(i + 1);
                }
            }
            Command::Previous => {
                if let Some(i) = self.index {
                    match previous_action(i, self.position_ms()) {
                        PreviousAction::Restart => {
                            if self.decoder.is_some() {
                                self.seek(0);
                            } else {
                                self.start_at(i);
                            }
                        }
                        PreviousAction::GoTo(j) => self.start_at(j),
                    }
                }
            }
            Command::Seek(ms) => self.seek(ms),
        }
    }

    fn pause(&mut self) {
        self.output.set_paused(true);
        self.status = Status::Paused;
    }

    fn resume(&mut self) {
        self.output.set_paused(false);
        self.status = Status::Playing;
    }

    fn seek(&mut self, ms: u64) {
        let Some(d) = self.decoder.as_mut() else {
            return;
        };
        match d.seek(ms) {
            Ok(actual) => {
                self.output.flush();
                self.base_ms = actual;
                self.draining_since = None;
            }
            Err(e) => self.last_error = Some(format!("seek failed: {e}")),
        }
    }

    /// Starts the first track at or after `index` that opens. Files that fail are skipped and the
    /// failure is recorded; past the end of the queue the player stops.
    fn start_at(&mut self, index: usize) {
        self.output.flush();
        self.decoder = None;
        self.draining_since = None;
        self.base_ms = 0;
        let mut i = index;
        while i < self.queue.len() {
            let track = &self.queue[i];
            match self.factory.open(&track.path) {
                Ok(d) => {
                    let fmt = d.format();
                    if self.format != Some(fmt) {
                        if let Err(e) = self.output.configure(fmt) {
                            self.last_error = Some(e.to_string());
                            self.format = None;
                            self.stop_at(i);
                            return;
                        }
                        self.format = Some(fmt);
                    }
                    self.duration_ms = d.duration_ms().unwrap_or(track.duration_ms);
                    self.decoder = Some(d);
                    self.index = Some(i);
                    self.output.set_paused(false);
                    self.status = Status::Playing;
                    return;
                }
                Err(e) => {
                    eprintln!("[player] skipping {}: {e}", track.path.display());
                    self.last_error = Some(format!("{}: {e}", track.title));
                    i += 1;
                }
            }
        }
        // Past the end: keep showing the last track, stopped.
        let last = self.queue.len().checked_sub(1).map(|l| index.min(l));
        self.stop_at(last.unwrap_or(0));
        if self.queue.is_empty() {
            self.index = None;
        }
    }

    fn stop_at(&mut self, i: usize) {
        self.decoder = None;
        self.status = Status::Stopped;
        self.index = Some(i);
        self.base_ms = 0;
        self.duration_ms = self.queue.get(i).map(|t| t.duration_ms).unwrap_or(0);
    }

    /// Moves one block from the decoder to the output, or finishes the track.
    fn pump(&mut self) {
        if let Some(since) = self.draining_since {
            // A device that stopped consuming must not hang the queue forever.
            let done = self.output.played_frames() >= self.output.written_frames()
                || since.elapsed() > Duration::from_secs(5);
            if done {
                self.draining_since = None;
                let next = self.index.map(|i| i + 1).unwrap_or(0);
                self.start_at(next);
            }
            return;
        }
        let Some(d) = self.decoder.as_mut() else {
            self.status = Status::Stopped;
            return;
        };
        match d.read(&mut self.buf) {
            Ok(0) => {
                if let Err(e) = self.output.end_of_track() {
                    self.last_error = Some(e.to_string());
                }
                self.draining_since = Some(Instant::now());
            }
            Ok(_) => {
                if let Err(e) = self.output.write(&self.buf) {
                    self.last_error = Some(e.to_string());
                    let i = self.index.unwrap_or(0);
                    self.stop_at(i);
                }
            }
            Err(e) => {
                // A broken file mid-way: note it and go on with the next one.
                let i = self.index.unwrap_or(0);
                let title = self
                    .queue
                    .get(i)
                    .map(|t| t.title.clone())
                    .unwrap_or_default();
                eprintln!("[player] decode failed in {title}: {e}");
                self.last_error = Some(format!("{title}: {e}"));
                self.start_at(i + 1);
            }
        }
    }

    fn position_ms(&self) -> u64 {
        let Some(fmt) = self.format else { return 0 };
        if self.decoder.is_none() {
            return 0;
        }
        let played = self.output.played_frames();
        self.base_ms + played * 1000 / u64::from(fmt.sample_rate.max(1))
    }

    fn snapshot(&self) -> PlayerState {
        PlayerState {
            track: self.index.and_then(|i| self.queue.get(i).cloned()),
            index: self.index,
            queue_len: self.queue.len(),
            status: self.status,
            position_ms: match self.position_ms() {
                p if self.duration_ms > 0 => p.min(self.duration_ms),
                p => p,
            },
            duration_ms: self.duration_ms,
            last_error: self.last_error.clone(),
        }
    }

    /// Publishes when anything but the position changed, or the position crossed a whole second,
    /// so a playing app redraws about once a second and an idle one not at all.
    fn publish(&mut self) {
        let s = self.snapshot();
        let changed = s.status != self.published.status
            || s.index != self.published.index
            || s.queue_len != self.published.queue_len
            || s.duration_ms != self.published.duration_ms
            || s.last_error != self.published.last_error
            || s.track.as_ref().map(|t| &t.id) != self.published.track.as_ref().map(|t| &t.id)
            || s.position_ms / 1000 != self.published.position_ms / 1000;
        if !changed {
            return;
        }
        *self.shared.state.lock().unwrap() = s.clone();
        for f in self.shared.subscribers.lock().unwrap().iter() {
            f(&s);
        }
        self.published = s;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::TagInfo;
    use crate::{Error, Result};
    use std::path::{Path, PathBuf};

    const RATE: u32 = 1000;

    /// Track `k` decodes to samples of value `k`, so the output can tell which track it got.
    struct FakeDecoder {
        value: f32,
        frames_left: u64,
        total: u64,
    }

    impl Decoder for FakeDecoder {
        fn format(&self) -> PcmFormat {
            PcmFormat {
                sample_rate: RATE,
                channels: 1,
            }
        }
        fn duration_ms(&self) -> Option<u64> {
            Some(self.total * 1000 / u64::from(RATE))
        }
        fn read(&mut self, out: &mut Vec<f32>) -> Result<usize> {
            out.clear();
            let n = self.frames_left.min(50) as usize;
            out.resize(n, self.value);
            self.frames_left -= n as u64;
            Ok(n)
        }
        fn seek(&mut self, ms: u64) -> Result<u64> {
            self.frames_left = self.total - (ms * u64::from(RATE) / 1000).min(self.total);
            Ok(ms)
        }
    }

    struct FakeFactory {
        frames: u64,
    }

    impl DecoderFactory for FakeFactory {
        fn open(&self, path: &Path) -> Result<Box<dyn Decoder>> {
            let name = path.to_string_lossy();
            if name.contains("broken") {
                return Err(Error::Unsupported("format not supported yet".into()));
            }
            let k: f32 = name.trim_start_matches("t").parse().unwrap();
            Ok(Box::new(FakeDecoder {
                value: k,
                frames_left: self.frames,
                total: self.frames,
            }))
        }
    }

    /// Plays `SPEED` times faster than real time and remembers the order of track values.
    struct FakeOutput {
        speed: u64,
        written: u64,
        clock_base: u64,
        since: Option<Instant>,
        log: Arc<Mutex<Vec<i32>>>,
    }

    impl FakeOutput {
        fn played(&self) -> u64 {
            let running = self
                .since
                .map(|s| s.elapsed().as_micros() as u64)
                .unwrap_or(0);
            (self.clock_base + running * u64::from(RATE) * self.speed / 1_000_000).min(self.written)
        }
    }

    impl AudioOutput for FakeOutput {
        fn configure(&mut self, _f: PcmFormat) -> Result<()> {
            self.flush();
            Ok(())
        }
        fn write(&mut self, samples: &[f32]) -> Result<()> {
            if let Some(&v) = samples.first() {
                let mut log = self.log.lock().unwrap();
                if log.last() != Some(&(v as i32)) {
                    log.push(v as i32);
                }
            }
            self.written += samples.len() as u64;
            // Keep at most 100 frames queued, like a small device buffer.
            while self.written - self.played() > 100 {
                std::thread::sleep(Duration::from_millis(1));
            }
            Ok(())
        }
        fn set_paused(&mut self, paused: bool) {
            if paused {
                self.clock_base = self.played();
                self.since = None;
            } else if self.since.is_none() {
                self.since = Some(Instant::now());
            }
        }
        fn played_frames(&self) -> u64 {
            self.played()
        }
        fn written_frames(&self) -> u64 {
            self.written
        }
        fn flush(&mut self) {
            self.written = 0;
            self.clock_base = 0;
            if self.since.is_some() {
                self.since = Some(Instant::now());
            }
        }
        fn close(&mut self) {}
    }

    fn queue(names: &[&str]) -> Arc<[Track]> {
        names
            .iter()
            .map(|n| Track::from_tags(PathBuf::from(n), TagInfo::default(), 0, 0))
            .collect::<Vec<_>>()
            .into()
    }

    fn player(frames: u64, speed: u64) -> (Player, Arc<Mutex<Vec<i32>>>) {
        let log = Arc::new(Mutex::new(Vec::new()));
        let out = FakeOutput {
            speed,
            written: 0,
            clock_base: 0,
            since: None,
            log: log.clone(),
        };
        (
            Player::new(Box::new(FakeFactory { frames }), Box::new(out)),
            log,
        )
    }

    fn wait_for(p: &Player, what: &str, cond: impl Fn(&PlayerState) -> bool) -> PlayerState {
        let start = Instant::now();
        loop {
            let s = p.state();
            if cond(&s) {
                return s;
            }
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "timed out waiting for {what}: {s:?}"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn previous_rule() {
        assert_eq!(previous_action(2, 3001), PreviousAction::Restart);
        assert_eq!(previous_action(2, 3000), PreviousAction::GoTo(1));
        assert_eq!(previous_action(0, 100), PreviousAction::Restart);
    }

    #[test]
    fn queue_plays_to_the_end_and_stops() {
        // 0.5 s tracks at 10x: the whole queue takes about 150 ms.
        let (p, log) = player(500, 10);
        p.send(Command::PlayQueue(queue(&["t0", "t1", "t2"]), 0));
        wait_for(&p, "start", |s| s.status == Status::Playing);
        let s = wait_for(&p, "stop", |s| s.status == Status::Stopped);
        assert_eq!(*log.lock().unwrap(), vec![0, 1, 2]);
        assert_eq!(s.index, Some(2));
    }

    #[test]
    fn broken_file_is_skipped_and_reported() {
        let (p, log) = player(200, 10);
        p.send(Command::PlayQueue(queue(&["t0", "broken", "t2"]), 0));
        wait_for(&p, "start", |s| s.status == Status::Playing);
        let s = wait_for(&p, "stop", |s| s.status == Status::Stopped);
        assert_eq!(*log.lock().unwrap(), vec![0, 2]);
        assert!(s.last_error.unwrap().contains("not supported"));
    }

    #[test]
    fn next_pause_resume() {
        let (p, log) = player(100_000, 1);
        p.send(Command::PlayQueue(queue(&["t0", "t1", "t2"]), 0));
        wait_for(&p, "playing 0", |s| {
            s.index == Some(0) && s.status == Status::Playing
        });
        p.send(Command::Next);
        wait_for(&p, "playing 1", |s| s.index == Some(1));
        p.send(Command::Toggle);
        wait_for(&p, "paused", |s| s.status == Status::Paused);
        std::thread::sleep(Duration::from_millis(50));
        p.send(Command::Toggle);
        wait_for(&p, "resumed", |s| {
            s.status == Status::Playing && s.index == Some(1)
        });
        assert_eq!(*log.lock().unwrap(), vec![0, 1]);
    }

    #[test]
    fn previous_goes_back_early_and_restarts_late() {
        // 100 s tracks at 40x: 3 s of track time pass in 75 ms.
        let (p, log) = player(100_000, 40);
        p.send(Command::PlayQueue(queue(&["t0", "t1"]), 1));
        wait_for(&p, "playing 1", |s| {
            s.index == Some(1) && s.status == Status::Playing
        });
        p.send(Command::Previous);
        wait_for(&p, "back to 0", |s| s.index == Some(0));
        wait_for(&p, "past 3 s", |s| s.position_ms > 3500);
        p.send(Command::Previous);
        let s = wait_for(&p, "restarted", |s| s.position_ms < 2000);
        assert_eq!(s.index, Some(0));
        assert_eq!(*log.lock().unwrap(), vec![1, 0]);
    }

    #[test]
    fn subscribers_hear_changes() {
        let (p, _log) = player(300, 10);
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s2 = seen.clone();
        p.subscribe(move |s| s2.lock().unwrap().push(s.status));
        p.send(Command::PlayQueue(queue(&["t0"]), 0));
        wait_for(&p, "stop", |s| {
            s.status == Status::Stopped && s.index == Some(0)
        });
        std::thread::sleep(Duration::from_millis(20));
        let seen = seen.lock().unwrap();
        assert!(seen.contains(&Status::Playing));
        assert_eq!(seen.last(), Some(&Status::Stopped));
    }
}
