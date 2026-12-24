// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The player thread at rest does no work: it sleeps until a command or news comes, and wakes
//! once for each. Silent: the null output, synthetic tones in temp folders.

use std::collections::VecDeque;
use std::f64::consts::PI;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use lj_audio::NullOutput;
use lj_core::{AudioOutput, Decoder, DecoderFactory, OutputEvent, PcmFormat, Wake};
use lj_playback::model::{TrackDescriptor, TrackId};

use super::Player;
use crate::core::{PlayerConfig, PlayerCore};
use crate::loudness::NormalizationPhase;
use crate::queue_row::QueueRow;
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
/// go: the scan's end then comes exactly when the test says. The files opened ahead of their turn,
/// on a thread of their own, are counted.
#[derive(Clone, Default)]
struct Gate(Arc<(Mutex<bool>, Condvar)>, Arc<AtomicU64>);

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
        if std::thread::current().name() == Some("next-song") {
            (self.0).1.fetch_add(1, Ordering::SeqCst);
        }
        lj_audio::AppDecoders.open(path)
    }
}

/// The null output, with events the test makes up and the wake it was given; it counts the
/// stream's resumes and suspensions.
#[derive(Clone, Default)]
struct Events {
    queue: Arc<Mutex<VecDeque<OutputEvent>>>,
    wake: Arc<Mutex<Option<Wake>>>,
    resumes: Arc<AtomicU64>,
    suspends: Arc<AtomicU64>,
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
        let count = if paused {
            &self.events.suspends
        } else {
            &self.events.resumes
        };
        count.fetch_add(1, Ordering::SeqCst);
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
    rig_with_clock(data_dir, None)
}

/// As [`rig`], on the test's clock when given (the player's own otherwise).
fn rig_with_clock(data_dir: Option<PathBuf>, clock: Option<Arc<AtomicI64>>) -> Rig {
    let events = Events::default();
    let gate = Gate::default();
    let config = PlayerConfig {
        data_dir,
        ..PlayerConfig::default()
    };
    let factory = Arc::new(GatedDecoders(gate.clone()));
    let output = Box::new(EventOutput {
        inner: NullOutput::new(None),
        events: events.clone(),
    });
    let core = match clock {
        Some(clock) => PlayerCore::with_clock(
            config,
            factory,
            output,
            Box::new(move || clock.load(Ordering::SeqCst)),
        ),
        None => PlayerCore::new(config, factory, output),
    };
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
    let took = wait_for(&r.player, PROMPT, "the device event", |_| {
        r.events.queue.lock().unwrap().is_empty()
    });
    assert!(took < PROMPT, "{took:?}");
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(r.player.iterations() - before, 1, "a device event");
    // Nothing was to play, so nothing stopped: no error for the listener.
    assert_eq!(r.player.state().last_error, None);
    assert_rests(&r.player, "after a device event");

    // A loudness result: the scan is started by commands, then its end wakes the thread once.
    r.player.send(Command::SetNormalizeVolume(true));
    r.player.send(Command::AddToQueue(vec![track(&path, 2.0)]));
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
    // While it plays the thread wakes now and then: about four times a second, fewer on a loaded
    // machine; what matters is that it is not the zero below.
    let before = r.player.iterations();
    std::thread::sleep(Duration::from_secs(1));
    let playing = r.player.iterations() - before;
    assert!(playing >= 2, "{playing} wakes in a second of playing");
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

    // A command: one wake, and the stream stays suspended.
    let resumes = r.events.resumes.load(Ordering::SeqCst);
    let before = r.player.iterations();
    r.player.send(Command::SetVolume(0.5));
    let took = wait_for(&r.player, PROMPT, "the volume", |s| s.volume == 0.5);
    assert!(took < PROMPT, "{took:?}");
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(r.player.iterations() - before, 1, "a command");
    // Once more to save the volume, when it has rested.
    settle(&r.player, Duration::from_millis(1_200));
    assert_eq!(r.player.iterations() - before, 2, "a command and its save");
    assert_eq!(r.events.resumes.load(Ordering::SeqCst), resumes, "resumed");
    assert_rests(&r.player, "after a command");
    drop(r);
    let _ = std::fs::remove_dir_all(&dir);
}

