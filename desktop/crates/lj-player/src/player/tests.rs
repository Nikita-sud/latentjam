// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The player thread at rest does no work: it sleeps until a command or news comes, and wakes
//! once for each. Silent: the null output, synthetic tones in temp folders.

use std::collections::VecDeque;
use std::f64::consts::PI;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use lj_audio::NullOutput;
use lj_core::{AudioOutput, Decoder, DecoderFactory, OutputEvent, PcmFormat, Wake};
use lj_playback::model::{TrackDescriptor, TrackId};

use super::Player;
use crate::core::{PlayerConfig, PlayerCore};
use crate::loudness::NormalizationPhase;
use crate::state::{Command, PlayerState};

const RATE: u32 = 48_000;
/// How long "nothing happens" is watched.
const REST: Duration = Duration::from_secs(2);
/// Generous: a loaded test machine, a debug build.
const PROMPT: Duration = Duration::from_millis(750);

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "lj-player-idle-{}-{name}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A 16-bit stereo WAV of a quiet 1 kHz sine.
fn tone(path: &Path, seconds: f64) {
    let frames = (seconds * f64::from(RATE)) as usize;
    let data = (frames * 4) as u32;
    let mut b = Vec::with_capacity(44 + data as usize);
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + data).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&2u16.to_le_bytes());
    b.extend_from_slice(&RATE.to_le_bytes());
    b.extend_from_slice(&(RATE * 4).to_le_bytes());
    b.extend_from_slice(&4u16.to_le_bytes());
    b.extend_from_slice(&16u16.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&data.to_le_bytes());
    for i in 0..frames {
        let v = 0.25 * (2.0 * PI * 1000.0 * i as f64 / f64::from(RATE)).sin();
        let s = (v * 32767.0).round() as i16;
        b.extend_from_slice(&s.to_le_bytes());
        b.extend_from_slice(&s.to_le_bytes());
    }
    std::fs::write(path, b).unwrap();
}

fn track(path: &Path, seconds: f64) -> TrackDescriptor {
    TrackDescriptor {
        title: Some("tone".into()),
        duration_ms: Some((seconds * 1000.0) as i64),
        audio_uri: Some(path.to_string_lossy().into_owned()),
        ..TrackDescriptor::new(TrackId("id:tone".into()))
    }
}

/// The app's decoders, except that the loudness thread waits at its open until the test lets it
/// go: the scan's end then comes exactly when the test says.
#[derive(Clone, Default)]
struct Gate(Arc<(Mutex<bool>, Condvar)>);

impl Gate {
    fn open(&self) {
        *self.0 .0.lock().unwrap() = true;
        self.0 .1.notify_all();
    }
}

struct GatedDecoders(Gate);

impl DecoderFactory for GatedDecoders {
    fn open(&self, path: &Path) -> lj_core::Result<Box<dyn Decoder>> {
        if std::thread::current().name() == Some("loudness") {
            let (open, turn) = &*(self.0).0;
            let mut is_open = open.lock().unwrap();
            while !*is_open {
                is_open = turn.wait(is_open).unwrap();
            }
        }
        lj_audio::AppDecoders.open(path)
    }
}

/// The null output, with events the test makes up and the wake it was given.
#[derive(Clone, Default)]
struct Events {
    queue: Arc<Mutex<VecDeque<OutputEvent>>>,
    wake: Arc<Mutex<Option<Wake>>>,
}

impl Events {
    /// What the system's notice does: the event is there, and the player is woken.
    fn report(&self, event: OutputEvent) {
        self.queue.lock().unwrap().push_back(event);
        let wake = self
            .wake
            .lock()
            .unwrap()
            .clone()
            .expect("the player gave a wake");
        wake();
    }
}

struct EventOutput {
    inner: NullOutput,
    events: Events,
}

impl AudioOutput for EventOutput {
    fn open(&mut self, preferred: PcmFormat) -> lj_core::Result<PcmFormat> {
        self.inner.open(preferred)
    }
    fn start(&mut self, render: lj_core::RenderCallback) -> lj_core::Result<()> {
        self.inner.start(render)
    }
    fn set_paused(&mut self, paused: bool) {
        self.inner.set_paused(paused);
    }
    fn stop(&mut self) {
        self.inner.stop();
    }
    fn poll_event(&mut self) -> Option<OutputEvent> {
        self.events.queue.lock().unwrap().pop_front()
    }
    fn set_wake(&mut self, wake: Wake) {
        *self.events.wake.lock().unwrap() = Some(wake);
    }
    fn device_format(&mut self, preferred: PcmFormat) -> lj_core::Result<PcmFormat> {
        self.inner.device_format(preferred)
    }
}

struct Rig {
    player: Player,
    events: Events,
    gate: Gate,
}

fn rig(data_dir: Option<PathBuf>) -> Rig {
    let events = Events::default();
    let gate = Gate::default();
    let core = PlayerCore::new(
        PlayerConfig {
            data_dir,
            ..PlayerConfig::default()
        },
        Arc::new(GatedDecoders(gate.clone())),
        Box::new(EventOutput {
            inner: NullOutput::new(None),
            events: events.clone(),
        }),
    );
    Rig {
        player: Player::start(core),
        events,
        gate,
    }
}

/// Waits for `ready` on the published state; how long it took.
fn wait_for(
    player: &Player,
    within: Duration,
    what: &str,
    ready: impl Fn(&PlayerState) -> bool,
) -> Duration {
    let start = Instant::now();
    while !ready(&player.state()) {
        assert!(start.elapsed() < within, "{what}: not within {within:?}");
        std::thread::sleep(Duration::from_millis(2));
    }
    start.elapsed()
}

