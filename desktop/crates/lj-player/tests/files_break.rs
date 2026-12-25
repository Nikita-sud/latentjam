// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Files that stop being readable while they play (a drive pulled out, a damaged file) with
//! nothing left to play after them: the player stops where the trouble began, says so, and goes on
//! from there later. No sound device is opened.

mod common;

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc};

use common::*;
use lj_core::{Decoder, DecoderFactory, Error, PcmFormat};
use lj_history::types::ListenEvent;
use lj_player::{
    Command, PlayerState, QueueRow, RepeatMode, ShuffleMode, SleepRequest, SleepTimerState,
    SmartAnswer, SmartPlanner, SmartRequest, TrackDescriptor,
};

/// A drive's plug, and how many files were opened while it was in.
#[derive(Default)]
struct Plug {
    away: AtomicBool,
    opened: AtomicUsize,
}

impl Plug {
    fn load(&self, order: Ordering) -> bool {
        self.away.load(order)
    }
    fn store(&self, away: bool, order: Ordering) {
        self.away.store(away, order);
    }
}

/// Files whose name holds "drive" are on a drive that may be away: none opens then, and what is
/// open cannot be read on.
struct Drive(Arc<Plug>);

struct OnDrive {
    inner: Box<dyn Decoder>,
    away: Arc<Plug>,
}

fn unplugged() -> Error {
    Error::Io(std::io::ErrorKind::NotFound.into())
}

impl Decoder for OnDrive {
    fn format(&self) -> PcmFormat {
        self.inner.format()
    }
    fn duration_ms(&self) -> Option<u64> {
        self.inner.duration_ms()
    }
    fn channel_layout(&self) -> lj_core::ChannelLayout {
        self.inner.channel_layout()
    }
    fn read(&mut self, out: &mut Vec<f32>) -> lj_core::Result<usize> {
        if self.away.load(Ordering::SeqCst) {
            return Err(unplugged());
        }
        self.inner.read(out)
    }
    fn seek(&mut self, ms: u64) -> lj_core::Result<u64> {
        if self.away.load(Ordering::SeqCst) {
            return Err(unplugged());
        }
        self.inner.seek(ms)
    }
}

impl DecoderFactory for Drive {
    fn open(&self, path: &Path) -> lj_core::Result<Box<dyn Decoder>> {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        if !name.contains("drive") {
            return lj_audio::AppDecoders.open(path);
        }
        if self.0.load(Ordering::SeqCst) {
            return Err(unplugged());
        }
        let inner = lj_audio::AppDecoders.open(path)?;
        self.0.opened.fetch_add(1, Ordering::SeqCst);
        Ok(Box::new(OnDrive {
            inner,
            away: self.0.clone(),
        }))
    }
}

const FORMAT: PcmFormat = PcmFormat {
    sample_rate: RATE,
    channels: 2,
};

fn songs(dir: &Path, names: &[&str]) -> Vec<TrackDescriptor> {
    names
        .iter()
        .map(|name| {
            let path = dir.join(format!("{name}.wav"));
            write_wav(&path, RATE, &level(3277, 10.0, RATE));
            track(&path, name, 10_000)
        })
        .collect()
}

fn on_drive(data: &Path, away: &Arc<Plug>) -> Rig {
    let factory = Arc::new(Drive(away.clone()));
    Rig::with_factory(config(Some(data.to_path_buf())), FORMAT, factory)
}

fn state(rig: &mut Rig) -> PlayerState {
    rig.core.publish_now().clone()
}

fn listens(rig: &Rig) -> Vec<Arc<ListenEvent>> {
    rig.core.history().unwrap().history().all_events().unwrap()
}

const ALBUM: [&str; 5] = ["drive1", "drive2", "drive3", "drive4", "drive5"];

