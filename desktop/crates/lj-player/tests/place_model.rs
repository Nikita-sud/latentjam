// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Random listening with a kill at every moment: after each command and each tick, and between
//! the two files' writes in either order, a start on what the disk holds must find the queue and
//! the row that were there, at most ten seconds (and a state's age) back, and exactly the place
//! when nothing plays. `LJ_PLACE_SEEDS` runs more of them.

mod common;

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use common::*;
use lj_core::PcmFormat;
use lj_player::persist::{self, SavedPlayback, FILE_NAME, PLACE_FILE_NAME};
use lj_player::{Command, QueueRow, RepeatMode, ShuffleMode, TrackDescriptor};

/// The device and the files run at this rate: hours of listening cost little.
const SLOW: u32 = 8_000;
/// What a kill may cost while playing: the ten seconds, and the half second between two states.
const LOST_MS: i64 = 10_500;
/// A changed setting is on the disk after this long.
const SETTING_MS: i64 = 1_300;

/// SplitMix64.
struct Dice(u64);

impl Dice {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

/// What the listener has before them, or finds at a start.
#[derive(Clone, Debug, PartialEq)]
struct Seen {
    titles: Vec<String>,
    row: i32,
    position_ms: i64,
    playing: bool,
    volume: f32,
    repeat: RepeatMode,
}

fn seen(rig: &Rig) -> Seen {
    let s = rig.core.state();
    Seen {
        titles: s.queue.iter().filter_map(|t| t.title.clone()).collect(),
        row: s.queue_index,
        position_ms: s.position_ms,
        playing: s.playing,
        volume: s.volume,
        repeat: s.repeat,
    }
}

type Files = [Option<Vec<u8>>; 2];

fn files(data: &Path) -> Files {
    [FILE_NAME, PLACE_FILE_NAME].map(|name| std::fs::read(data.join(name)).ok())
}

fn slow_rig(data: &Path) -> Rig {
    let format = PcmFormat {
        sample_rate: SLOW,
        channels: 2,
    };
    Rig::with_format(config(Some(data.to_path_buf())), format)
}

struct World {
    seed: u64,
    dice: Dice,
    data: PathBuf,
    copy: PathBuf,
    songs: Vec<(TrackDescriptor, i64)>,
    rig: Rig,
    /// The state before the last step, the files after it and what a start finds on them.
    before: Seen,
    files: Files,
    found: Seen,
    /// When a setting last changed.
    set_at: i64,
    /// Heard since the state told another place.
    untold_ms: i64,
    told: Vec<String>,
    cuts: usize,
}

impl World {
    fn new(seed: u64) -> World {
        let dir = temp_dir(&format!("place-model-{seed}"));
        let songs = [3.0, 14.0, 31.0, 47.0, 75.0]
            .iter()
            .enumerate()
            .map(|(i, &seconds)| {
                let name = format!("s{i}");
                let path = dir.join(format!("{name}.wav"));
                write_wav(&path, SLOW, &level(3_000, seconds, SLOW));
                let ms = (seconds * 1000.0) as i64;
                (track(&path, &name, ms), ms)
            })
            .collect();
        let data = dir.join("data");
        std::fs::create_dir_all(&data).unwrap();
        let rig = slow_rig(&data);
        let before = seen(&rig);
        World {
            seed,
            dice: Dice(seed),
            copy: dir.join("copy"),
            files: files(&data),
            data,
            songs,
            rig,
            found: before.clone(),
            before,
            set_at: 0,
            untold_ms: 0,
            told: Vec::new(),
            cuts: 0,
        }
    }

    fn now(&self) -> i64 {
        self.rig.clock.load(Ordering::SeqCst)
    }

    /// What a start finds on `files`.
    fn start(&mut self, files: &Files) -> Seen {
        std::fs::create_dir_all(&self.copy).unwrap();
        for (name, bytes) in [FILE_NAME, PLACE_FILE_NAME].iter().zip(files) {
            let path = self.copy.join(name);
            let _ = std::fs::remove_file(&path);
            if let Some(bytes) = bytes {
                std::fs::write(path, bytes).unwrap();
            }
        }
        self.cuts += 1;
        // Killed: this one writes nothing as it goes, nothing having changed.
        seen(&slow_rig(&self.copy))
    }

    /// Whether a start that finds `found` comes back to `live`.
    fn comes_back(&self, found: &Seen, live: &Seen) -> bool {
        if found.titles != live.titles {
            return false;
        }
        if live.titles.is_empty() {
            return true;
        }
        let back = live.position_ms - found.position_ms;
        let near = if live.playing {
            (0..=LOST_MS).contains(&back)
        } else {
            back == 0
        };
        // The last row played out starts over.
        let ms = |title: &String| {
            let song = self
                .songs
                .iter()
                .find(|s| s.0.title.as_ref() == Some(title));
            song.map_or(0, |s| s.1)
        };
        let over = live.row + 1 == live.titles.len() as i32
            && found.position_ms == 0
            && live.position_ms >= ms(&live.titles[live.row.max(0) as usize]) - 2_000;
        found.row == live.row && (near || over)
    }