/// Waits until the thread has not woken for `quiet` (fades, the quiet before the stream pauses,
/// a pause settling in the history); the wakes counted then.
fn settle(player: &Player, quiet: Duration) -> u64 {
    let start = Instant::now();
    let mut seen = player.iterations();
    let mut since = Instant::now();
    loop {
        std::thread::sleep(Duration::from_millis(20));
        let now = player.iterations();
        if now != seen {
            seen = now;
            since = Instant::now();
        } else if since.elapsed() >= quiet {
            return now;
        }
        assert!(start.elapsed() < Duration::from_secs(20), "never settled");
    }
}

/// Over a real [`REST`], the thread does not wake once.
fn assert_rests(player: &Player, what: &str) {
    let before = player.iterations();
    std::thread::sleep(REST);
    assert_eq!(player.iterations() - before, 0, "{what}: woke at rest");
}

#[test]
fn an_empty_player_sleeps_until_a_command_a_device_event_or_a_loudness_result() {
    let dir = scratch("empty");
    let path = dir.join("tone.wav");
    tone(&path, 2.0);
    let r = rig(None);
    settle(&r.player, Duration::from_millis(300));
    assert_rests(&r.player, "fresh");

    // A command: one wake, handled at once.
    let before = r.player.iterations();
    r.player.send(Command::SetVolume(0.25));
    let took = wait_for(&r.player, PROMPT, "the volume", |s| s.volume == 0.25);
    assert!(took < PROMPT, "{took:?}");
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(r.player.iterations() - before, 1, "a command");
    assert_rests(&r.player, "after a command");

    // A device event: one wake, taken in at once.
    let before = r.player.iterations();
    r.events
        .report(OutputEvent::DeviceLost("unplugged in the test".into()));
    let took = wait_for(&r.player, PROMPT, "the device event", |s| {
        s.last_error
            .as_deref()
            .is_some_and(|e| e.contains("unplugged in the test"))
    });
    assert!(took < PROMPT, "{took:?}");
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(r.player.iterations() - before, 1, "a device event");
    assert_rests(&r.player, "after a device event");

    // A loudness result: the scan is started by commands, then its end wakes the thread once.
    r.player.send(Command::SetNormalizeVolume(true));
    r.player.send(Command::AddToQueue(track(&path, 2.0)));
    wait_for(&r.player, PROMPT, "measuring", |s| {
        s.queue.len() == 1 && s.normalization.phase == NormalizationPhase::Measuring
    });
    let before = settle(&r.player, Duration::from_millis(300));
    r.gate.open();
    wait_for(&r.player, Duration::from_secs(20), "the measurement", |s| {
        s.normalization.phase == NormalizationPhase::Ready
    });
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(r.player.iterations() - before, 1, "a loudness result");
    assert_rests(&r.player, "after a loudness result");
    drop(r);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_paused_player_sleeps_once_its_pause_has_settled() {
    let dir = scratch("paused");
    let path = dir.join("tone.wav");
    tone(&path, 5.0);
    // A data folder: the saved queue and the listening history are written too.
    let r = rig(Some(dir.join("data")));
    r.player.send(Command::PlayTracks {
        tracks: vec![track(&path, 5.0)],
        index: 0,
    });
    wait_for(&r.player, Duration::from_secs(5), "playing", |s| {
        s.playing && s.position_ms > 200
    });
    // While it plays the thread keeps its cadence.
    let before = r.player.iterations();
    std::thread::sleep(Duration::from_millis(400));
    let playing = r.player.iterations() - before;
    // At least a few: the count itself depends on how loaded the machine is (a check machine
    // gave 6 where this Mac gives about 20); what matters is that it is far from the zero below.
    assert!(playing >= 2, "{playing} wakes in 400 ms of playing");
    r.player.send(Command::Pause);
    wait_for(&r.player, PROMPT, "paused", |s| !s.playing);
    // The fade, the quiet before the stream pauses, the pause settling in the history.
    settle(&r.player, Duration::from_millis(1_200));
    assert_rests(&r.player, "paused");

    // A device event the player has nothing to do about: one wake.
    let before = r.player.iterations();
    r.events.report(OutputEvent::DeviceChanged);
    let start = Instant::now();
    while !r.events.queue.lock().unwrap().is_empty() {
        assert!(
            start.elapsed() < PROMPT,
            "the device event was not taken in"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(r.player.iterations() - before, 1, "a device event");
    assert_rests(&r.player, "after a device event");

    // A loudness result while paused: one wake.
    r.player.send(Command::SetNormalizeVolume(true));
    wait_for(&r.player, PROMPT, "measuring", |s| {
        s.normalization.phase == NormalizationPhase::Measuring
    });
    let before = settle(&r.player, Duration::from_millis(1_200));
    r.gate.open();
    wait_for(&r.player, Duration::from_secs(20), "the measurement", |s| {
        s.normalization.phase == NormalizationPhase::Ready
    });
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(r.player.iterations() - before, 1, "a loudness result");
    assert_rests(&r.player, "after a loudness result");

    // A command wakes the stream for its half second of quiet, then all rests again.
    let before = r.player.iterations();
    r.player.send(Command::SetVolume(0.5));
    let took = wait_for(&r.player, PROMPT, "the volume", |s| s.volume == 0.5);
    assert!(took < PROMPT, "{took:?}");
    let after = settle(&r.player, Duration::from_millis(1_200));
    assert!(
        after - before <= 60,
        "{} wakes for one command",
        after - before
    );
    assert_rests(&r.player, "after a command");
    drop(r);
    let _ = std::fs::remove_dir_all(&dir);
}