/// Plays the album for three seconds and pulls the drive out.
fn pulled_out(rig: &mut Rig, away: &Plug, tracks: Vec<TrackDescriptor>) {
    let next = tracks.get(1).is_some_and(|t| t.id.0.contains("drive"));
    rig.send(Command::PlayTracks { tracks, index: 0 });
    rig.run_ms(2_700);
    // The next song is opened on a thread of its own, which a busy machine may keep waiting.
    let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
    // The first song is opened twice: for its rate, then to play.
    while next && away.opened.load(Ordering::SeqCst) < 3 {
        assert!(
            std::time::Instant::now() < until,
            "the next song is not opened"
        );
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    std::thread::sleep(std::time::Duration::from_millis(20));
    rig.run_ms(300);
    away.store(true, Ordering::SeqCst);
}

#[test]
fn a_drive_pulled_out_and_put_back_loses_no_place() {
    let dir = temp_dir("drive-out");
    let album = songs(&dir, &ALBUM);
    for (case, (repeat, crossfade)) in [
        (RepeatMode::Off, 0),
        (RepeatMode::Off, 3),
        (RepeatMode::All, 0),
        (RepeatMode::One, 0),
    ]
    .into_iter()
    .enumerate()
    {
        let data = dir.join(format!("data{case}"));
        let away = Arc::new(Plug::default());
        let mut rig = on_drive(&data, &away);
        rig.send(Command::SetRepeat(repeat));
        rig.send(Command::SetCrossfadeSeconds(crossfade));
        pulled_out(&mut rig, &away, album.clone());
        let play = state(&mut rig).play_number;
        // What was read ahead of the first song, then of the next.
        rig.run_ms(8_000);
        let s = state(&mut rig);
        assert!(!s.playing, "{case}");
        assert_eq!(s.queue_index, 0, "{case}");
        assert_eq!(s.track.as_ref().unwrap().id, album[0].id, "{case}");
        assert!((4_500..=5_500).contains(&s.position_ms), "{case}: {s:?}");
        assert_eq!(s.duration_ms, 10_000, "{case}");
        assert_eq!(s.play_number, play, "{case}: the same play");
        // Told, together, and not once for each song.
        assert!(s.last_error.is_some(), "{case}");
        assert!((1..=3).contains(&s.file_failures), "{case}: {s:?}");

        // The first song as far as it was heard, and no word of the next.
        let heard = listens(&rig);
        assert_eq!(heard.len(), 1, "{case}: {heard:#?}");
        assert_eq!(heard[0].track_id.as_str(), album[0].id.0, "{case}");
        assert!(!heard[0].completed, "{case}: {heard:#?}");
        let left = s.position_ms - heard[0].played_ms;
        assert!((0..=700).contains(&left), "{case}: {heard:#?}");

        // Played with the drive still away: said again, and nothing moves.
        rig.send(Command::Play);
        rig.run_ms(500);
        let again = state(&mut rig);
        assert!(!again.playing, "{case}");
        assert_eq!(
            (again.queue_index, again.position_ms),
            (0, s.position_ms),
            "{case}"
        );
        assert!(again.file_failures > s.file_failures, "{case}");

        // A restart finds the place.
        rig.send(Command::Shutdown);
        drop(rig);
        let mut rig = on_drive(&data, &away);
        let found = state(&mut rig);
        assert_eq!(
            (found.queue_index, found.position_ms, found.queue.len()),
            (0, s.position_ms, album.len()),
            "{case}"
        );
        away.store(false, Ordering::SeqCst);
        rig.send(Command::Play);
        rig.run_ms(1_000);
        let on = state(&mut rig);
        assert!(on.playing, "{case}");
        assert_eq!(on.queue_index, 0, "{case}");
        let moved = on.position_ms - s.position_ms;
        assert!((900..=1_200).contains(&moved), "{case}: {moved}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// The drive is back in the same run: the rest of the song belongs to the listen cut off.
#[test]
fn the_rest_of_a_song_cut_off_is_the_same_listen() {
    let dir = temp_dir("drive-back");
    let away = Arc::new(Plug::default());
    let mut rig = on_drive(&dir.join("data"), &away);
    pulled_out(&mut rig, &away, songs(&dir, &ALBUM));
    rig.run_ms(8_000);
    away.store(false, Ordering::SeqCst);
    rig.send(Command::Play);
    rig.run_ms(3_000);
    rig.send(Command::Stop);
    rig.run_ms(1_500);
    let heard = listens(&rig);
    assert_eq!(heard.len(), 2, "{heard:#?}");
    let whole = lj_history::normalization::join_resumed(&heard);
    assert_eq!(whole.len(), 1, "{whole:#?}");
    let ms = whole[0].listened_ms.unwrap();
    assert!((7_000..=9_000).contains(&ms), "{whole:#?}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// One song alone in the queue: it rests where it broke, is not written as played through, and
/// Play tries it again from there.
#[test]
fn a_single_song_that_breaks_keeps_its_place() {
    let dir = temp_dir("breaks-alone");
    let path = dir.join("breaks.wav");
    write_wav(&path, RATE, &level(3277, 10.0, RATE));
    let mut rig = Rig::with_factory(
        config(Some(dir.join("data"))),
        FORMAT,
        Arc::new(BreakingDecoders {
            after_frames: 96_000,
        }),
    );
    rig.send(Command::PlayTracks {
        tracks: vec![track(&path, "breaks", 10_000)],
        index: 0,
    });
    rig.run_ms(4_000);
    let s = state(&mut rig);
    assert_eq!((s.playing, s.queue_index), (false, 0));
    assert!((1_850..=2_000).contains(&s.position_ms), "{s:?}");
    assert_eq!(s.file_failures, 1);
    let heard = listens(&rig);
    assert_eq!(heard.len(), 1, "{heard:#?}");
    assert!(!heard[0].completed && heard[0].played_ms <= 2_000);

    // It gives two seconds from wherever it is opened.
    rig.send(Command::Play);
    rig.run_ms(3_000);
    let on = state(&mut rig);
    assert_eq!((on.playing, on.play_number), (false, s.play_number));
    assert!((3_700..=4_000).contains(&on.position_ms), "{on:?}");
    assert_eq!(on.file_failures, 2);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Files that cannot be read past their second second, wherever they are opened.
struct Damaged;

struct DamagedFile {
    inner: Box<dyn Decoder>,
    left: usize,
}

const GOOD_FRAMES: usize = 96_000;

impl Decoder for DamagedFile {
    fn format(&self) -> PcmFormat {
        self.inner.format()
    }
    fn duration_ms(&self) -> Option<u64> {
        self.inner.duration_ms()
    }
    fn channel_layout(&self) -> lj_core::ChannelLayout {
        self.inner.channel_layout()
    }
    fn read(&mut self, out: &mut Vec<f32>) -> lj_core::Result<usize> {
        if self.left == 0 {
            return Err(Error::Decode("broken frame".into()));
        }
        let n = self.inner.read(out)?.min(self.left);
        out.truncate(n * usize::from(self.inner.format().channels));
        self.left -= n;
        Ok(n)
    }
    fn seek(&mut self, ms: u64) -> lj_core::Result<u64> {
        let landed = self.inner.seek(ms)?;
        let frames = (landed * u64::from(self.inner.format().sample_rate) / 1000) as usize;
        self.left = GOOD_FRAMES.saturating_sub(frames);
        Ok(landed)
    }
}

impl DecoderFactory for Damaged {
    fn open(&self, path: &Path) -> lj_core::Result<Box<dyn Decoder>> {
        Ok(Box::new(DamagedFile {
            inner: lj_audio::AppDecoders.open(path)?,
            left: GOOD_FRAMES,
        }))
    }
}

/// A song damaged for good is tried once more from where it broke; the Play after that starts it
/// again from its beginning, as at the end of the queue.
#[test]
fn a_song_damaged_for_good_does_not_hold_play_for_ever() {
    let dir = temp_dir("damaged");
    let tracks = songs(&dir, &["one"]);
    let mut rig = Rig::with_factory(config(None), FORMAT, Arc::new(Damaged));
    rig.send(Command::PlayTracks { tracks, index: 0 });
    rig.run_ms(4_000);
    let s = state(&mut rig);
    assert!(!s.playing);
    assert!((1_850..=2_000).contains(&s.position_ms), "{s:?}");
    rig.send(Command::Play);
    rig.run_ms(1_000);
    assert!(!state(&mut rig).playing, "nothing more of it can be read");
    rig.send(Command::Play);
    rig.run_ms(1_000);
    let s = state(&mut rig);
    assert!(s.playing);
    assert!((900..=1_100).contains(&s.position_ms), "{s:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A song after the broken ones that can be read plays, and the queue ends with it.
#[test]
fn a_good_song_after_broken_ones_plays_to_the_end_of_the_queue() {
    let dir = temp_dir("drive-and-disk");
    let away = Arc::new(Plug::default());
    let mut rig = on_drive(&dir.join("data"), &away);
    let tracks = songs(&dir, &["drive1", "drive2", "disk"]);
    pulled_out(&mut rig, &away, tracks);
    rig.run_ms(6_000);
    let s = state(&mut rig);
    assert_eq!((s.playing, s.queue_index), (true, 2));
    rig.run_ms(10_000);
    let s = state(&mut rig);
    assert_eq!((s.playing, s.queue_index), (false, 2));
    assert_eq!(s.position_ms, 10_000, "at its end");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The queue is edited while the next song still sounds: the place moves with its row, and goes
/// with it.
#[test]
fn the_place_moves_with_its_row() {
    let dir = temp_dir("drive-edit");
    let album = songs(&dir, &ALBUM);
    // Of another rate, the next song is read ahead by itself: one that joins the song before it is
    // read only after that one's end, and would have nothing to play here.
    let next = Path::new(album[1].audio_uri.as_deref().unwrap());
    write_wav(next, RATE / 2, &level(3277, 10.0, RATE / 2));
    for removed in [false, true] {
        let away = Arc::new(Plug::default());
        let mut rig = on_drive(&dir.join(format!("data-{removed}")), &away);
        pulled_out(&mut rig, &away, album.clone());
        while state(&mut rig).queue_index == 0 {
            assert!(state(&mut rig).playing, "stopped before the next song");
            rig.render_block();
        }
        rig.run_ms(300);
        rig.send(match removed {
            true => Command::RemoveQueueItem(QueueRow::now(0)),
            false => Command::MoveQueueItem {
                from: QueueRow::now(4),
                to: 0,
            },
        });
        assert!(state(&mut rig).playing);
        rig.run_ms(4_000);
        let s = state(&mut rig);
        assert!(!s.playing);
        let (row, song, at) = match removed {
            true => (0, &album[1], 1_500..=2_500),
            false => (1, &album[0], 4_500..=5_500),
        };
        assert_eq!(s.queue_index, row);
        assert_eq!(s.track.as_ref().unwrap().id, song.id);
        assert!(at.contains(&s.position_ms), "{s:?}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// "End of this song" ends with a song that breaks: the music has stopped.
#[test]
fn the_sleep_timer_ends_with_a_song_that_breaks() {
    let dir = temp_dir("drive-sleep");
    let away = Arc::new(Plug::default());
    let mut rig = on_drive(&dir.join("data"), &away);
    pulled_out(&mut rig, &away, songs(&dir, &ALBUM));
    rig.send(Command::SleepTimer(SleepRequest::EndOfTrack));
    assert_eq!(state(&mut rig).sleep_timer, SleepTimerState::EndOfTrack);
    rig.run_ms(4_000);
    let s = state(&mut rig);
    assert_eq!((s.playing, s.queue_index), (false, 0));
    assert!((4_500..=5_500).contains(&s.position_ms), "{s:?}");
    assert_eq!(s.sleep_timer, SleepTimerState::Off);
    let _ = std::fs::remove_dir_all(&dir);
}

struct Asked(mpsc::Sender<u64>);

impl SmartPlanner for Asked {
    fn plan(&mut self, request: SmartRequest) {
        let _ = self.0.send(request.token);
    }
}

/// A SMART queue that stopped at a broken file has not run out: what SMART adds then waits.
#[test]
fn smart_starts_nothing_after_a_broken_stop() {
    let dir = temp_dir("drive-smart");
    let away = Arc::new(Plug::default());
    let mut rig = on_drive(&dir.join("data"), &away);
    let (asks, asked) = mpsc::channel();
    rig.core.set_smart_planner(Box::new(Asked(asks)));
    rig.send(Command::SetSmartAvailable(true));
    rig.send(Command::SetShuffleMode(ShuffleMode::Smart));
    let tracks = songs(&dir, &["drive1", "disk"]);
    pulled_out(&mut rig, &away, tracks[..1].to_vec());
    rig.run_ms(4_000);
    let s = state(&mut rig);
    assert_eq!((s.playing, s.queue.len()), (false, 1));
    let token = asked.try_iter().last().expect("SMART was asked");
    rig.send(Command::SmartAnswer(SmartAnswer {
        track: Some(tracks[1].clone()),
        plan_position: Some(1),
        ..SmartAnswer::nothing(token)
    }));
    rig.run_ms(500);
    let after = state(&mut rig);
    assert_eq!((after.playing, after.queue.len()), (false, 2));
    assert_eq!((after.queue_index, after.position_ms), (0, s.position_ms));
    let _ = std::fs::remove_dir_all(&dir);
}
