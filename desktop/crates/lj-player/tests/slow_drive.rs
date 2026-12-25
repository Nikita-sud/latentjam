// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The file of the next song lies on a drive that takes its time (a disk that spins up, a share
//! that no longer answers): the song that plays goes on, and commands are taken. No sound device
//! is opened, and nothing here waits for a length of time.

mod common;

use std::path::Path;
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use common::*;
use lj_core::{Decoder, DecoderFactory, PcmFormat, Result};
use lj_player::{Command, QueueRow, RepeatMode, TrackDescriptor};

/// Long enough on any machine; only a failing test waits so long.
const LONG: Duration = Duration::from_secs(60);

/// A drive whose files named "slow..." open once it is awake.
#[derive(Clone, Default)]
struct Drive(Arc<(Mutex<State>, Condvar)>);

#[derive(Default)]
struct State {
    awake: bool,
    /// The threads that wait for it now, and the most that ever did at once.
    waiting: usize,
    most: usize,
    /// The test's own thread, which drives the player, had to wait.
    held_the_player: bool,
}

impl Drive {
    fn wake(&self) {
        self.0 .0.lock().unwrap().awake = true;
        self.0 .1.notify_all();
    }

    /// Returns once a thread waits for the drive: the player's time here runs faster than a new
    /// thread may start.
    fn asked(&self) {
        let state = self.0 .0.lock().unwrap();
        let late = |s: &mut State| s.waiting == 0;
        let (_state, out) = self.0 .1.wait_timeout_while(state, LONG, late).unwrap();
        assert!(!out.timed_out(), "no file was asked for");
    }

    fn look<T>(&self, look: impl Fn(&State) -> T) -> T {
        look(&self.0 .0.lock().unwrap())
    }
}

struct Files {
    drive: Drive,
    player: std::thread::ThreadId,
}

impl DecoderFactory for Files {
    fn open(&self, path: &Path) -> Result<Box<dyn Decoder>> {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if name.starts_with("slow") {
            let (state, turn) = &*self.drive.0;
            let mut state = state.lock().unwrap();
            if !state.awake && std::thread::current().id() == self.player {
                state.held_the_player = true;
            } else {
                state.waiting += 1;
                state.most = state.most.max(state.waiting);
                turn.notify_all();
                while !state.awake {
                    state = turn.wait(state).unwrap();
                }
                state.waiting -= 1;
            }
        }
        lj_audio::AppDecoders.open(path)
    }
}

/// A player told of news as its own thread is, by a wake.
fn rig(drive: &Drive) -> (Rig, Receiver<()>) {
    let format = PcmFormat {
        sample_rate: RATE,
        channels: 2,
    };
    let files = Files {
        drive: drive.clone(),
        player: std::thread::current().id(),
    };
    let mut rig = Rig::with_factory(config(None), format, Arc::new(files));
    let (tell, news) = channel();
    rig.core.set_wake(Arc::new(move || {
        let _ = tell.send(());
    }));
    (rig, news)
}

fn song(dir: &Path, name: &str, value: i16, seconds: f64) -> TrackDescriptor {
    let path = dir.join(format!("{name}.wav"));
    write_wav(&path, RATE, &level(value, seconds, RATE));
    track(&path, name, (seconds * 1000.0) as i64)
}

/// `out` (left) sounds from the end of its opening fade on.
fn no_gap(out: &[f32]) -> bool {
    let first = out.iter().position(|s| *s > 0.09).unwrap_or(out.len());
    out.len() > first && out[first..].iter().step_by(2).all(|s| *s > 0.09)
}

#[test]
fn the_song_plays_on_while_the_file_of_the_next_one_opens() {
    let dir = temp_dir("slow-next");
    for crossfade in [0, 1] {
        let drive = Drive::default();
        let (mut rig, news) = rig(&drive);
        rig.send(Command::SetCrossfadeSeconds(crossfade));
        rig.send(Command::PlayTracks {
            tracks: vec![song(&dir, "a", 3277, 8.0), song(&dir, "slow b", 6554, 8.0)],
            index: 0,
        });
        // More than is ever kept ahead.
        rig.run_ms(5_000);
        assert!(!drive.look(|s| s.held_the_player), "the player waited");
        assert!(no_gap(&rig.out), "the song stopped");
        drive.wake();
        news.recv_timeout(LONG).expect("the file is open");
        rig.run_ms(5_000);
        assert!(no_gap(&rig.out), "a gap at the seam");
        assert_eq!(rig.core.publish_now().queue_index, 1);
        // (Between them, the overlap has levels of its own.)
        let levels = level_sequence(&rig.out, 480, 5);
        assert_eq!((levels.first(), levels.last()), (Some(&0.1), Some(&0.2)));
        assert!(crossfade > 0 || levels.len() == 2, "{levels:?}");
    }
}

