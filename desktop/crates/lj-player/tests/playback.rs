// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The player end to end: real files (written here), the app's decoders, the session, an output
//! that renders when the test asks. No sound device is opened.

mod common;

use std::sync::atomic::Ordering;

use common::*;
use lj_core::{OutputEvent, PcmFormat};
use lj_player::{Command, PlayerState, QueueRow, RepeatMode, TrackDescriptor};

const L1: i16 = 3277; // 0.1
const L2: i16 = 6554; // 0.2
const L3: i16 = 9830; // 0.3

fn three_levels(dir: &std::path::Path, seconds: f64) -> Vec<TrackDescriptor> {
    [(L1, "one"), (L2, "two"), (L3, "three")]
        .iter()
        .map(|(value, name)| {
            let path = dir.join(format!("{name}.flac"));
            write_flac(&path, RATE, &level(*value, seconds, RATE));
            track(&path, name, (seconds * 1000.0) as i64)
        })
        .collect()
}

fn state(rig: &mut Rig) -> PlayerState {
    rig.core.publish_now().clone()
}

/// (a) Two lossless files at the device's rate, one waveform cut in two: the output runs on from
/// the last sample of the first into the first of the second, nothing lost or added.
#[test]
fn a_gapless_join_at_the_same_rate_is_sample_exact() {
    let dir = temp_dir("join");
    // A ramp that never repeats within the files: the left channel counts frames, the right is
    // its negative, so any lost or doubled frame shows.
    let frame = |i: usize| {
        let v = ((i % 60_000) as i32 - 30_000) as i16;
        [v, v.wrapping_neg()]
    };
    let split = 100_003;
    let total = 170_000;
    let a: Frames = (0..split).map(frame).collect();
    let b: Frames = (split..total).map(frame).collect();
    write_wav(&dir.join("a.wav"), RATE, &a);
    write_flac(&dir.join("b.flac"), RATE, &b);
    let mut rig = Rig::new(config(None));
    let tracks = vec![
        track(&dir.join("a.wav"), "a", split as i64 * 1000 / 48_000),
        track(
            &dir.join("b.flac"),
            "b",
            (total - split) as i64 * 1000 / 48_000,
        ),
    ];
    rig.send(Command::PlayTracks { tracks, index: 0 });
    rig.run_ms(4_000);
    let out = &rig.out;
    let expected: Vec<f32> = (0..total)
        .flat_map(|i| frame(i).map(|s| f32::from(s) / 32768.0))
        .collect();
    // Where the file's frame 50,000 is in the output (after the opening fade in).
    let anchor = 50_000usize;
    let at = out
        .chunks(2)
        .position(|f| f == &expected[anchor * 2..anchor * 2 + 2])
        .expect("the first file plays");
    let start = at * 2 - anchor * 2;
    let window = &out[start + 60_000 * 2..start + 150_000 * 2];
    assert_eq!(
        window,
        &expected[60_000 * 2..150_000 * 2],
        "the seam at frame {split}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// (a) Files at 44.1 kHz on a 48 kHz device: two files cut from one waveform sound exactly as
/// the waveform in one file does, the seam included (one resampler runs through the join).
#[test]
fn a_gapless_join_through_the_resampler_sounds_as_one_file() {
    let dir = temp_dir("join-resampled");
    let sine = |i: usize| {
        let t = i as f64 / 44_100.0;
        let l = (t * 2.0 * std::f64::consts::PI * 997.0).sin() * 0.6;
        let r = (t * 2.0 * std::f64::consts::PI * 1_499.0).sin() * 0.6;
        [(l * 32_767.0) as i16, (r * 32_767.0) as i16]
    };
    let split = 3 * 44_100 + 17;
    let total = 5 * 44_100;
    let all: Frames = (0..total).map(sine).collect();
    write_flac(&dir.join("whole.flac"), 44_100, &all);
    write_flac(&dir.join("a.flac"), 44_100, &all[..split]);
    write_flac(&dir.join("b.flac"), 44_100, &all[split..]);
    let ms = |frames: usize| (frames * 1000 / 44_100) as i64;
    // A change that leaves the next song the next one, meanwhile, breaks no join.
    let play = |tracks: Vec<TrackDescriptor>| {
        let mut rig = Rig::new(config(None));
        rig.send(Command::PlayTracks { tracks, index: 0 });
        rig.run_ms(500);
        rig.send(Command::SetRepeat(RepeatMode::All));
        rig.run_ms(5_000);
        rig.out
    };
    let whole = play(vec![track(&dir.join("whole.flac"), "whole", ms(total))]);
    let parts = play(vec![
        track(&dir.join("a.flac"), "a", ms(split)),
        track(&dir.join("b.flac"), "b", ms(total - split)),
    ]);
    let seam = split * 48_000 / 44_100;
    let window = (seam - 20_000) * 2..(seam + 20_000) * 2;
    assert!(whole[window.clone()].iter().any(|v| v.abs() > 0.3));
    assert_eq!(&parts[window.clone()], &whole[window]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// (a) Repeat all goes round the queue in order; repeat one stays on its row.
#[test]
fn repeat_plays_the_queue_round_and_one_track_again() {
    let dir = temp_dir("repeat");
    let tracks = three_levels(&dir, 0.5);
    let mut rig = Rig::new(config(None));
    rig.send(Command::SetRepeat(RepeatMode::All));
    rig.send(Command::PlayTracks {
        tracks: tracks.clone(),
        index: 0,
    });
    rig.run_ms(3_200);
    assert_eq!(
        level_sequence(&rig.out, 1024, 3)[..6],
        [0.1, 0.2, 0.3, 0.1, 0.2, 0.3]
    );
    assert!(state(&mut rig).playing);

    let mut rig = Rig::new(config(None));
    rig.send(Command::SetRepeat(RepeatMode::One));
    rig.send(Command::PlayTracks { tracks, index: 1 });
    rig.run_ms(2_000);
    let s = state(&mut rig);
    assert!(s.playing);
    assert_eq!(s.queue_index, 1);
    assert_eq!(level_sequence(&rig.out, 1024, 3), vec![0.2]);
    // No gap between the plays: once the sound came in, it stays.
    let first = rig.out.iter().position(|v| *v > 0.19).unwrap();
    assert!(rig.out[first + 20_000..]
        .iter()
        .step_by(2)
        .all(|v| *v > 0.19));
    let _ = std::fs::remove_dir_all(&dir);
}

/// (a) With a seed, shuffle is the same every time: the picked track first, the rest in the
/// seeded order, and the sound follows the queue shown.
#[test]
fn seeded_shuffle_plays_the_shown_order() {
    let dir = temp_dir("shuffle");
    let tracks = three_levels(&dir, 0.4);
    let play = || {
        let mut rig = Rig::new(config(None));
        rig.send(Command::SetShuffle(true));
        rig.send(Command::PlayTracks {
            tracks: tracks.clone(),
            index: 1,
        });
        rig.run_ms(1_500);
        rig
    };
    let mut rig = play();
    let s = state(&mut rig);
    assert_eq!(s.shuffle_mode, lj_player::ShuffleMode::On);
    let order: Vec<String> = s.queue.iter().map(|t| t.title.clone().unwrap()).collect();
    assert_eq!(order[0], "two");
    let mut sorted = order.clone();
    sorted.sort();
    assert_eq!(sorted, vec!["one", "three", "two"]);
    let level_of = |t: &str| match t {
        "one" => 0.1,
        "two" => 0.2,
        _ => 0.3,
    };
    let heard = level_sequence(&rig.out, 1024, 3);
    assert_eq!(
        heard,
        order.iter().map(|t| level_of(t)).collect::<Vec<f32>>()
    );
    // The same seed, the same order.
    let again = state(&mut play());
    assert_eq!(
        again.queue.iter().map(|t| t.id.clone()).collect::<Vec<_>>(),
        s.queue.iter().map(|t| t.id.clone()).collect::<Vec<_>>()
    );
    // Shuffle off: back to the source order, the playing track kept.
    let mut rig = play();
    let playing = state(&mut rig).track.unwrap().id;
    rig.send(Command::SetShuffle(false));
    let s = state(&mut rig);
    assert_eq!(
        s.queue
            .iter()
            .map(|t| t.title.clone().unwrap())
            .collect::<Vec<_>>(),
        vec!["one", "two", "three"]
    );
    assert_eq!(s.track.unwrap().id, playing);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A file whose left channel is a steady 0.5 and whose right counts frames (mod 16384) as a share
/// of it: the frame heard is right / left, whatever gain a fade puts on both.
fn counting_file(dir: &std::path::Path, seconds: f64) -> TrackDescriptor {
    let n = (seconds * f64::from(RATE)) as usize;
    let frames: Frames = (0..n)
        .map(|i| [16_384, ((i % 16_384) as i32 * 16_384 / 16_384) as i16])
        .collect();
    let path = dir.join("count.flac");
    write_flac(&path, RATE, &frames);
    track(&path, "count", (seconds * 1000.0) as i64)
}

fn frame_heard(f: &[f32]) -> Option<i64> {
    (f[0] > 0.25).then(|| ((f[1] / f[0]) * 16_384.0).round() as i64 % 16_384)
}

/// (a) A seek lands within one device period of where it was asked, and the position shown says
/// so; a pause holds the position, and Play goes on from it.
#[test]
fn seek_lands_within_a_block_and_pause_holds_the_place() {
    let dir = temp_dir("seek");
    let t = counting_file(&dir, 8.0);
    let mut rig = Rig::new(config(None));
    rig.send(Command::PlayTracks {
        tracks: vec![t],
        index: 0,
    });
    rig.run_ms(1_000);
    let mark = rig.out.len() / 2;
    rig.send(Command::SeekTo(5_000));
    rig.run_ms(1_000);
    let s = state(&mut rig);
    assert!(
        (s.position_ms - 6_000).abs() <= 60,
        "position {}",
        s.position_ms
    );
    // The new deck comes in from silence; from there the frames heard count on from 5.000 s.
    let after = &rig.out[mark * 2..];
    let silent = after
        .chunks(2)
        .position(|f| f[0].abs() < 1e-4)
        .expect("the seek passes through silence");
    let rise = silent
        + after[silent * 2..]
            .chunks(2)
            .position(|f| f[0] > 1e-4)
            .expect("sound comes back");
    let target = 5 * 48_000i64;
    let mut checked = 0;
    for (k, f) in after[rise * 2..].chunks(2).enumerate().take(30_000) {
        if let Some(heard) = frame_heard(f) {
            let expected = (target + k as i64) % 16_384;
            let diff = (heard - expected).rem_euclid(16_384);
            let diff = diff.min(16_384 - diff);
            assert!(
                diff <= 1024,
                "frame {k} after the seek: heard {heard}, expected {expected}"
            );
            checked += 1;
        }
    }
    assert!(checked > 20_000);

    // Pause: the position holds while time passes.
    rig.send(Command::Pause);
    rig.run_ms(400);
    let held = state(&mut rig).position_ms;
    assert!(!state(&mut rig).playing);
    rig.run_ms(2_000);
    assert_eq!(state(&mut rig).position_ms, held);
    let quiet = &rig.out[rig.out.len() - 48_000..];
    assert!(
        quiet.iter().all(|v| v.abs() < 1e-6),
        "a paused player is silent"
    );
    rig.send(Command::Play);
    rig.run_ms(1_000);
    let s = state(&mut rig);
    assert!(s.playing);
    assert!(
        (s.position_ms - held - 1_000).abs() <= 60,
        "resumed at {} after holding {held}",
        s.position_ms
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// (a) The volume scales the output.
#[test]
fn volume_applies() {
    let dir = temp_dir("volume");
    let path = dir.join("half.flac");
    write_flac(&path, RATE, &level(16_384, 3.0, RATE));
    let mut rig = Rig::new(config(None));
    rig.send(Command::PlayTracks {
        tracks: vec![track(&path, "half", 3_000)],
        index: 0,
    });
    rig.run_ms(500);
    assert_eq!(*levels(&rig.run_ms(100), 1024).last().unwrap(), 0.5);
    rig.send(Command::SetVolume(0.5));
    rig.run_ms(200);
    let l = levels(&rig.run_ms(100), 1024);
    assert_eq!(*l.last().unwrap(), 0.25, "{l:?}");
    assert_eq!(state(&mut rig).volume, 0.5);
    let _ = std::fs::remove_dir_all(&dir);
}

/// (a) With crossfade on, two tracks sound together for the configured time.
#[test]
fn crossfade_overlaps_by_its_length() {
    let dir = temp_dir("crossfade");
    let a_path = dir.join("left.flac");
    let b_path = dir.join("right.flac");
    write_flac(&a_path, RATE, &vec![[8_192, 0]; 6 * 48_000]);
    write_flac(&b_path, RATE, &vec![[0, 8_192]; 6 * 48_000]);
    let mut rig = Rig::new(config(None));
    rig.send(Command::SetCrossfadeSeconds(2));
    rig.send(Command::PlayTracks {
        tracks: vec![
            track(&a_path, "left", 6_000),
            track(&b_path, "right", 6_000),
        ],
        index: 0,
    });
    rig.run_ms(9_000);
    let both = rig
        .out
        .chunks(2)
        .filter(|f| f[0] > 0.002 && f[1] > 0.002)
        .count() as i64;
    let expected = 2 * 48_000;
    assert!(
        (both - expected).abs() <= 1024 + 48 * 20,
        "overlapped {both} frames, configured {expected}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// An output that takes the music's rate (Linux) keeps it for every later song: speech at a low
/// rate, played first, does not lower the music after it.
#[test]
fn speech_played_first_does_not_lower_the_output_rate() {
    let dir = temp_dir("speech-first");
    for (rate, asked) in [
        (8_000, 48_000),
        (22_050, 48_000),
        (44_100, 44_100),
        (96_000, 96_000),
    ] {
        let path = dir.join(format!("{rate}.wav"));
        write_wav(&path, rate, &level(1000, 1.0, rate));
        let mut rig = Rig::new(config(None));
        rig.send(Command::PlayTracks {
            tracks: vec![track(&path, "first", 1_000)],
            index: 0,
        });
        let formats = rig.device.asked.lock().unwrap().clone();
        let rates: Vec<u32> = formats.iter().map(|f| f.sample_rate).collect();
        assert_eq!(rates, [asked], "a file at {rate}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// (b) The device moves to another rate: the player opens it again at the new rate and keeps the
/// queue, the place (within 50 ms) and playing.
#[test]
fn a_device_change_to_another_rate_keeps_queue_place_and_play() {
    let dir = temp_dir("device");
    let tracks = three_levels(&dir, 10.0);
    let mut rig = Rig::new(config(None));
    rig.send(Command::PlayTracks {
        tracks: tracks.clone(),
        index: 1,
    });
    rig.run_ms(3_000);
    let before = state(&mut rig);
    assert!(before.playing);
    *rig.device.format.lock().unwrap() = PcmFormat {
        sample_rate: 44_100,
        channels: 2,
    };
    rig.device
        .events
        .lock()
        .unwrap()
        .push_back(OutputEvent::DeviceChanged);
    rig.core.tick();
    let after = state(&mut rig);
    assert_eq!(rig.core.format().unwrap().sample_rate, 44_100);
    assert_eq!(
        rig.device
            .opened
            .lock()
            .unwrap()
            .last()
            .unwrap()
            .sample_rate,
        44_100
    );
    assert!(after.playing);
    assert_eq!(after.queue_index, 1);
    assert_eq!(after.queue.len(), 3);
    assert_eq!(after.track.as_ref().unwrap().id, tracks[1].id);
    assert!(
        (after.position_ms - before.position_ms).abs() <= 50,
        "{} → {}",
        before.position_ms,
        after.position_ms
    );
    // It goes on sounding, at the new rate, from there.
    rig.out.clear();
    rig.run_ms(1_000);
    assert_eq!(*levels(&rig.out, 1024).last().unwrap(), 0.2);
    let s = state(&mut rig);
    assert!((s.position_ms - before.position_ms - 1_000).abs() <= 80);

    // The same rate again: nothing is reopened.
    let opened = rig.device.opened.lock().unwrap().len();
    rig.device
        .events
        .lock()
        .unwrap()
        .push_back(OutputEvent::DeviceChanged);
    rig.core.tick();
    assert_eq!(rig.device.opened.lock().unwrap().len(), opened);

    // The device is lost: opened again, the music goes on.
    rig.device
        .events
        .lock()
        .unwrap()
        .push_back(OutputEvent::DeviceLost("unplugged".into()));
    rig.core.tick();
    assert_eq!(rig.device.opened.lock().unwrap().len(), opened + 1);
    let after = state(&mut rig);
    assert!(after.playing);
    assert_eq!(
        after.last_error, None,
        "the music goes on: nothing to tell the listener"
    );
    rig.out.clear();
    rig.run_ms(500);
    assert_eq!(*levels(&rig.out, 1024).last().unwrap(), 0.2);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Headphones pulled out: the music stops where it was, and not a sample of it reaches the device
/// opened in their place until the listener plays on.
#[test]
fn headphones_pulled_out_pause_the_music() {
    let dir = temp_dir("unplugged");
    let tracks = three_levels(&dir, 10.0);
    let mut rig = Rig::new(config(None));
    rig.send(Command::PlayTracks {
        tracks: tracks.clone(),
        index: 1,
    });
    rig.run_ms(3_000);
    let before = state(&mut rig);
    assert!(before.playing);
    let opened = rig.device.opened.lock().unwrap().len();
    let pull = |rig: &mut Rig| {
        rig.device
            .events
            .lock()
            .unwrap()
            .push_back(OutputEvent::Unplugged);
        rig.core.tick();
        rig.out.clear();
        rig.run_ms(5_000);
        assert!(rig.out.iter().all(|&s| s == 0.0));
        state(rig)
    };
    let pulled = pull(&mut rig);
    assert!(!pulled.playing);
    assert_eq!(pulled.last_error, None);
    assert_eq!(rig.device.opened.lock().unwrap().len(), opened + 1);
    assert_eq!((pulled.queue.len(), pulled.queue_index), (3, 1));
    assert!(
        (pulled.position_ms - before.position_ms).abs() <= 50,
        "{} → {}",
        before.position_ms,
        pulled.position_ms
    );
    // Paused already: a pull starts nothing.
    assert!(!pull(&mut rig).playing);
    rig.send(Command::Play);
    rig.out.clear();
    rig.run_ms(1_000);
    let on = state(&mut rig);
    assert!(on.playing);
    assert_eq!(*levels(&rig.out, 1024).last().unwrap(), 0.2);
    assert!((on.position_ms - before.position_ms - 1_000).abs() <= 80);
    let _ = std::fs::remove_dir_all(&dir);
}

fn lose_the_device(rig: &mut Rig) {
    rig.device
        .fail_open
        .store(true, std::sync::atomic::Ordering::SeqCst);
    rig.device
        .events
        .lock()
        .unwrap()
        .push_back(OutputEvent::DeviceLost("unplugged".into()));
    rig.core.tick();
}

fn bring_the_device_back(rig: &mut Rig) {
    rig.device
        .fail_open
        .store(false, std::sync::atomic::Ordering::SeqCst);
}

/// (b) The only sound device goes away under a playing track and comes back later (a USB DAC
/// unplugged and plugged in again): while it is away the queue and the place are kept and an
/// error is shown; once it is back the music goes on by itself from where it stopped.
#[test]
fn music_goes_on_when_the_only_device_comes_back() {
    let dir = temp_dir("device-back");
    let tracks = three_levels(&dir, 20.0);
    let mut rig = Rig::new(config(None));
    rig.send(Command::PlayTracks {
        tracks: tracks.clone(),
        index: 1,
    });
    rig.run_ms(3_000);
    let before = state(&mut rig);
    assert!(before.playing);
    let opened = rig.device.opened.lock().unwrap().len();

    lose_the_device(&mut rig);
    // Ten seconds with no device: nothing sounds, nothing is lost.
    rig.out.clear();
    rig.run_ms(10_000);
    assert!(rig.out.iter().all(|&s| s == 0.0));
    assert_eq!(rig.device.opened.lock().unwrap().len(), opened);
    let away = state(&mut rig);
    assert_eq!(away.queue.len(), 3);
    assert_eq!(away.queue_index, 1);
    assert_eq!(away.track.as_ref().unwrap().id, tracks[1].id);
    assert!(
        away.last_error.as_deref().unwrap_or("").contains("device"),
        "{:?}",
        away.last_error
    );
    assert!(
        (away.position_ms - before.position_ms).abs() <= 50,
        "{} → {}",
        before.position_ms,
        away.position_ms
    );

    bring_the_device_back(&mut rig);
    // Within three seconds it is found again, with no command from anyone.
    rig.run_ms(3_000);
    assert_eq!(rig.device.opened.lock().unwrap().len(), opened + 1);
    let back = state(&mut rig);
    assert!(back.playing);
    assert_eq!(back.last_error, None, "the device is back");
    assert_eq!(back.queue_index, 1);
    assert!(
        back.position_ms >= before.position_ms && back.position_ms <= before.position_ms + 3_100,
        "{} → {}",
        before.position_ms,
        back.position_ms
    );
    rig.out.clear();
    rig.run_ms(500);
    assert_eq!(*levels(&rig.out, 1024).last().unwrap(), 0.2);
    let _ = std::fs::remove_dir_all(&dir);
}

/// (b) The same under a paused track: nothing starts by itself when the device is back, and Play
/// then starts from the kept place. Play pressed while the device is still away is remembered
/// and carried out when it comes.
#[test]
fn a_paused_track_waits_for_play_when_the_only_device_comes_back() {
    let dir = temp_dir("device-back-paused");
    let tracks = three_levels(&dir, 20.0);
    let mut rig = Rig::new(config(None));
    rig.send(Command::PlayTracks {
        tracks: tracks.clone(),
        index: 1,
    });
    rig.run_ms(3_000);
    rig.send(Command::Pause);
    rig.run_ms(500);
    let before = state(&mut rig);
    assert!(!before.playing);
    let opened = rig.device.opened.lock().unwrap().len();

    lose_the_device(&mut rig);
    rig.run_ms(5_000);
    bring_the_device_back(&mut rig);
    rig.out.clear();
    rig.run_ms(5_000);
    let waiting = state(&mut rig);
    assert!(!waiting.playing);
    assert!(rig.out.iter().all(|&s| s == 0.0));
    assert_eq!(waiting.queue.len(), 3);
    assert_eq!(waiting.queue_index, 1);
    assert_eq!(waiting.track.as_ref().unwrap().id, tracks[1].id);
    assert!((waiting.position_ms - before.position_ms).abs() <= 50);

    rig.send(Command::Play);
    assert_eq!(rig.device.opened.lock().unwrap().len(), opened + 1);
    rig.out.clear();
    rig.run_ms(1_000);
    let playing = state(&mut rig);
    assert!(playing.playing);
    assert_eq!(*levels(&rig.out, 1024).last().unwrap(), 0.2);
    assert!(
        (playing.position_ms - before.position_ms - 1_000).abs() <= 100,
        "{} → {}",
        before.position_ms,
        playing.position_ms
    );

    // Away again while paused; Play is pressed before it is back.
    rig.send(Command::Pause);
    rig.run_ms(500);
    let opened = rig.device.opened.lock().unwrap().len();
    lose_the_device(&mut rig);
    rig.run_ms(1_000);
    rig.send(Command::Play);
    rig.run_ms(3_000);
    assert_eq!(rig.device.opened.lock().unwrap().len(), opened);
    bring_the_device_back(&mut rig);
    rig.run_ms(3_000);
    assert_eq!(rig.device.opened.lock().unwrap().len(), opened + 1);
    assert!(state(&mut rig).playing);
    rig.out.clear();
    rig.run_ms(500);
    assert_eq!(*levels(&rig.out, 1024).last().unwrap(), 0.2);
    let _ = std::fs::remove_dir_all(&dir);
}

/// (c) What the player remembers comes back paused after a restart; a broken file starts clean.
#[test]
fn the_queue_and_settings_survive_a_restart_and_a_broken_file_starts_clean() {
    let dir = temp_dir("persist");
    let data = dir.join("data");
    let tracks = three_levels(&dir, 10.0);
    let eq = lj_dsp::EqSettings {
        enabled: true,
        levels: [100, 0, 0, 0, 0, 0, 0, 0, 0, -300],
        bass: 200,
        preamp: -600,
    };
    {
        let mut rig = Rig::new(config(Some(data.clone())));
        rig.send(Command::PlayTracks {
            tracks: tracks.clone(),
            index: 0,
        });
        rig.run_ms(500);
        rig.send(Command::PlayAt(QueueRow::now(2)));
        rig.run_ms(500);
        rig.send(Command::SeekTo(4_321));
        rig.run_ms(300);
        rig.send(Command::Pause);
        rig.run_ms(600);
        rig.send(Command::SetRepeat(RepeatMode::All));
        rig.send(Command::SetVolume(0.7));
        rig.send(Command::SetCrossfadeSeconds(3));
        rig.send(Command::SetEqualizer(eq));
        rig.send(Command::Shutdown);
    }
    let saved_position;
    {
        let mut rig = Rig::new(config(Some(data.clone())));
        let s = state(&mut rig);
        assert!(!s.playing);
        assert_eq!(s.queue.len(), 3);
        assert_eq!(s.queue_index, 2);
        assert_eq!(s.track.as_ref().unwrap().id, tracks[2].id);
        // Seek, 300 ms, then the pause's fade out (160 ms) still moves it on.
        assert!(
            (4_321 + 300 - 30..=4_321 + 300 + 220).contains(&s.position_ms),
            "{}",
            s.position_ms
        );
        saved_position = s.position_ms;
        assert_eq!(s.repeat, RepeatMode::All);
        assert_eq!(s.volume, 0.7);
        assert_eq!(s.crossfade_seconds, 3);
        assert_eq!(s.equalizer, eq);
        // Nothing was opened: a restored queue waits for Play.
        assert!(rig.device.opened.lock().unwrap().is_empty());
    }
    {
        // Play goes on from the saved place.
        let mut rig = Rig::new(config(Some(data.clone())));
        rig.send(Command::Play);
        rig.run_ms(500);
        let s = state(&mut rig);
        assert!(s.playing);
        assert!(
            (s.position_ms - saved_position - 500).abs() <= 80,
            "{}",
            s.position_ms
        );
        rig.send(Command::Shutdown);
    }
    let file = data.join(lj_player::persist::FILE_NAME);
    let whole = std::fs::read(&file).unwrap();
    for broken in [
        whole[..whole.len() / 2].to_vec(),
        b"\x00\xffnot json at all".to_vec(),
        Vec::new(),
    ] {
        std::fs::write(&file, &broken).unwrap();
        let mut rig = Rig::new(config(Some(data.clone())));
        let s = state(&mut rig);
        assert!(s.queue.is_empty());
        assert_eq!(s.queue_index, -1);
        assert_eq!(s.volume, 1.0);
        // And it plays.
        rig.send(Command::PlayTracks {
            tracks: tracks.clone(),
            index: 0,
        });
        rig.run_ms(300);
        assert!(state(&mut rig).playing);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// (d) Listens go to the history with the tracker's rules: a track played through is completed,
/// one left after 5 s is skipped with about 5 s played, Stop ends the last one; a file opened
/// from outside the library writes nothing.
#[test]
fn history_lines_follow_the_tracker() {
    let dir = temp_dir("history");
    let data = dir.join("data");
    let tracks = three_levels(&dir, 8.0);
    let mut rig = Rig::new(config(Some(data.clone())));
    rig.send(Command::PlayTracks {
        tracks: tracks.clone(),
        index: 0,
    });
    // One plays through; two plays 5 s and is skipped; three plays 40 % and is stopped.
    rig.run_ms(8_000 + 5_000);
    rig.send(Command::Next);
    rig.run_ms(3_200);
    rig.send(Command::Stop);
    rig.run_ms(1_500);
    let events = rig.core.history().unwrap().history().all_events().unwrap();
    let ids: Vec<&str> = events.iter().map(|e| e.track_id.as_str()).collect();
    assert_eq!(ids, vec!["id:one", "id:two", "id:three"], "{events:#?}");
    let one = &events[0];
    assert!(one.completed && !one.skipped, "{one:?}");
    assert!(one.played_ms >= 7_000, "{one:?}");
    let two = &events[1];
    assert!(!two.completed && two.skipped, "{two:?}");
    assert!((two.played_ms - 5_000).abs() <= 700, "{two:?}");
    let three = &events[2];
    assert!(!three.completed, "{three:?}");
    assert_eq!(three.shuffle_mode.as_deref(), Some("OFF"));
    assert!(two.started_at_ms > one.started_at_ms);

    // A temporary track (outside the library) leaves no line.
    let outside = dir.join("outside.wav");
    write_wav(&outside, RATE, &level(L2, 2.0, RATE));
    rig.send(Command::OpenFiles(vec![outside]));
    let s = state(&mut rig);
    assert!(s.track.as_ref().unwrap().id.0.starts_with("ext:"));
    rig.run_ms(2_600);
    rig.send(Command::Shutdown);
    let events = rig.core.history().unwrap().history().all_events().unwrap();
    assert_eq!(events.len(), 3, "{events:#?}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Stop keeps the song and its place, also over a restart, and ends the listen at once; Play
/// goes on from there.
#[test]
fn stop_keeps_the_song_and_its_place() {
    let dir = temp_dir("stop");
    let data = dir.join("data");
    let tracks = three_levels(&dir, 20.0);
    let mut rig = Rig::new(config(Some(data.clone())));
    rig.send(Command::PlayTracks { tracks, index: 1 });
    rig.run_ms(5_000);
    rig.send(Command::Stop);
    let listens = |rig: &Rig| {
        let log = rig.core.history().unwrap().history();
        log.all_events().unwrap().len()
    };
    assert_eq!(listens(&rig), 1, "written at once");
    rig.run_ms(3_000);
    assert_eq!(listens(&rig), 1, "and once");
    let s = state(&mut rig);
    assert!(!s.playing);
    assert_eq!(s.track.as_ref().unwrap().id.0, "id:two");
    assert_eq!((s.queue_index, s.queue.len()), (1, 3));
    assert!((4_900..=5_500).contains(&s.position_ms), "{s:?}");
    assert!(rig.core.idle());

    // Pressed again, nothing more happens.
    rig.send(Command::Stop);
    let again = state(&mut rig);
    assert_eq!((again.queue_index, again.position_ms), (1, s.position_ms));

    rig.send(Command::Play);
    rig.run_ms(1_000);
    let on = state(&mut rig);
    assert!(on.playing);
    let moved = on.position_ms - s.position_ms;
    assert!((900..=1_200).contains(&moved), "{moved}");

    rig.send(Command::Stop);
    rig.run_ms(2_000);
    let stopped = state(&mut rig).position_ms;
    rig.send(Command::Shutdown);
    drop(rig);
    let mut rig = Rig::new(config(Some(data)));
    let s = state(&mut rig);
    assert_eq!((s.queue_index, s.position_ms), (1, stopped));
    let _ = std::fs::remove_dir_all(&dir);
}

/// The song chosen while the player waits for a device is the one that plays once there is one.
#[test]
fn a_song_chosen_without_a_device_plays_when_it_comes() {
    let dir = temp_dir("choice-no-device");
    let mut rig = Rig::new(config(None));
    rig.device.fail_open.store(true, Ordering::SeqCst);
    rig.send(Command::PlayTracks {
        tracks: three_levels(&dir, 4.0),
        index: 0,
    });
    rig.send(Command::PlayAt(QueueRow::now(2)));
    assert_eq!(state(&mut rig).queue_index, 2);
    // No row after the last.
    rig.send(Command::Next);
    assert_eq!(state(&mut rig).queue_index, 2);
    rig.send(Command::Previous);
    rig.send(Command::Previous);
    assert_eq!(state(&mut rig).queue_index, 0);
    rig.send(Command::Next);
    assert_eq!(state(&mut rig).queue_index, 1);
    rig.device.fail_open.store(false, Ordering::SeqCst);
    rig.run_ms(3_000);
    let s = state(&mut rig);
    assert!(s.playing);
    assert_eq!(s.queue_index, 1);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Stop while the player waits for a device to play on ends the wait.
#[test]
fn stop_ends_the_wait_for_a_device() {
    let dir = temp_dir("stop-no-device");
    let mut rig = Rig::new(config(None));
    rig.device.fail_open.store(true, Ordering::SeqCst);
    rig.send(Command::PlayTracks {
        tracks: three_levels(&dir, 4.0),
        index: 1,
    });
    assert!(!rig.core.idle(), "waits for a device");
    rig.send(Command::Stop);
    assert!(rig.core.idle(), "still waits");
    rig.device.fail_open.store(false, Ordering::SeqCst);
    rig.run_ms(5_000);
    let s = state(&mut rig);
    assert!(!s.playing);
    assert_eq!((s.queue_index, s.position_ms), (1, 0));
    assert!(rig.out.iter().all(|v| *v == 0.0), "music from nowhere");
    rig.send(Command::Play);
    rig.run_ms(500);
    assert!(state(&mut rig).playing);
    let _ = std::fs::remove_dir_all(&dir);
}

/// (d1b) A file opened before the scan found it (a file opened from Finder at launch, say):
/// when the library arrives with it, the temporary track becomes the library's track in place
/// (the queue, its row, the position and the playing stay) and the listen in progress is
/// written under the library's id, as one listen from its real start. A file outside the
/// library stays temporary and writes nothing.
#[test]
fn an_opened_file_turns_into_its_library_track_when_the_scan_finds_it() {
    let dir = temp_dir("adopt");
    let data = dir.join("data");
    let inside = dir.join("inside.flac");
    write_flac(&inside, RATE, &level(L2, 6.0, RATE));
    let outside = dir.join("outside.flac");
    write_flac(&outside, RATE, &level(L1, 2.0, RATE));
    let mut rig = Rig::new(config(Some(data)));
    rig.send(Command::OpenFiles(vec![inside.clone(), outside.clone()]));
    let s = state(&mut rig);
    assert!(s.track.as_ref().unwrap().id.0.starts_with("ext:"), "{s:?}");
    assert!(s.playing);
    rig.run_ms(2_000);
    let before = state(&mut rig);
    assert!(before.position_ms >= 1_500, "{}", before.position_ms);

    let in_library = lj_core::Track::from_tags(
        inside.clone(),
        lj_core::TagInfo {
            title: Some("Inside".into()),
            duration_ms: 6_000,
            ..Default::default()
        },
        std::fs::metadata(&inside).unwrap().len(),
        0,
    );
    rig.send(Command::SetLibrary(std::sync::Arc::from(vec![
        in_library.clone()
    ])));
    let s = state(&mut rig);
    assert_eq!(s.track.as_ref().unwrap().id, in_library.id, "{s:?}");
    assert_eq!(s.queue.len(), 2);
    assert_eq!(s.queue_index, 0);
    assert_eq!(s.queue[0].id, in_library.id);
    assert!(
        s.queue[1].id.0.starts_with("ext:"),
        "the outside file stays temporary"
    );
    assert!(s.playing);
    assert!(
        s.position_ms >= before.position_ms,
        "{} after {}: the track went on, not over",
        s.position_ms,
        before.position_ms
    );
    // The rest of it, then the outside file through.
    rig.run_ms(4_000 + 2_600);
    rig.send(Command::Shutdown);
    let events = rig.core.history().unwrap().history().all_events().unwrap();
    assert_eq!(events.len(), 1, "{events:#?}");
    let e = &events[0];
    assert_eq!(e.track_id.as_str(), in_library.id.0);
    assert!(e.completed && !e.skipped, "{e:?}");
    // From its real start: the two seconds before the scan are in it.
    assert!(e.listened_ms.unwrap() >= 5_400, "{e:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// (d1c) The same for a file outside the library that was copied into it: its track becomes the
/// copy's once the library holds it, and goes on playing without a break.
#[test]
fn an_opened_file_turns_into_the_copy_added_to_the_library() {
    let dir = temp_dir("added");
    let outside = dir.join("outside.flac");
    write_flac(&outside, RATE, &level(L2, 6.0, RATE));
    let mut rig = Rig::new(config(Some(dir.join("data"))));
    rig.send(Command::OpenFiles(vec![outside.clone()]));
    rig.run_ms(2_000);
    let before = state(&mut rig);
    let copy = dir.join("music").join("outside (2).flac");
    std::fs::create_dir_all(copy.parent().unwrap()).unwrap();
    std::fs::copy(&outside, &copy).unwrap();
    rig.send(Command::FileAdded {
        from: outside.clone(),
        to: copy.clone(),
    });
    let s = state(&mut rig);
    assert!(
        s.track.as_ref().unwrap().id.0.starts_with("ext:"),
        "not before the library has it"
    );
    let track = lj_core::Track::from_tags(
        copy.clone(),
        lj_core::TagInfo {
            duration_ms: 6_000,
            ..Default::default()
        },
        std::fs::metadata(&copy).unwrap().len(),
        0,
    );
    rig.send(Command::SetLibrary(std::sync::Arc::from(vec![
        track.clone()
    ])));
    let s = state(&mut rig);
    assert_eq!(s.track.as_ref().unwrap().id, track.id, "{s:?}");
    assert!(s.playing && s.position_ms >= before.position_ms, "{s:?}");
    // It ends when the file ends: nothing was started over. The original is not needed.
    std::fs::remove_file(&outside).unwrap();
    rig.run_ms(4_600);
    assert!(!state(&mut rig).playing);
    rig.send(Command::Shutdown);
    let events = rig.core.history().unwrap().history().all_events().unwrap();
    assert_eq!(events.len(), 1, "{events:#?}");
    assert_eq!(events[0].track_id.as_str(), track.id.0);
    assert!(events[0].completed, "{:?}", events[0]);
    assert!(events[0].listened_ms.unwrap() >= 5_400, "{:?}", events[0]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// (d2) The privacy switch: with history off nothing is written, not even the listen that was
/// under way when it went off; turned on mid-track, that play is still left out and recording
/// starts with the next one. Clearing empties the log and keeps the play under way out of it.
#[test]
fn history_switch_off_writes_nothing() {
    let dir = temp_dir("history-gate");
    let data = dir.join("data");
    let tracks = three_levels(&dir, 4.0);
    let mut rig = Rig::new(config(Some(data.clone())));
    rig.send(Command::SetHistoryEnabled(false));
    rig.send(Command::PlayTracks {
        tracks: tracks.clone(),
        index: 0,
    });
    // One plays through with history off; two starts.
    rig.run_ms(4_000 + 1_000);
    // On mid-way through two: two is not counted; three is.
    rig.send(Command::SetHistoryEnabled(true));
    rig.run_ms(3_500 + 4_200);
    rig.send(Command::Stop);
    rig.run_ms(1_500);
    let events = rig.core.history().unwrap().history().all_events().unwrap();
    let ids: Vec<&str> = events.iter().map(|e| e.track_id.as_str()).collect();
    assert_eq!(ids, vec!["id:three"], "{events:#?}");
    let log = data.join("listening_history.log");
    let lines_before = std::fs::read_to_string(&log).unwrap_or_default();

    // Off again while a track plays: that listen is dropped, the file does not change.
    rig.send(Command::PlayTracks {
        tracks: tracks.clone(),
        index: 0,
    });
    rig.run_ms(2_000);
    rig.send(Command::SetHistoryEnabled(false));
    rig.run_ms(4_000);
    rig.send(Command::Stop);
    rig.run_ms(1_500);
    assert_eq!(
        std::fs::read_to_string(&log).unwrap_or_default(),
        lines_before
    );

    // Cleared: the log is empty and the play under way stays out of it.
    rig.send(Command::SetHistoryEnabled(true));
    rig.send(Command::PlayTracks {
        tracks: tracks.clone(),
        index: 0,
    });
    rig.run_ms(1_000);
    rig.send(Command::ClearHistory(1));
    rig.run_ms(4_000);
    rig.send(Command::Shutdown);
    let events = rig.core.history().unwrap().history().all_events().unwrap();
    let ids: Vec<&str> = events.iter().map(|e| e.track_id.as_str()).collect();
    assert!(!ids.contains(&"id:one"), "{events:#?}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A clearing the history refuses (a file of it busy) reaches the window as refused, with the
/// number it was asked with, and the log keeps its listens; one that clears says so.
#[test]
fn a_refused_clear_history_is_reported_to_the_window() {
    let dir = temp_dir("history-clear-refused");
    let data = dir.join("data");
    std::fs::create_dir_all(&data).unwrap();
    // A folder where the held listens' file goes: neither removed as a file nor emptied.
    let held = data.join(lj_player::history::HELD_LISTENS_FILE);
    std::fs::create_dir(&held).unwrap();
    let tracks = three_levels(&dir, 1.0);
    let mut rig = Rig::new(config(Some(data.clone())));
    rig.send(Command::PlayTracks {
        tracks: tracks[..1].to_vec(),
        index: 0,
    });
    rig.run_ms(1_000 + 1_500);
    let listens = || listens_on_disk(&data);
    assert_eq!(listens(), 1);
    assert_eq!(state(&mut rig).history_clearing, None);

    rig.send(Command::ClearHistory(7));
    assert_eq!(
        state(&mut rig).history_clearing,
        Some(lj_player::HistoryClearing {
            request: 7,
            outcome: lj_player::ClearOutcome::Refused
        })
    );
    assert_eq!(listens(), 1, "a refused clearing keeps the listens");

    std::fs::remove_dir(&held).unwrap();
    rig.send(Command::ClearHistory(8));
    assert_eq!(
        state(&mut rig).history_clearing,
        Some(lj_player::HistoryClearing {
            request: 8,
            outcome: lj_player::ClearOutcome::Cleared
        })
    );
    assert_eq!(listens(), 0);
    rig.send(Command::Shutdown);
    let _ = std::fs::remove_dir_all(&dir);
}

/// How many listens the log in `data` holds, read from disk.
fn listens_on_disk(data: &std::path::Path) -> usize {
    lj_history::history::ListeningHistory::new(lj_history::files::FileHistoryStore::in_directory(
        data,
    ))
    .all_events()
    .unwrap()
    .len()
}

/// A file's error is not the sound device's: another device taking over leaves it to be told.
#[test]
fn a_changed_device_keeps_the_error_of_a_file() {
    let dir = temp_dir("device-file-error");
    let tracks = three_levels(&dir, 20.0);
    let garbage = dir.join("garbage.flac");
    std::fs::write(&garbage, b"fLaC this is not audio at all, only words").unwrap();
    let mut rig = Rig::new(config(None));
    rig.send(Command::PlayTracks {
        tracks: vec![track(&garbage, "garbage", 1_000), tracks[0].clone()],
        index: 0,
    });
    rig.run_ms(1_000);
    let before = state(&mut rig);
    assert!(before.playing);
    let file = before.failed_file.expect("the file");
    assert_eq!(file.title, "garbage");
    let error = before.last_error.expect("the file's error");
    assert!(error.starts_with("garbage"), "{error}");

    let opened = rig.device.opened.lock().unwrap().len();
    rig.device
        .events
        .lock()
        .unwrap()
        .push_back(OutputEvent::DeviceLost("unplugged".into()));
    rig.core.tick();
    assert_eq!(rig.device.opened.lock().unwrap().len(), opened + 1);
    let after = state(&mut rig);
    assert!(after.playing);
    assert!(
        after.last_error.is_some_and(|e| e.starts_with("garbage")),
        "the file's error went with the device"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// (e) The queue goes round by itself and the same file breaks again: a new failure to tell of,
/// though nobody pressed anything and the words are the same. Within one play it is one failure,
/// and another sound device taking over does not make it a second one.
#[test]
fn a_file_that_breaks_again_later_is_a_new_failure() {
    let dir = temp_dir("fails-again");
    let good = three_levels(&dir, 4.0);
    let breaks = dir.join("breaks.flac");
    write_flac(&breaks, RATE, &level(13_107, 2.0, RATE));
    let mut rig = Rig::with_factory(
        config(None),
        PcmFormat {
            sample_rate: RATE,
            channels: 2,
        },
        std::sync::Arc::new(BreakingDecoders {
            after_frames: 24_000,
        }),
    );
    rig.send(Command::SetRepeat(RepeatMode::All));
    rig.send(Command::PlayTracks {
        tracks: vec![
            track(&breaks, "breaks", 2_000),
            good[0].clone(),
            good[1].clone(),
        ],
        index: 0,
    });
    // Half a second of the broken file, then the good ones' four each.
    rig.run_ms(1_500);
    let first = state(&mut rig);
    assert_eq!(first.queue_index, 1);
    assert!(first
        .last_error
        .as_deref()
        .is_some_and(|e| e.starts_with("breaks")));
    assert_eq!(first.file_failures, 1);

    rig.device
        .events
        .lock()
        .unwrap()
        .push_back(OutputEvent::DeviceLost("unplugged".into()));
    rig.core.tick();
    assert_eq!(state(&mut rig).file_failures, 1, "a device is no new play");

    // Round to the broken file again, and past it.
    rig.run_ms(8_500);
    let again = state(&mut rig);
    assert_eq!(again.queue_index, 1);
    assert_eq!(again.last_error, first.last_error);
    assert_eq!(again.file_failures, 2, "the second failure is told once");
    let _ = std::fs::remove_dir_all(&dir);
}

/// (e) A queue with nothing but broken files that repeats: it goes round for ever, and each file
/// is told of once, not at every round, until the listener starts something again.
#[test]
fn a_repeated_queue_of_broken_files_is_told_of_once() {
    let dir = temp_dir("all-broken");
    let mut files = Vec::new();
    for name in ["breaks-a", "breaks-b"] {
        let path = dir.join(format!("{name}.flac"));
        write_flac(&path, RATE, &level(13_107, 2.0, RATE));
        files.push(track(&path, name, 2_000));
    }
    for (mode, after_frames) in [
        (RepeatMode::One, 0),
        (RepeatMode::One, 24_000),
        (RepeatMode::All, 0),
        (RepeatMode::All, 24_000),
    ] {
        let mut rig = Rig::with_factory(
            config(None),
            PcmFormat {
                sample_rate: RATE,
                channels: 2,
            },
            std::sync::Arc::new(BreakingDecoders { after_frames }),
        );
        rig.send(Command::SetRepeat(mode));
        let play = Command::PlayTracks {
            tracks: files.clone(),
            index: 0,
        };
        rig.send(play.clone());
        rig.run_ms(1_500);
        let told = state(&mut rig);
        let most = if mode == RepeatMode::One { 1 } else { 2 };
        assert!((1..=most).contains(&told.file_failures), "{mode:?}");
        rig.run_ms(10_000);
        let later = state(&mut rig);
        assert_eq!(later.file_failures, told.file_failures, "{mode:?}");
        assert_eq!(later.last_error, told.last_error, "{mode:?}");

        rig.send(play);
        rig.run_ms(1_500);
        assert!(state(&mut rig).file_failures > later.file_failures);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// How many songs failed goes with the failure told of: a whole queue that is gone, songs
/// that break halfway, one alone, and one again once another song has played.
#[test]
fn the_songs_that_failed_in_a_row_are_counted() {
    let dir = temp_dir("failed-songs");
    let good = three_levels(&dir, 1.0);
    let gone = |name: &str| track(&dir.join(format!("{name}.flac")), name, 1_000);
    let breaks = |name: &str| {
        let path = dir.join(format!("{name}.flac"));
        write_flac(&path, RATE, &level(13_107, 2.0, RATE));
        track(&path, name, 2_000)
    };
    let after = |tracks: Vec<TrackDescriptor>| {
        let mut rig = Rig::with_factory(
            config(None),
            PcmFormat {
                sample_rate: RATE,
                channels: 2,
            },
            std::sync::Arc::new(BreakingDecoders {
                after_frames: 24_000,
            }),
        );
        rig.send(Command::PlayTracks { tracks, index: 0 });
        // Each new failure told of, with its count.
        let mut told = Vec::new();
        for _ in 0..400 {
            rig.render_block();
            let s = state(&mut rig);
            if s.last_error.is_some() && told.len() < s.file_failures as usize {
                told.push(s.failed_songs);
            }
        }
        told
    };
    assert_eq!(after(vec![gone("a"), gone("b"), gone("c")]), [3]);
    assert_eq!(after(vec![gone("a"), good[0].clone()]), [1]);
    assert_eq!(after(vec![breaks("breaks-a"), breaks("breaks-b")]), [2]);
    assert_eq!(
        after(vec![
            breaks("breaks-a"),
            good[0].clone(),
            good[1].clone(),
            breaks("breaks-b"),
        ]),
        [1, 1]
    );

    // Files opened from outside: those that cannot be read, and with them one that will not play.
    let mut rig = Rig::new(config(None));
    let missing = |name: &str| dir.join(name);
    rig.send(Command::OpenFiles(vec![missing("x.mp3")]));
    assert_eq!(state(&mut rig).failed_songs, 1);
    rig.send(Command::OpenFiles(vec![missing("x.mp3"), missing("y.mp3")]));
    assert_eq!(state(&mut rig).failed_songs, 2);
    let _ = std::fs::remove_dir_all(&dir);
}

/// (e) A file that will not open and one whose decoder fails halfway are passed over with an
/// error the window shows; a file cut short plays what it has. The queue goes on.
#[test]
fn broken_files_are_skipped_with_an_error() {
    let dir = temp_dir("broken");
    let tracks = three_levels(&dir, 0.6);
    let garbage = dir.join("garbage.flac");
    std::fs::write(&garbage, b"fLaC this is not audio at all, only words").unwrap();
    let cut = dir.join("cut.flac");
    let whole = flac_bytes(RATE, &level(16_384, 2.0, RATE));
    std::fs::write(&cut, &whole[..whole.len() / 2 + 7]).unwrap();
    let breaks = dir.join("breaks.flac");
    write_flac(&breaks, RATE, &level(13_107, 2.0, RATE));
    let queue = vec![
        tracks[0].clone(),
        track(&garbage, "garbage", 1_000),
        tracks[1].clone(),
        track(&cut, "cut", 2_000),
        track(&breaks, "breaks", 2_000),
        tracks[2].clone(),
    ];
    let mut rig = Rig::with_factory(
        config(None),
        PcmFormat {
            sample_rate: RATE,
            channels: 2,
        },
        std::sync::Arc::new(BreakingDecoders {
            after_frames: 24_000,
        }),
    );
    rig.send(Command::PlayTracks {
        tracks: queue,
        index: 0,
    });
    let mut errors = Vec::new();
    for _ in 0..250 {
        rig.render_block();
        if let Some(e) = state(&mut rig).last_error {
            if errors.last() != Some(&e) {
                errors.push(e);
            }
        }
    }
    let heard = level_sequence(&rig.out, 1024, 3);
    assert_eq!(heard, vec![0.1, 0.2, 0.5, 0.4, 0.3], "{errors:?}");
    assert!(
        errors.iter().any(|e| e.starts_with("garbage")),
        "{errors:?}"
    );
    assert!(
        errors
            .iter()
            .any(|e| e.starts_with("breaks") && e.contains("broken frame")),
        "{errors:?}"
    );
    // The cut file played its first half, about a second.
    let half = rig
        .out
        .chunks(2)
        .filter(|f| (f[0] - 0.5).abs() < 0.001)
        .count();
    assert!((40_000..=50_000).contains(&half), "{half}");
    // The broken one played its 0.5 s.
    let broken = rig
        .out
        .chunks(2)
        .filter(|f| (f[0] - 0.4).abs() < 0.001)
        .count();
    assert!((22_000..=24_000).contains(&broken), "{broken}");
    assert!(state(&mut rig).playing || state(&mut rig).queue_index == 5);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Deleted tracks leave the queue (`retainQueue`): the others first, the playing one as if it
/// ended, so the next one plays and is none of them.
#[test]
fn deleted_tracks_leave_the_queue_and_the_playing_one_ends() {
    let dir = temp_dir("remove-tracks");
    let mut tracks = three_levels(&dir, 2.0);
    let four = dir.join("four.flac");
    write_flac(&four, RATE, &level(L1, 2.0, RATE));
    tracks.push(track(&four, "four", 2_000));
    let mut rig = Rig::new(config(None));
    rig.send(Command::PlayTracks {
        tracks: tracks.clone(),
        index: 1,
    });
    rig.run_ms(300);
    let gone: std::collections::HashSet<_> = [
        tracks[0].id.clone(),
        tracks[1].id.clone(),
        tracks[2].id.clone(),
    ]
    .into();
    rig.send(Command::RemoveTracks(gone));
    rig.run_ms(300);
    let s = state(&mut rig);
    let ids: Vec<_> = s.queue.iter().map(|t| t.id.0.clone()).collect();
    assert_eq!(ids, ["id:four"]);
    assert_eq!(s.track.as_ref().map(|t| t.id.0.as_str()), Some("id:four"));
    assert!(s.playing, "what plays next plays on");
    // Nothing of them left: an empty queue stops.
    rig.send(Command::RemoveTracks([tracks[3].id.clone()].into()));
    rig.run_ms(100);
    let s = state(&mut rig);
    assert!(s.queue.is_empty());
    assert!(s.track.is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

/// The song that repeats is another play each time it begins; a seek within it is not.
#[test]
fn a_song_that_begins_again_is_another_play() {
    let dir = temp_dir("play-number");
    let tracks = three_levels(&dir, 2.0);
    let mut rig = Rig::new(config(None));
    rig.send(Command::SetRepeat(RepeatMode::One));
    rig.send(Command::PlayTracks { tracks, index: 1 });
    rig.run_ms(500);
    let play = state(&mut rig).play_number;
    assert!(play.is_some());
    rig.send(Command::SeekTo(1_000));
    rig.run_ms(300);
    assert_eq!(state(&mut rig).play_number, play);
    rig.run_ms(1_500);
    let s = state(&mut rig);
    assert_eq!(s.queue_index, 1);
    assert!(s.play_number > play, "{:?} after {play:?}", s.play_number);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A file whose name is no Unicode (an old Latin-1 one) sounds, from the library and opened from
/// outside. macOS refuses such names.
#[cfg(target_os = "linux")]
#[test]
fn a_file_with_a_name_that_is_no_unicode_sounds() {
    use std::os::unix::ffi::OsStrExt;
    let dir = temp_dir("latin1");
    let path = dir.join(std::ffi::OsStr::from_bytes(b"caf\xe9.wav"));
    write_wav(&path, RATE, &level(L2, 3.0, RATE));
    let song = lj_core::Track::from_tags(path.clone(), Default::default(), 1, 0);
    let play = Command::PlayTracks {
        tracks: vec![TrackDescriptor::from(&song)],
        index: 0,
    };
    for command in [play, Command::OpenFiles(vec![path])] {
        let mut rig = Rig::new(config(None));
        rig.send(command);
        let out = rig.run_ms(1_000);
        assert!(out.iter().any(|v| v.abs() > 0.01), "silent");
        assert_eq!(state(&mut rig).last_error, None);
    }
    let _ = std::fs::remove_dir_all(&dir);
}
