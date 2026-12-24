// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The player's thread sleeps longer while a track plays along. The same listening is driven
//! twice, sample for sample and millisecond for millisecond on the test's clock: with a tick
//! every 20 ms, and with the ticks the player asks for. What sounds must be the same, and nothing
//! may be told later than a short tick allows.

mod common;

use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use common::*;
use lj_core::{Decoder, DecoderFactory, PcmFormat};
use lj_player::{Command, PlayerState, QueueRow, RepeatMode, SleepRequest, TrackDescriptor};

/// Ten milliseconds, the step the test moves by.
const BLOCK: usize = 480;
const SHORT_TICK_MS: i64 = 20;

/// The app's decoders, except that a file named "...long" or "...short" states three seconds
/// more or less than it holds.
struct Liars;

struct Liar(Box<dyn Decoder>, i64);

impl Decoder for Liar {
    fn format(&self) -> PcmFormat {
        self.0.format()
    }
    fn duration_ms(&self) -> Option<u64> {
        self.0
            .duration_ms()
            .map(|ms| (ms as i64 + self.1).max(1) as u64)
    }
    fn read(&mut self, out: &mut Vec<f32>) -> lj_core::Result<usize> {
        self.0.read(out)
    }
    fn seek(&mut self, position_ms: u64) -> lj_core::Result<u64> {
        self.0.seek(position_ms)
    }
}

impl DecoderFactory for Liars {
    fn open(&self, path: &Path) -> lj_core::Result<Box<dyn Decoder>> {
        let name = path.file_stem().unwrap().to_string_lossy().into_owned();
        let by = if name.ends_with("long") {
            3_000
        } else if name.ends_with("short") {
            -3_000
        } else {
            0
        };
        Ok(Box::new(Liar(lj_audio::AppDecoders.open(path)?, by)))
    }
}

/// A state told, when: what a listener sees change, the position left out.
type News = (i64, Option<String>, bool, i32);

/// The news, and when each state was told with its position (`i64::MAX` at rest).
type Told = (Vec<News>, Vec<(i64, i64)>);

struct Heard {
    out: Vec<f32>,
    news: Vec<News>,
    /// When each state was told and its position (`i64::MAX` at rest).
    positions: Vec<(i64, i64)>,
    ticks: usize,
    suspended_at: Vec<i64>,
    /// The listens the history got: the track, how it began and how far it went.
    listens: Vec<(String, String, i64)>,
}