    /// Killed now, and between the writes of the step just made.
    fn check(&mut self) {
        let live = seen(&self.rig);
        let now = files(&self.data);
        if now != self.files {
            let old = std::mem::replace(&mut self.files, now.clone());
            if now[0] != old[0] && now[1] != old[1] {
                for cut in [
                    [now[0].clone(), old[1].clone()],
                    [old[0].clone(), now[1].clone()],
                ] {
                    let found = self.start(&cut);
                    assert!(
                        self.comes_back(&found, &live) || self.comes_back(&found, &self.before),
                        "{}: cut between the writes: {found:?}\nis neither {live:?}\nnor {:?}",
                        self.story(),
                        self.before
                    );
                }
            }
            self.found = self.start(&now);
        }
        assert!(
            self.comes_back(&self.found, &live),
            "{}: a start finds {:?}\nnot {live:?}",
            self.story(),
            self.found
        );
        if self.now() - self.set_at > SETTING_MS {
            assert_eq!(
                (self.found.volume, self.found.repeat),
                (live.volume, live.repeat),
                "{}: settings",
                self.story()
            );
        }
        if !live.playing || live != self.before {
            self.untold_ms = 0;
        }
        self.before = live;
    }

    fn story(&self) -> String {
        format!("seed {}: {}", self.seed, self.told.join(", "))
    }

    fn send(&mut self, command: Command) {
        let mut told = format!("{command:?}");
        if told.len() > 60 {
            told.truncate(told.find([' ', '{', '(']).unwrap_or(20));
        }
        self.told.push(told);
        self.rig.core.handle(command);
        self.check();
        self.rig.core.tick();
        self.check();
    }

    /// Time passes as the player's thread lets it: it sleeps as long as the player asks.
    fn run(&mut self, ms: i64) {
        self.told.push(format!("{ms} ms"));
        let mut left = ms;
        while left > 0 {
            let wait = if self.rig.core.idle() {
                self.rig.core.idle_wait_ms().unwrap_or(left)
            } else {
                self.rig.core.busy_wait_ms()
            };
            let wait = wait.clamp(1, left);
            let mut sounding = wait;
            while sounding > 0 && !self.rig.device.paused.load(Ordering::SeqCst) {
                let part = sounding.min(10);
                let mut buf = vec![0f32; (part * i64::from(SLOW) / 1000) as usize * 2];
                if let Some(render) = self.rig.device.callback.lock().unwrap().as_mut() {
                    render(&mut buf);
                }
                sounding -= part;
            }
            self.rig.clock.fetch_add(wait, Ordering::SeqCst);
            left -= wait;
            self.rig.core.tick();
            self.untold_ms += wait;
            self.check();
            assert!(
                self.untold_ms <= 1_500,
                "{}: stands still {:?} {:?}",
                self.story(),
                self.before,
                self.rig.core.state().repeat
            );
        }
    }

    /// The player started again on what is on the disk.
    fn restart(&mut self) {
        let clock = self.now();
        // Killed: the old one gets to do nothing more, not even what its drop saves.
        std::mem::forget(std::mem::replace(&mut self.rig, slow_rig(&self.data)));
        self.rig.clock.store(clock, Ordering::SeqCst);
        let again = seen(&self.rig);
        assert_eq!(again, self.found, "{}: started again", self.story());
        self.before = again;
        // A play that ended with its program has no setting waiting.
        self.set_at = i64::MIN / 2;
        self.check();
    }

    fn some_songs(&mut self) -> Vec<TrackDescriptor> {
        // The same song may come twice, and next to itself.
        (0..1 + self.dice.below(6)).map(|_| self.a_song()).collect()
    }

    fn a_song(&mut self) -> TrackDescriptor {
        let i = self.dice.below(self.songs.len());
        self.songs[i].0.clone()
    }