/// While a track plays along the thread wakes a few times a second (it was fifty), and a command
/// is still taken at once.
#[test]
fn a_playing_thread_wakes_only_a_few_times_a_second() {
    let dir = scratch("steady");
    let path = dir.join("tone.wav");
    tone(&path, 30.0);
    let r = rig(Some(dir.join("data")));
    r.player.send(Command::PlayTracks {
        tracks: vec![track(&path, 30.0)],
        index: 0,
    });
    wait_for(&r.player, Duration::from_secs(5), "playing", |s| {
        s.playing && s.position_ms > 200
    });
    let before = r.player.iterations();
    let start = Instant::now();
    std::thread::sleep(Duration::from_secs(3));
    let woke = r.player.iterations() - before;
    // Every quarter of a second at the latest, and for the position every half: one wake serves
    // both, or two do.
    let most = 6 * (start.elapsed().as_secs() + 1);
    assert!((2..=most).contains(&woke), "{woke} wakes in 3 s");
    for step in 1..=5 {
        let volume = step as f32 / 10.0;
        r.player.send(Command::SetVolume(volume));
        wait_for(&r.player, PROMPT, "the volume", |s| s.volume == volume);
    }
    drop(r);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Every kind of command at rest, on the thread: one wake each (and one for each file that is to
/// play next once it is open) and no resume of the stream,
/// counted, not timed. The test's clock moves only when the test moves it, so no deadline falls
/// due by itself; each command is sent once the one before it is seen handled.
#[test]
fn each_command_at_rest_wakes_the_thread_once_and_never_the_stream() {
    let dir = scratch("commands");
    let path = dir.join("tone.wav");
    tone(&path, 5.0);
    let other = dir.join("other.wav");
    tone(&other, 5.0);
    let clock = Arc::new(AtomicI64::new(1_765_000_000_000));
    let r = rig_with_clock(Some(dir.join("data")), Some(clock.clone()));
    r.player.send(Command::PlayTracks {
        tracks: vec![track(&path, 5.0)],
        index: 0,
    });
    // The position is published on the test's clock: it moves while the music plays.
    let start = Instant::now();
    while !(r.player.state().playing && r.player.state().position_ms > 200) {
        clock.fetch_add(100, Ordering::SeqCst);
        assert!(start.elapsed() < Duration::from_secs(20), "never played");
        std::thread::sleep(Duration::from_millis(10));
    }
    r.player.send(Command::Pause);
    wait_for(&r.player, Duration::from_secs(20), "paused", |s| !s.playing);
    // The fade runs on the device's time; the quiet before the suspension and the pause's
    // settling in the history on the test's clock, moved past both at once.
    let start = Instant::now();
    while r.events.suspends.load(Ordering::SeqCst) == 0 {
        clock.fetch_add(5_000, Ordering::SeqCst);
        assert!(start.elapsed() < Duration::from_secs(20), "never suspended");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(r.events.suspends.load(Ordering::SeqCst), 1);
    // The suspension's tick, then at most one for the settling, both before this command is
    // read: from its wake on, the count is exact.
    r.player.send(Command::SetVolume(0.9));
    wait_for(&r.player, Duration::from_secs(20), "the marker", |s| {
        s.volume == 0.9
    });
    let resumes = r.events.resumes.load(Ordering::SeqCst);
    let base = r.player.iterations();

    let other_track = TrackDescriptor {
        title: Some("other".into()),
        duration_ms: Some(5_000),
        audio_uri: Some(other.to_string_lossy().into_owned()),
        ..TrackDescriptor::new(TrackId("id:other".into()))
    };
    type Check = Box<dyn Fn(&PlayerState) -> bool>;
    let commands: Vec<(Command, Check)> = vec![
        (Command::SetVolume(0.4), Box::new(|s| s.volume == 0.4)),
        (
            Command::SetRepeat(lj_playback::model::RepeatMode::All),
            Box::new(|s| s.repeat == lj_playback::model::RepeatMode::All),
        ),
        (
            Command::SetShuffle(true),
            Box::new(|s| s.shuffle_mode == lj_playback::model::ShuffleMode::On),
        ),
        (
            Command::SetShuffle(false),
            Box::new(|s| s.shuffle_mode == lj_playback::model::ShuffleMode::Off),
        ),
        (
            Command::SetCrossfadeSeconds(4),
            Box::new(|s| s.crossfade_seconds == 4),
        ),
        (
            Command::AddToQueue(vec![other_track.clone()]),
            Box::new(|s| s.queue.len() == 2),
        ),
        (
            Command::MoveQueueItem {
                from: QueueRow::now(1),
                to: 0,
            },
            Box::new(|s| s.queue_index == 1),
        ),
        (
            Command::RemoveQueueItem(QueueRow::now(0)),
            Box::new(|s| s.queue.len() == 1),
        ),
        (Command::SeekTo(3_000), Box::new(|s| s.position_ms == 3_000)),
        // Within half a second of the last on the clock: still published at once.
        (Command::SeekTo(2_000), Box::new(|s| s.position_ms == 2_000)),
        (
            Command::SetOutputLevel {
                millibels: -600,
                route: None,
            },
            Box::new(|s| s.equalizer.preamp == -600),
        ),
        (Command::SetVolume(0.6), Box::new(|s| s.volume == 0.6)),
    ];
    let count = commands.len() as u64;
    let commands_from = Instant::now();
    for (command, seen) in commands {
        let what = format!("{command:?}").chars().take(60).collect::<String>();
        r.player.send(command);
        wait_for(&r.player, Duration::from_secs(20), &what, |s| seen(s));
        assert_eq!(
            r.events.resumes.load(Ordering::SeqCst),
            resumes,
            "{what}: the stream was resumed"
        );
    }
    // A last command catches any wake between or after the others.
    r.player.send(Command::SetVolume(0.7));
    wait_for(&r.player, Duration::from_secs(20), "the last", |s| {
        s.volume == 0.7
    });
    // A changed setting waits a second for its save: the clock stands still, so a machine that
    // took longer than that over the commands looked at it once a second.
    let wakes = r.player.iterations() - base;
    let looks = commands_from.elapsed().as_secs();
    let opened = r.gate.1.load(Ordering::SeqCst);
    assert!(
        opened <= count,
        "{opened} files opened for {count} commands"
    );
    assert!(
        (count + 1..=count + 1 + opened + looks).contains(&wakes),
        "{wakes} wakes for {count} commands and one, {opened} files, {looks} s"
    );
    assert_eq!(r.events.resumes.load(Ordering::SeqCst), resumes);
    assert_eq!(r.events.suspends.load(Ordering::SeqCst), 1);
    assert!(!r.player.state().playing);

    // Play resumes it, once, and the music goes on from the seek.
    r.player.send(Command::Play);
    wait_for(&r.player, Duration::from_secs(20), "playing again", |s| {
        s.playing
    });
    assert_eq!(r.events.resumes.load(Ordering::SeqCst), resumes + 1);
    let start = Instant::now();
    while r.player.state().position_ms <= 2_100 {
        clock.fetch_add(100, Ordering::SeqCst);
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "not past the seek"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    drop(r);
    let _ = std::fs::remove_dir_all(&dir);
}