/// Runs `script` (each command at its millisecond) for `total_ms`. `asked`: the ticks the player
/// asks for, as its thread does; else one every 20 ms. The device takes `period_ms` at a time.
fn listen(asked: bool, script: &[(i64, Command)], total_ms: i64, period_ms: i64) -> Heard {
    let format = PcmFormat {
        sample_rate: RATE,
        channels: 2,
    };
    let data = temp_dir("steady-data");
    let mut rig = Rig::with_factory(config(Some(data.clone())), format, Arc::new(Liars));
    let began = rig.clock.load(Ordering::SeqCst);
    let told: Arc<Mutex<Told>> = Arc::default();
    let (tell, clock) = (told.clone(), rig.clock.clone());
    rig.core.add_listener(Box::new(move |s: &PlayerState| {
        let now = clock.load(Ordering::SeqCst) - began;
        let mut told = tell.lock().unwrap();
        let title = s.track.as_ref().and_then(|t| t.title.clone());
        let news = (now, title, s.playing, s.queue_index);
        if told
            .0
            .last()
            .is_none_or(|l| (&l.1, l.2, l.3) != (&news.1, news.2, news.3))
        {
            told.0.push(news);
        }
        // At rest no next position is waited for.
        let position = if s.playing { s.position_ms } else { i64::MAX };
        told.1.push((now, position));
    }));
    let mut heard = Heard {
        out: Vec::new(),
        news: Vec::new(),
        positions: Vec::new(),
        ticks: 0,
        suspended_at: Vec::new(),
        listens: Vec::new(),
    };
    let mut script = script.iter().peekable();
    let mut next_tick = Some(0);
    let mut now = 0;
    while now < total_ms {
        while let Some((_, command)) = script.next_if(|(at, _)| *at <= now) {
            rig.core.handle(command.clone());
            next_tick = Some(now);
        }
        if next_tick.is_some_and(|at| at <= now) {
            rig.core.tick();
            heard.ticks += 1;
            let wait = match (asked, rig.core.idle()) {
                (false, _) => Some(SHORT_TICK_MS),
                (true, true) => rig.core.idle_wait_ms(),
                (true, false) => Some(rig.core.busy_wait_ms()),
            };
            next_tick = wait.map(|ms| now + ms);
        }
        if now % period_ms == 0 {
            let mut buf = vec![0f32; BLOCK * 2 * (period_ms / 10) as usize];
            if !rig.device.paused.load(Ordering::SeqCst) {
                if let Some(render) = rig.device.callback.lock().unwrap().as_mut() {
                    render(&mut buf);
                }
            }
            heard.out.extend_from_slice(&buf);
        }
        rig.clock.fetch_add(10, Ordering::SeqCst);
        now += 10;
        if rig.device.suspends.load(Ordering::SeqCst) as usize > heard.suspended_at.len() {
            heard.suspended_at.push(now);
        }
    }
    rig.core.handle(Command::Shutdown);
    let log = rig.core.history().unwrap().history().all_events().unwrap();
    for e in log.iter() {
        let (track, how) = (e.track_id.as_str().to_owned(), format!("{:?}", e.origin));
        heard.listens.push((track, how, e.played_ms));
    }
    let _ = std::fs::remove_dir_all(&data);
    let told = std::mem::take(&mut *told.lock().unwrap());
    (heard.news, heard.positions) = told;
    heard
}

/// Plays the script both ways and compares; the ticks of each.
fn same(what: &str, script: &[(i64, Command)], total_ms: i64) -> (usize, usize) {
    same_at(what, script, total_ms, 10)
}

fn same_at(what: &str, script: &[(i64, Command)], total_ms: i64, period_ms: i64) -> (usize, usize) {
    let short = listen(false, script, total_ms, period_ms);
    let asked = listen(true, script, total_ms, period_ms);
    let first = short.out.iter().zip(&asked.out).position(|(a, b)| a != b);
    assert_eq!(
        first.map(|i| i / 96),
        None,
        "{what}: other sound at this ms"
    );
    assert!(short.out.iter().any(|s| *s != 0.0), "{what}: silent");
    let plain = |news: &[News]| -> Vec<(Option<String>, bool, i32)> {
        news.iter().map(|n| (n.1.clone(), n.2, n.3)).collect()
    };
    assert_eq!(plain(&short.news), plain(&asked.news), "{what}");
    for (a, b) in short.news.iter().zip(&asked.news) {
        assert!(b.0 - a.0 <= SHORT_TICK_MS, "{what}: {b:?} after {a:?}");
    }
    assert_eq!(short.listens.len(), asked.listens.len(), "{what}: listens");
    // A place sought and left within the half second between two states is told or not.
    let sought = script
        .iter()
        .any(|(_, command)| matches!(command, Command::SeekTo(_)));
    for (a, b) in short.listens.iter().zip(&asked.listens) {
        assert_eq!((&a.0, &a.1), (&b.0, &b.1), "{what}: the history");
        let near = (a.2 - b.2).abs() <= 520;
        assert!(near || sought, "{what}: {b:?}, not {a:?}");
    }
    assert_eq!(short.suspended_at.len(), asked.suspended_at.len(), "{what}");
    for (a, b) in short.suspended_at.iter().zip(&asked.suspended_at) {
        assert!(b - a <= SHORT_TICK_MS, "{what}: suspended at {b}, not {a}");
    }
    let gap = |positions: &[(i64, i64)]| {
        let gaps = positions.windows(2).filter(|w| w[1].1 > w[0].1);
        gaps.map(|w| w[1].0 - w[0].0).max().unwrap_or(0)
    };
    let (a, b) = (gap(&short.positions), gap(&asked.positions));
    assert!(
        b <= a.max(500) + SHORT_TICK_MS,
        "{what}: no position for {b} ms ({a})"
    );
    println!("{what}: {} ticks, {} asked for", short.ticks, asked.ticks);
    (short.ticks, asked.ticks)
}