/// The two halves of one waveform, joined through the resampler: opened in time by another
/// thread, they sound as the one file does.
#[test]
fn a_join_opened_elsewhere_is_as_exact() {
    let dir = temp_dir("slow-join");
    let sine = |i: usize| {
        let t = i as f64 / 44_100.0;
        let v = (t * 2.0 * std::f64::consts::PI * 997.0).sin() * 0.6;
        [(v * 32_767.0) as i16; 2]
    };
    let (split, total) = (5 * 44_100 + 17, 8 * 44_100);
    let all: Frames = (0..total).map(sine).collect();
    let file = |name: &str, frames: &[[i16; 2]]| {
        let path = dir.join(name);
        write_flac(&path, 44_100, frames);
        track(&path, name, (frames.len() * 1000 / 44_100) as i64)
    };
    let whole = file("whole.flac", &all);
    let parts = [
        file("a.flac", &all[..split]),
        file("slow b.flac", &all[split..]),
    ];
    let play = |tracks: Vec<TrackDescriptor>| {
        let drive = Drive::default();
        let (mut rig, news) = rig(&drive);
        let two = tracks.len() > 1;
        rig.send(Command::PlayTracks { tracks, index: 0 });
        rig.run_ms(1_000);
        if two {
            drive.wake();
            news.recv_timeout(LONG).expect("the file is open");
        }
        rig.run_ms(7_500);
        rig.out
    };
    let whole = play(vec![whole]);
    let parts = play(parts.to_vec());
    let seam = split * 48_000 / 44_100;
    let window = (seam - 20_000) * 2..(seam + 20_000) * 2;
    assert!(whole[window.clone()].iter().any(|v| v.abs() > 0.3));
    assert!(parts[window.clone()] == whole[window], "the seam differs");
}

/// The song ends before the next one is open: silence, shown as playing, and it follows as soon
/// as it can; paused meanwhile, it waits for Play.
#[test]
fn a_song_that_opens_after_the_one_before_it_ended_follows_it() {
    let dir = temp_dir("slow-late");
    for paused in [false, true] {
        let drive = Drive::default();
        let (mut rig, news) = rig(&drive);
        rig.send(Command::PlayTracks {
            tracks: vec![song(&dir, "a", 3277, 1.0), song(&dir, "slow b", 6554, 5.0)],
            index: 0,
        });
        rig.run_ms(3_000);
        assert!(!drive.look(|s| s.held_the_player), "the player waited");
        let s = rig.core.publish_now();
        assert_eq!((s.playing, s.queue_index), (true, 0));
        if paused {
            rig.send(Command::Pause);
            rig.run_ms(1_500);
            assert!(rig.core.idle(), "at rest");
        }
        drive.wake();
        news.recv_timeout(LONG).expect("the file is open");
        rig.core.tick();
        if paused {
            assert!(rig.run_ms(1_000).iter().all(|s| *s == 0.0));
            rig.send(Command::Play);
        }
        let heard = rig.run_ms(1_000);
        assert_eq!(level_sequence(&heard, 480, 5), [0.2], "paused {paused}");
        assert_eq!(rig.core.publish_now().queue_index, 1);
    }
}

/// A share that never answers: every command is taken, one file at a time is asked of it, and
/// the player can be closed.
#[test]
fn a_drive_that_never_answers_holds_nothing_up() {
    let dir = temp_dir("slow-never");
    let drive = Drive::default();
    let (mut rig, _news) = rig(&drive);
    rig.send(Command::PlayTracks {
        tracks: vec![
            song(&dir, "a", 3277, 60.0),
            song(&dir, "slow b", 6554, 5.0),
            song(&dir, "slow c", 6554, 5.0),
            song(&dir, "d", 9830, 60.0),
        ],
        index: 0,
    });
    rig.run_ms(500);
    drive.asked();
    rig.send(Command::RemoveQueueItem(QueueRow::now(1)));
    rig.send(Command::MoveQueueItem {
        from: QueueRow::now(1),
        to: 2,
    });
    rig.send(Command::MoveQueueItem {
        from: QueueRow::now(2),
        to: 1,
    });
    rig.send(Command::SeekTo(3_000));
    let heard = rig.run_ms(3_000);
    assert_eq!(level_sequence(&heard, 480, 20), [0.1]);
    rig.send(Command::PlayAt(QueueRow::now(2)));
    let heard = rig.run_ms(3_000);
    assert_eq!(level_sequence(&heard, 480, 20), [0.3]);
    rig.send(Command::Shutdown);
    assert!(!drive.look(|s| s.held_the_player), "the player waited");
    assert_eq!(drive.look(|s| s.most), 1, "files asked for at once");
    drive.wake();
}