    fn step(&mut self) {
        let rows = self.before.titles.len();
        match self.dice.below(27) {
            0 | 1 => {
                let tracks = self.some_songs();
                let index = self.dice.below(tracks.len());
                self.send(Command::PlayTracks { tracks, index });
            }
            2 => {
                let row = self.dice.below(rows);
                self.send(Command::PlayAt(QueueRow::now(row)));
            }
            3 => self.send(Command::Next),
            4 => self.send(Command::Previous),
            5 | 6 => {
                let ms = self.dice.below(80_000) as i64;
                self.send(Command::SeekTo(ms));
            }
            7 | 8 => self.send(Command::Pause),
            9..=11 => self.send(Command::Play),
            12 if self.dice.below(3) == 0 => self.send(Command::Stop),
            13 => {
                self.set_at = self.now();
                self.send(Command::CycleRepeat);
            }
            14 => {
                self.set_at = self.now();
                let volume = self.dice.below(101) as f32 / 100.0;
                self.send(Command::SetVolume(volume));
            }
            15 => {
                self.set_at = self.now();
                let seconds = self.dice.below(4) as i32;
                self.send(Command::SetCrossfadeSeconds(seconds));
            }
            16 => {
                self.set_at = self.now();
                let on = self.before.repeat != RepeatMode::Off;
                let mode = [ShuffleMode::Off, ShuffleMode::On][usize::from(on)];
                self.send(Command::SetShuffleMode(mode));
            }
            17 => {
                let (from, to) = (self.dice.below(rows), self.dice.below(rows));
                self.send(Command::MoveQueueItem {
                    from: QueueRow::now(from),
                    to,
                });
            }
            18 | 19 => {
                // Half the time the row that plays.
                let row = match self.dice.below(2) {
                    0 => self.before.row.max(0) as usize,
                    _ => self.dice.below(rows),
                };
                self.send(Command::RemoveQueueItem(QueueRow::now(row)));
            }
            20 => {
                let song = self.a_song();
                self.send(Command::RemoveTracks([song.id].into()));
            }
            21 => {
                let song = self.a_song();
                self.send(Command::PlayNext(vec![song]));
            }
            22 => {
                let song = self.a_song();
                self.send(Command::AddToQueue(vec![song]));
            }
            23 => {
                self.told.push("quit".into());
                self.rig.core.publish_now();
                let live = seen(&self.rig);
                self.before = live.clone();
                self.rig.core.handle(Command::Shutdown);
                self.files = files(&self.data);
                let both = self.files.clone();
                // An older version knows only the big file.
                for on_disk in [[both[0].clone(), None], both] {
                    self.found = self.start(&on_disk);
                    let live = Seen {
                        playing: false,
                        ..live.clone()
                    };
                    assert!(
                        self.comes_back(&self.found, &live),
                        "{}: {:?}\nnot {live:?}",
                        self.story(),
                        self.found
                    );
                }
                self.restart();
            }
            24 => {
                self.told.push("killed".into());
                self.restart();
            }
            25 => self.an_older_version_runs(),
            _ => self.outside_trouble(),
        }
        let ms = match self.dice.below(4) {
            0 => 0,
            1 => self.dice.below(1_000),
            2 => self.dice.below(6_000),
            _ => self.dice.below(40_000),
        };
        self.run(ms as i64);
    }

    /// Killed; a version from before the place file listens on elsewhere, and this one is back.
    fn an_older_version_runs(&mut self) {
        let Some(whole) = &self.files[0] else { return };
        self.told.push("an older version".into());
        let mut saved: SavedPlayback = serde_json::from_slice(whole).unwrap();
        if saved.queue.is_empty() {
            return;
        }
        saved.stamp = String::new();
        saved.index = self.dice.below(saved.queue.len()) as i32;
        saved.position_ms = 1_234;
        persist::save(&self.data.join(FILE_NAME), &saved).unwrap();
        self.files = files(&self.data);
        self.found = self.start(&self.files.clone());
        assert_eq!(
            (self.found.row, self.found.position_ms),
            (saved.index, 1_234),
            "{}",
            self.story()
        );
        self.restart();
    }

    /// The clock is set to another time, or the disk takes no writes for a while.
    fn outside_trouble(&mut self) {
        let clock = self.dice.below(2) == 0 || cfg!(not(unix));
        if clock {
            let by = [-3_600_000, -700, 3_600_000][self.dice.below(3)];
            self.told.push(format!("the clock {by} ms"));
            self.rig.clock.fetch_add(by, Ordering::SeqCst);
            self.set_at = self.now();
        }
        #[cfg(unix)]
        if !clock {
            use std::os::unix::fs::PermissionsExt;
            let mode = |m| {
                std::fs::set_permissions(&self.data, std::fs::Permissions::from_mode(m)).unwrap()
            };
            mode(0o555);
            let ms = self.dice.below(15_000) as i64;
            self.told.push(format!("no writes for {ms} ms"));
            let song = self.a_song();
            self.rig.core.handle(Command::AddToQueue(vec![song]));
            for _ in 0..ms / 250 {
                self.rig.block = SLOW as usize / 4;
                self.rig.render_block();
            }
            let mode = |m| {
                std::fs::set_permissions(&self.data, std::fs::Permissions::from_mode(m)).unwrap()
            };
            mode(0o755);
            // What the listener does at rest is there at once, whatever failed before.
            self.told.push("pause, seek".into());
            self.rig.core.handle(Command::Pause);
            self.rig.core.handle(Command::SeekTo(2_345));
            self.files = files(&self.data);
            self.found = self.start(&self.files.clone());
            self.set_at = self.now();
            self.check();
        }
    }
}

#[test]
fn a_kill_at_any_moment_comes_back_to_the_song_and_the_place() {
    let seeds: u64 = std::env::var("LJ_PLACE_SEEDS")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(8);
    let mut cuts = 0;
    for seed in 1..=seeds {
        let mut world = World::new(seed);
        for _ in 0..60 {
            world.step();
        }
        cuts += world.cuts;
        let _ = std::fs::remove_dir_all(world.data.parent().unwrap());
    }
    println!("{cuts} starts");
    assert!(cuts as u64 >= seeds * 30, "{cuts}");
}
