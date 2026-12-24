// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Random listening: commands, blocks of sound and reads of the renderer's news in any order,
//! blocks sounding while a file opens too, and the file of the next song opened late, after others
//! asked for since, or not at all. Each round then settles and is played out, and what is
//! heard is held against what is shown. The seeds are fixed; the "device" is a loop here.

use std::sync::Mutex;

use super::*;
use crate::source::FnSource;

/// A frame is a millisecond: rounds are cheap.
const RATE: u32 = 1_000;
const SONGS: u64 = 9;

struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: u64) -> u64 {
        // xorshift64*
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 33) % sides
    }
}

type Device = Arc<Mutex<Option<SessionRenderer>>>;

/// The renderer runs on for `frames`; its last sample.
fn sound(device: &Device, frames: u64) -> f32 {
    let mut out = vec![0f32; frames as usize];
    if let Some(renderer) = device.lock().unwrap().as_mut() {
        renderer.render(&mut out);
    }
    out.last().copied().unwrap_or(0.0)
}

/// Song `n` sounds at the level `(n + 1) / 100` for `lengths[n]` frames (0: will not open).
struct Files {
    device: Device,
    lengths: Vec<u64>,
    dice: Dice,
    /// Being opened elsewhere, those no longer wanted too: they come back in any order.
    elsewhere: Vec<(u64, TrackDescriptor)>,
}

fn song(track: &TrackDescriptor) -> usize {
    track.id.0[1..].parse().unwrap()
}

fn level_of(n: usize) -> f32 {
    (n + 1) as f32 / 100.0
}

impl SourceOpener for Files {
    fn open(&mut self, track: &TrackDescriptor, start_ms: i64) -> lj_core::Result<OpenedSource> {
        // Now and then the disk is slow, and the music goes on meanwhile.
        if self.dice.roll(4) == 0 {
            let frames = 1 + self.dice.roll(120);
            sound(&self.device, frames);
        }
        let n = song(track);
        let length = self.lengths[n];
        if length == 0 {
            return Err(lj_core::Error::Decode("broken".into()));
        }
        let start = (start_ms as u64).min(length);
        Ok(OpenedSource {
            source: Box::new(FnSource::new(1, length - start, move |_, _| level_of(n))),
            pump: None,
            duration_ms: Some(length as i64),
            start_ms: start as i64,
            link: None,
        })
    }

    fn open_ahead(
        &mut self,
        request: u64,
        track: &TrackDescriptor,
        _after: Option<u64>,
    ) -> Option<lj_core::Result<OpenedSource>> {
        if self.dice.roll(3) == 0 {
            return Some(self.open(track, 0));
        }
        self.elsewhere.push((request, track.clone()));
        None
    }

    fn opened_ahead(&mut self) -> Option<(u64, lj_core::Result<OpenedSource>)> {
        if self.elsewhere.is_empty() || self.dice.roll(5) > 0 {
            return None;
        }
        let which = self.dice.roll(self.elsewhere.len() as u64) as usize;
        let (request, track) = self.elsewhere.swap_remove(which);
        Some((request, self.open(&track, 0)))
    }
}

struct Room {
    session: PlaybackSession<Files>,
    device: Device,
    dice: Dice,
    /// What was done, for a failure's message.
    log: Vec<String>,
}

fn row_of(n: u64) -> TrackDescriptor {
    TrackDescriptor::titled(&format!("s{n}"), "song")
}