/// It is given up in the end: the song after it is opened in its place, in time, and the listener
/// is told. One that nobody wants any more holds the next one up for less.
#[test]
fn a_file_that_never_opens_is_passed_over() {
    let dir = temp_dir("slow-given-up");
    let drive = Drive::default();
    let (mut rig, news) = rig(&drive);
    let a = song(&dir, "a", 3277, 75.0);
    let c = song(&dir, "c", 9830, 30.0);
    rig.send(Command::PlayTracks {
        tracks: vec![a, song(&dir, "slow b", 6554, 5.0), c.clone()],
        index: 0,
    });
    rig.run_ms(50_000);
    assert_eq!(rig.core.publish_now().last_error, None);
    rig.run_ms(12_000);
    news.recv_timeout(LONG).expect("c is open");
    // What the wake does: the time above may have run out before c was open.
    rig.core.tick();
    let s = rig.core.publish_now();
    assert_eq!(s.failed_songs, 1);
    assert!(s.last_error.as_ref().unwrap().starts_with("slow b: "));
    let heard = rig.run_ms(15_000);
    assert_eq!(level_sequence(&heard, 480, 20), [0.1, 0.3]);
    assert!(no_gap(&rig.out), "a gap");
    assert_eq!(rig.core.publish_now().queue_index, 2);

    // Asked for, then no longer.
    rig.send(Command::PlayTracks {
        tracks: vec![c.clone(), song(&dir, "slow d", 6554, 5.0), c],
        index: 0,
    });
    rig.run_ms(500);
    rig.send(Command::RemoveQueueItem(QueueRow::now(1)));
    rig.run_ms(12_000);
    news.recv_timeout(LONG).expect("c is open");
    assert!(!drive.look(|s| s.held_the_player), "the player waited");
    drive.wake();
}

/// Under repeat all a file that never opens is waited for once: every later round passes it by.
#[test]
fn a_repeated_queue_waits_once_for_a_file_that_never_opens() {
    let dir = temp_dir("slow-rounds");
    let drive = Drive::default();
    let (mut rig, news) = rig(&drive);
    rig.send(Command::SetRepeat(RepeatMode::All));
    rig.send(Command::PlayTracks {
        tracks: vec![
            song(&dir, "a", 3277, 75.0),
            song(&dir, "slow b", 6554, 5.0),
            song(&dir, "c", 9830, 75.0),
        ],
        index: 0,
    });
    // Each song is there well before the one before it is over.
    for n in 0..5 {
        rig.run_ms(if n == 0 { 62_000 } else { 75_000 });
        news.recv_timeout(LONG).expect("the next song is open");
        while news.try_recv().is_ok() {}
        rig.core.tick();
    }
    assert!(no_gap(&rig.out), "a gap");
    assert_eq!(drive.look(|s| s.most), 1, "threads that wait for it");
    drive.wake();
}

/// After one file has been given up, another that does not open keeps the player silent for some
/// seconds only.
#[test]
fn a_second_file_that_never_opens_does_not_keep_it_silent_for_long() {
    let dir = temp_dir("slow-second");
    let drive = Drive::default();
    let (mut rig, news) = rig(&drive);
    rig.send(Command::PlayTracks {
        tracks: vec![
            song(&dir, "a", 3277, 62.0),
            song(&dir, "slow b", 6554, 5.0),
            song(&dir, "slow c", 6554, 5.0),
            song(&dir, "d", 9830, 30.0),
        ],
        index: 0,
    });
    rig.run_ms(74_000);
    news.recv_timeout(LONG).expect("d is open");
    rig.core.tick();
    let heard = rig.run_ms(2_000);
    assert_eq!(level_sequence(&heard, 480, 20), [0.3]);
    drive.wake();
}