/// A file whose every frame is another value, so a lost, doubled or moved one shows.
fn song(dir: &Path, name: &str, seconds: f64, from: i32) -> TrackDescriptor {
    let path = dir.join(format!("{name}.wav"));
    let frames: Frames = (0..(seconds * f64::from(RATE)) as i32)
        .map(|i| {
            let v = ((i * 7 + from) % 20_000 - 10_000) as i16;
            [v, v / 2]
        })
        .collect();
    write_wav(&path, RATE, &frames);
    track(&path, name, (seconds * 1000.0) as i64)
}

#[test]
fn longer_sleeps_change_no_sound_and_delay_no_news() {
    let dir = temp_dir("steady");
    let play = |names: &[(&str, f64)]| Command::PlayTracks {
        tracks: names
            .iter()
            .enumerate()
            .map(|(i, (name, seconds))| song(&dir, name, *seconds, i as i32 * 3_000))
            .collect(),
        index: 0,
    };

    // A long track by itself: a few ticks a second, but for the last two seconds.
    let (short, asked) = same("one track", &[(0, play(&[("one", 30.0)]))], 29_000);
    assert!(short >= 1_400, "{short}");
    assert!(asked <= 28 * 5 + 2 * 50, "{asked}");

    let queue = play(&[("a", 9.0), ("b", 1.3), ("c", 0.05), ("d", 7.77), ("e", 5.0)]);
    same("gapless", &[(0, queue.clone())], 25_000);
    same(
        "crossfade",
        &[(0, Command::SetCrossfadeSeconds(3)), (0, queue.clone())],
        22_000,
    );
    let lies = play(&[("along", 8.0), ("bshort", 8.0), ("clong", 6.0), ("d", 6.0)]);
    same("lengths that lie", &[(0, lies.clone())], 30_000);
    same(
        "a crossfade by lengths that lie",
        &[(0, Command::SetCrossfadeSeconds(2)), (0, lies)],
        30_000,
    );
    same(
        "by hand",
        &[
            (0, queue.clone()),
            (3_130, Command::SeekTo(5_000)),
            (4_010, Command::Pause),
            (4_090, Command::Play),
            (5_000, Command::Pause),
            (7_000, Command::SeekTo(1_000)),
            (7_500, Command::Play),
            (9_110, Command::PlayAt(QueueRow::now(3))),
            (9_200, Command::Previous),
            (9_300, Command::PlayAt(QueueRow::now(3))),
            (11_000, Command::SetVolume(0.5)),
            (11_250, Command::SetCrossfadeSeconds(4)),
            (12_000, Command::SetRepeat(RepeatMode::One)),
            (30_000, Command::SetRepeat(RepeatMode::Off)),
            (31_000, Command::RemoveQueueItem(QueueRow::now(4))),
            (34_000, Command::Stop),
            (36_000, Command::Play),
        ],
        40_000,
    );
    same(
        "the end of the queue",
        &[(0, play(&[("f", 4.0), ("g", 4.0)]))],
        11_000,
    );
    same(
        "the sleep timer at the end of a track",
        &[
            (0, queue.clone()),
            (1_000, Command::SleepTimer(SleepRequest::EndOfTrack)),
        ],
        12_000,
    );
    let long = play(&[("h", 65.0)]);
    same(
        "the sleep timer's minute",
        &[
            (0, long),
            (1_230, Command::SleepTimer(SleepRequest::Minutes(1))),
        ],
        63_000,
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Random listening, with a device that takes little or much at a time. `LJ_STEADY_SEEDS` runs
/// more of it.
#[test]
fn random_listening_sounds_and_is_told_the_same() {
    let dir = temp_dir("steady-random");
    let songs: Vec<TrackDescriptor> = [
        ("r1", 7.0),
        ("r2", 0.4),
        ("r3long", 5.0),
        ("r4short", 6.0),
        ("r5", 3.3),
        ("r6", 12.0),
    ]
    .iter()
    .enumerate()
    .map(|(i, (name, seconds))| song(&dir, name, *seconds, i as i32 * 3_000))
    .collect();
    let seeds: u64 = std::env::var("LJ_STEADY_SEEDS")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(6);
    let (mut short, mut asked) = (0, 0);
    for seed in 1..=seeds {
        let mut state = seed;
        let mut dice = |n: u64| {
            state = state.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(11);
            (state >> 33) % n
        };
        let mut script = Vec::new();
        let mut at = 0;
        while at < 40_000 {
            let command = match dice(16) {
                _ if at == 0 => Command::PlayTracks {
                    tracks: (0..8).map(|_| songs[dice(6) as usize].clone()).collect(),
                    index: dice(8) as usize,
                },
                0 => Command::PlayAt(QueueRow::now(dice(8) as usize)),
                1 => Command::Next,
                2 => Command::Previous,
                3 | 4 if seed % 2 == 0 => Command::SeekTo(dice(9_000) as i64),
                5 | 6 => Command::Pause,
                3 | 4 | 7..=10 => Command::Play,
                11 => Command::SetCrossfadeSeconds(dice(4) as i32),
                12 => Command::SetRepeat(
                    [RepeatMode::Off, RepeatMode::All, RepeatMode::One][dice(3) as usize],
                ),
                13 => Command::RemoveQueueItem(QueueRow::now(dice(8) as usize)),
                14 => Command::AddToQueue(vec![songs[dice(6) as usize].clone()]),
                _ => Command::SleepTimer(SleepRequest::EndOfTrack),
            };
            script.push((at, command));
            let longest = [30, 600, 600][dice(3) as usize];
            at += 10 * dice(longest) as i64 + 10;
        }
        let period_ms = [10, 20, 50, 100][dice(4) as usize];
        let what = format!("seed {seed}, {period_ms} ms");
        let ticks = same_at(&what, &script, 42_000, period_ms);
        short += ticks.0;
        asked += ticks.1;
    }
    assert!(asked < short, "{asked} of {short}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Playing with no device to play on (unplugged, none left): the thread sleeps until the next
/// try to open one, and plays on once it is back.
#[test]
fn without_a_device_the_thread_sleeps_between_two_tries() {
    let dir = temp_dir("steady-no-device");
    let mut rig = Rig::new(config(None));
    rig.device.fail_open.store(true, Ordering::SeqCst);
    rig.send(Command::PlayTracks {
        tracks: vec![song(&dir, "k", 20.0, 0)],
        index: 0,
    });
    let mut ticks = 0;
    let mut wait = |rig: &mut Rig| {
        assert!(!rig.core.idle());
        let ms = rig.core.busy_wait_ms();
        rig.clock.fetch_add(ms, Ordering::SeqCst);
        rig.core.tick();
        ticks += 1;
        ms
    };
    let mut slept = 0;
    while slept < 20_000 {
        slept += wait(&mut rig);
    }
    assert!(ticks <= 11, "{ticks} wakes in 20 s");
    rig.device.fail_open.store(false, Ordering::SeqCst);
    rig.clock.fetch_add(2_000, Ordering::SeqCst);
    rig.core.tick();
    rig.run_ms(1_000);
    assert!(rig.core.publish_now().playing);
    assert!(rig.core.state().position_ms > 900);
    let _ = std::fs::remove_dir_all(&dir);
}