impl Room {
    fn new(seed: u64) -> Room {
        let mut dice = Dice(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let lengths = (0..SONGS)
            .map(|_| match dice.roll(6) {
                0 => 0,
                1 => 20 + dice.roll(200),
                _ => 300 + dice.roll(3_000),
            })
            .collect();
        let device: Device = Default::default();
        let files = Files {
            device: device.clone(),
            lengths,
            dice: Dice(seed | 1),
            elsewhere: Vec::new(),
        };
        let config = SessionConfig {
            format: PcmFormat {
                sample_rate: RATE,
                channels: 1,
            },
            max_block_frames: 64,
            equalizer: false,
            ring_frames: 64,
        };
        let (session, renderer) = PlaybackSession::new(files, config);
        *device.lock().unwrap() = Some(renderer);
        Room {
            session,
            device,
            dice,
            log: Vec::new(),
        }
    }

    fn opens(&mut self, track: &TrackDescriptor) -> bool {
        self.session.opener_mut().lengths[song(track)] > 0
    }

    /// The playing row leaves the queue, as the player takes it out.
    fn remove(&mut self, row: usize) {
        let mut queue = self.session.queue().to_vec();
        let index = self.session.index();
        if queue.len() < 2 || index < 0 {
            return;
        }
        queue.remove(row);
        if row as i32 != index {
            let index = index - i32::from((row as i32) < index);
            self.session.edit_queue(queue, index);
            return;
        }
        let after = crate::queue_transitions::row_after_removing_current(
            queue.len() as i32,
            row as i32,
            self.session.repeat_mode() == RepeatMode::All,
        );
        let play = self.session.is_playing() && after.keeps_playing;
        self.session.edit_queue(queue, after.index);
        self.session.play_row(after.index as usize, None, play);
    }

    fn step(&mut self) {
        let what = self.dice.roll(24);
        let rows = self.session.queue().len() as u64;
        let any = self.dice.roll(rows.max(1)) as usize;
        self.log.push(format!("{what}/{any}"));
        let s = &mut self.session;
        match what {
            0..=5 => {
                let frames = 1 + self.dice.roll(90);
                sound(&self.device, frames);
            }
            6..=9 => s.poll(),
            10 => s.pause(),
            11 => s.resume(),
            12 => {
                s.skip_next();
            }
            13 => s.previous(),
            14 => s.play_at(any),
            15 | 16 => s.seek_to(self.dice.roll(3_500) as i64),
            17 => s.set_repeat_mode(match self.dice.roll(3) {
                0 => RepeatMode::One,
                1 => RepeatMode::All,
                _ => RepeatMode::Off,
            }),
            18 => s.set_crossfade_seconds(self.dice.roll(2) as i32),
            19 | 20 => self.remove(any),
            21 => {
                let mut queue = s.queue().to_vec();
                let index = s.index();
                let new = row_of(self.dice.roll(SONGS));
                // One row of a song at a time: what sounds names its row.
                if !queue.iter().any(|t| t.id == new.id) {
                    let at = index + 1 + self.dice.roll(rows - index as u64) as i32;
                    queue.insert(at as usize, new);
                    s.edit_queue(queue, index);
                }
            }
            22 => {
                let on = self.dice.roll(2) == 0;
                s.set_finishing_current_track(on);
            }
            _ => {
                if !s.is_playing() && !s.status().sounding() {
                    s.park();
                    s.seek_to(self.dice.roll(500) as i64);
                    s.skip_next();
                    s.unpark();
                }
            }
        }
    }

    /// Ten frames at a time, each followed by a read of the news: `ms` in all.
    fn settle(&mut self, ms: u64) {
        for _ in 0..ms / 10 {
            self.session.poll();
            sound(&self.device, 10);
        }
        self.session.poll();
    }

    /// The song heard now, `None` for silence.
    fn heard(&mut self) -> Option<usize> {
        let level = sound(&self.device, 1);
        self.session.poll();
        (level != 0.0).then(|| (level * 100.0).round() as usize - 1)
    }

    fn shown(&self) -> Option<usize> {
        let now = self.session.now_playing_without_queue();
        now.track.as_ref().map(song)
    }

    fn started(&self) -> Option<(usize, Option<StartCause>, i64)> {
        let start = self.session.ledger().current()?;
        let n = start.track_id.0[1..].parse().unwrap();
        Some((n, start.cause, start.sequence))
    }
}

fn round(seed: u64) {
    let mut room = Room::new(seed);
    let mut queue: Vec<TrackDescriptor> = (0..SONGS).map(row_of).collect();
    let keep = 2 + room.dice.roll(SONGS - 2) as usize;
    while queue.len() > keep {
        let row = room.dice.roll(queue.len() as u64) as usize;
        queue.remove(row);
    }
    let first = room.dice.roll(keep as u64) as usize;
    room.session.play(queue, first);
    for _ in 0..room.dice.roll(60) {
        room.step();
    }
    let context = |room: &Room| {
        let ids: Vec<usize> = room.session.queue().iter().map(song).collect();
        format!(
            "seed {seed}, queue {ids:?}, row {}, repeat {:?}, steps {:?}",
            room.session.index(),
            room.session.repeat_mode(),
            room.log
        )
    };

    // Whatever was done: the row shown is the row that sounds, and silence is shown as such.
    room.session.set_crossfade_seconds(0);
    room.settle(1_500);
    while room.session.opening.is_some() {
        room.settle(10);
    }
    let before = (room.shown(), room.session.index());
    let playing = room.session.is_playing();
    let heard = room.heard();
    // (A short song may have ended since, with the next one still to be opened.)
    let same = (room.shown(), room.session.index()) == before && room.session.opening.is_none();
    if same && room.session.is_playing() == playing {
        let expected = playing.then_some(room.shown()).flatten();
        assert_eq!(heard, expected, "heard, shown; {}", context(&room));
        if let Some(n) = heard {
            let began = room.started().map(|s| s.0);
            assert_eq!(began, Some(n), "the listen; {}", context(&room));
        }
    }
    // At a seam of songs shorter than a file takes to open, the two may differ for a moment.
    let agree = |room: &Room| room.session.status().sounding() == room.session.is_playing();
    let mut looks = 0;
    while !agree(&room) && looks < 5 {
        looks += i32::from(room.session.opening.is_none());
        sound(&room.device, 1);
        room.session.poll();
    }
    assert!(agree(&room), "sounding, playing; {}", context(&room));

    // A row picked, then the rest of the queue: each row once, each with its cause.
    room.session.set_repeat_mode(RepeatMode::Off);
    room.session.set_finishing_current_track(false);
    let rows = room.session.queue().to_vec();
    let good: Vec<usize> = (0..rows.len()).filter(|r| room.opens(&rows[*r])).collect();
    if good.is_empty() {
        return;
    }
    let from = room.dice.roll(good.len() as u64) as usize;
    let number = room.started().map_or(0, |s| s.2);
    room.session.play_at(good[from]);
    let mut starts: Vec<(usize, Option<StartCause>, i64)> = Vec::new();
    let mut songs: Vec<usize> = Vec::new();
    // Before the change lands its fade still holds the old song.
    let mut landed = false;
    let mut before = 0.0;
    for frame in 0..60_000 {
        // The news is read late, by a few frames or by many.
        let heard = {
            let level = sound(&room.device, 1);
            (level != 0.0).then_some(level * 100.0)
        };
        if frame % 7 == 0 || room.dice.roll(9) == 0 {
            room.session.poll();
        }
        if let Some(start) = room.started().filter(|s| s.2 > number) {
            landed = true;
            if starts.last() != Some(&start) {
                starts.push(start);
            }
        }
        // Past the fades: a level that stays.
        let level = heard.unwrap_or(0.0);
        if landed && level > 0.0 && level == before {
            let n = level.round() as usize - 1;
            if songs.last() != Some(&n) {
                songs.push(n);
            }
        }
        before = level;
        if !room.session.is_playing() {
            break;
        }
    }
    assert!(!room.session.is_playing(), "ends; {}", context(&room));
    let expected: Vec<usize> = good[from..].iter().map(|r| song(&rows[*r])).collect();
    let causes: Vec<_> = (expected.iter().enumerate())
        .map(|(i, n)| {
            let cause = match i {
                0 => StartCause::UserPick,
                _ => StartCause::AutoAdvance,
            };
            (*n, Some(cause), number + 1 + i as i64)
        })
        .collect();
    // A short song may have no level that stays (its own fade-in is longer), and may come and go
    // while one file is opened, between two looks at the ledger.
    let short = |n: &usize| room.session.opener.lengths[*n] < 400;
    let due = |c: &&(usize, _, _)| !short(&c.0) || starts.contains(c);
    let causes: Vec<_> = causes.iter().filter(due).copied().collect();
    assert_eq!(starts, causes, "the listens; {}", context(&room));
    songs.retain(|n| !short(n));
    let long: Vec<usize> = expected.into_iter().filter(|n| !short(n)).collect();
    assert_eq!(songs, long, "what was heard; {}", context(&room));
    assert_eq!(room.session.status().dropped_events(), 0);
}

#[test]
fn what_is_shown_is_what_sounds_whatever_is_done_and_when() {
    for seed in 1..=600 {
        round(seed);
    }
}
