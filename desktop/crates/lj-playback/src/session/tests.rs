// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Whole transitions rendered into buffers from synthetic PCM: no sound device, nothing audible.

use std::collections::HashMap;

use lj_core::{Decoder, PcmFormat, SeekWarmup};

use std::path::Path;

use super::*;
use crate::adaptive_crossfade::{fitted_crossfade_ms, TransitionFit, TransitionFitSource};
use crate::crossfade::{overlap_in_gain, overlap_knee, overlap_out_gain, soft_clip};
use crate::source::FnSource;
use crate::transport_fade::{TRANSPORT_FADE_IN_MS, TRANSPORT_FADE_OUT_MS};

const RATE: u64 = 48_000;
const SCALE: f32 = 16_777_216.0;

#[derive(Clone, Copy)]
pub(super) enum Signal {
    /// Frame f of the track sounds `(base + f) / 2^24` (exact in f32), the right channel negated.
    Ramp(u32),
    /// A constant level, both channels.
    Level(f32),
}

#[derive(Clone, Copy)]
pub(super) struct Spec {
    pub(super) frames: u64,
    pub(super) signal: Signal,
    /// Whether the opener tells the length (an overlap needs it).
    pub(super) known_length: bool,
    pub(super) fails: bool,
}

#[derive(Default)]
pub(super) struct TestOpener {
    pub(super) specs: HashMap<String, Spec>,
    opened: Vec<(String, i64)>,
    /// Sources opened and not yet dropped, wherever they are (a kept command, the renderer).
    live: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

/// A source that counts itself in [`TestOpener::live`] while it exists.
struct Counted {
    inner: Box<dyn PcmSource>,
    live: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

impl PcmSource for Counted {
    fn read(&mut self, out: &mut [f32]) -> usize {
        self.inner.read(out)
    }
    fn ended(&self) -> bool {
        self.inner.ended()
    }
}

impl Drop for Counted {
    fn drop(&mut self) {
        self.live.fetch_sub(1, Ordering::SeqCst);
    }
}

impl TestOpener {
    pub(super) fn with(mut self, id: &str, spec: Spec) -> TestOpener {
        self.specs.insert(id.to_string(), spec);
        self
    }
}

fn ramp(frames: u64, base: u32) -> Spec {
    Spec {
        frames,
        signal: Signal::Ramp(base),
        known_length: true,
        fails: false,
    }
}

pub(super) fn level(frames: u64, value: f32) -> Spec {
    Spec {
        frames,
        signal: Signal::Level(value),
        known_length: true,
        fails: false,
    }
}

fn sample_of(signal: Signal, frame: u64, channel: usize) -> f32 {
    match signal {
        Signal::Ramp(base) => {
            let value = (base as u64 + frame) as f32 / SCALE;
            if channel == 1 {
                -value
            } else {
                value
            }
        }
        Signal::Level(value) => value,
    }
}

impl SourceOpener for TestOpener {
    fn open(&mut self, track: &TrackDescriptor, start_ms: i64) -> lj_core::Result<OpenedSource> {
        let spec = *self
            .specs
            .get(&track.id.0)
            .ok_or_else(|| lj_core::Error::Decode("no such track".into()))?;
        if spec.fails {
            return Err(lj_core::Error::Unsupported("cannot decode".into()));
        }
        self.opened.push((track.id.0.clone(), start_ms));
        let start = (start_ms.max(0) as u64 * RATE / 1000).min(spec.frames);
        let signal = spec.signal;
        let source = FnSource::new(2, spec.frames - start, move |frame, channel| {
            sample_of(signal, start + frame, channel)
        });
        self.live.fetch_add(1, Ordering::SeqCst);
        let source = Counted {
            inner: Box::new(source),
            live: self.live.clone(),
        };
        Ok(OpenedSource {
            source: Box::new(source),
            pump: None,
            duration_ms: spec
                .known_length
                .then_some((spec.frames * 1000 / RATE) as i64),
            start_ms: (start * 1000 / RATE) as i64,
            link: None,
        })
    }
}

pub(super) fn config(equalizer: bool) -> SessionConfig {
    SessionConfig {
        format: PcmFormat {
            sample_rate: RATE as u32,
            channels: 2,
        },
        max_block_frames: 512,
        equalizer,
        ring_frames: 4096,
    }
}

pub(super) fn track(id: &str) -> TrackDescriptor {
    TrackDescriptor::titled(id, id)
}

/// Renders `frames` frames in blocks of `block` frames, polling the control side between blocks
/// as the player thread would. Returns the interleaved output.
pub(super) fn run<O: SourceOpener>(
    session: &mut PlaybackSession<O>,
    renderer: &mut SessionRenderer,
    frames: usize,
    block: usize,
) -> Vec<f32> {
    let mut out = Vec::with_capacity(frames * 2);
    let mut buffer = vec![0f32; block * 2];
    let mut done = 0;
    while done < frames {
        let count = block.min(frames - done);
        session.poll();
        renderer.render(&mut buffer[..count * 2]);
        out.extend_from_slice(&buffer[..count * 2]);
        done += count;
    }
    session.poll();
    out
}

pub(super) fn left(stereo: &[f32]) -> Vec<f32> {
    stereo.iter().step_by(2).copied().collect()
}

fn expected_ramp(base: u32, from: u64, count: u64) -> Vec<f32> {
    (from..from + count)
        .map(|f| sample_of(Signal::Ramp(base), f, 0))
        .collect()
}

#[test]
fn a_to_b_without_crossfade_joins_sample_after_sample() {
    let opener = TestOpener::default()
        .with("a", ramp(4_801, 0))
        .with("b", ramp(3_000, 1_000_000));
    let (mut session, mut renderer) = PlaybackSession::new(opener, config(false));
    session.play(vec![track("a"), track("b")], 0);
    let stereo = run(&mut session, &mut renderer, 9_000, 333);
    for pair in stereo.as_chunks::<2>().0 {
        assert_eq!(pair[1], -pair[0]);
    }
    let out = left(&stereo);
    let mut expected = expected_ramp(0, 0, 4_801);
    expected.extend(expected_ramp(1_000_000, 0, 3_000));
    expected.resize(9_000, 0.0);
    assert_eq!(out, expected);
    // The end of the queue: silence, nothing playing, the last row still the current index.
    let now = session.now_playing();
    assert!(!now.is_playing);
    assert_eq!(now.queue_index, 1);
    assert!(!session.status().sounding());
    assert_eq!(session.status().underrun_frames(), 0);
    assert_eq!(session.status().dropped_events(), 0);
}

#[test]
fn the_join_survives_any_block_size() {
    for block in [1usize, 7, 48, 511, 512, 513, 2_000] {
        let opener = TestOpener::default()
            .with("a", ramp(1_234, 0))
            .with("b", ramp(777, 500_000));
        let (mut session, mut renderer) = PlaybackSession::new(opener, config(false));
        session.play(vec![track("a"), track("b")], 0);
        let out = left(&run(&mut session, &mut renderer, 2_100, block));
        let mut expected = expected_ramp(0, 0, 1_234);
        expected.extend(expected_ramp(500_000, 0, 777));
        expected.resize(2_100, 0.0);
        assert_eq!(out, expected, "block {block}");
    }
}

#[test]
fn the_advance_is_announced_as_an_automatic_start() {
    let opener = TestOpener::default()
        .with("a", ramp(1_000, 0))
        .with("b", ramp(48_000, 0));
    let (mut session, mut renderer) = PlaybackSession::new(opener, config(false));
    session.play(vec![track("a"), track("b")], 0);
    run(&mut session, &mut renderer, 10, 10);
    let first = session.now_playing().playback_start.unwrap();
    assert_eq!(first.cause, Some(StartCause::UserPick));
    assert_eq!(first.track_id.0, "a");
    run(&mut session, &mut renderer, 2_000, 100);
    let now = session.now_playing();
    assert_eq!(now.queue_index, 1);
    let second = now.playback_start.unwrap();
    assert_eq!(second.cause, Some(StartCause::AutoAdvance));
    assert_eq!(second.sequence, first.sequence + 1);
    // 2 010 frames rendered, the last 1 010 of them b's: 21 ms in.
    assert_eq!(session.position_ms(), 21);
}

#[test]
fn the_equalizer_at_rest_only_delays() {
    let opener = TestOpener::default()
        .with("a", ramp(2_000, 0))
        .with("b", ramp(2_000, 3_000_000));
    let (mut session, mut renderer) = PlaybackSession::new(opener, config(true));
    let latency = renderer.latency_frames();
    assert_eq!(latency, 240);
    session.play(vec![track("a"), track("b")], 0);
    let out = left(&run(&mut session, &mut renderer, 4_600, 256));
    let mut expected = vec![0f32; latency];
    expected.extend(expected_ramp(0, 0, 2_000));
    expected.extend(expected_ramp(3_000_000, 0, 2_000));
    expected.resize(4_600, 0.0);
    let worst = out
        .iter()
        .zip(&expected)
        .map(|(a, b)| (a - b).abs())
        .fold(0f32, f32::max);
    assert!(worst <= 1e-6, "worst {worst}");
}

#[test]
fn a_crossfade_overlaps_with_the_equal_power_curves_at_the_right_frame() {
    // 3 s each, slider 1 s: overlap_length_ms gives min(1000, 3000/3, 3000/3) = 1000 ms.
    let opener = TestOpener::default()
        .with("a", level(144_000, 0.5))
        .with("b", level(144_000, 0.4));
    let (mut session, mut renderer) = PlaybackSession::new(opener, config(false));
    session.set_crossfade_seconds(1);
    session.play(vec![track("a"), track("b")], 0);
    let out = left(&run(&mut session, &mut renderer, 300_000, 480));
    let overlap = 48_000usize;
    let begins = 144_000 - overlap;
    assert!(out[..begins].iter().all(|&s| s == 0.5));
    for k in 0..overlap {
        let p = k as f32 / overlap as f32;
        let out_curve = overlap_out_gain(p);
        let in_curve = overlap_in_gain(p);
        let expected = soft_clip(
            0.5 * out_curve + 0.4 * in_curve,
            overlap_knee(4.0 * out_curve * in_curve),
        );
        assert_eq!(out[begins + k], expected, "overlap frame {k}");
    }
    // Then b alone to its end, which comes 2 s after the overlap: 5 s in all.
    let ends = 144_000 + 144_000 - overlap;
    assert!(out[144_000..ends].iter().all(|&s| s == 0.4));
    assert!(out[ends..].iter().all(|&s| s == 0.0));
    // The middle sums the powers: no dip.
    let middle = out[begins + overlap / 2];
    assert!(
        (middle - (0.5f32 * 0.5 + 0.4 * 0.4).sqrt() * 1.0).abs() < 0.07,
        "{middle}"
    );
    assert_eq!(session.now_playing().queue_index, 1);
}

/// A fit source that only records what it was asked, as the player's asks the SMART thread.
#[derive(Clone, Default)]
struct AskedFits(std::sync::Arc<std::sync::Mutex<Vec<(String, String)>>>);

impl TransitionFitSource for AskedFits {
    fn fit(&mut self, from: &TrackId, to: &TrackId) -> Option<TransitionFit> {
        self.0.lock().unwrap().push((from.0.clone(), to.0.clone()));
        None
    }
}

/// Where the overlap of `a` (0.5) into `b` (0.4) begins in `out`'s left channel: the first
/// frame after which the output is no longer `a` alone.
fn overlap_start(out: &[f32]) -> usize {
    out.iter().position(|&s| s != 0.5).expect("the seam") - 1
}

#[test]
fn smart_crossfade_sizes_a_seam_by_its_fit_and_off_keeps_the_slider() {
    // 30 s each, slider 10 s: a plain seam overlaps min(10 s, a third of either track) = 10 s.
    let frames = 1_440_000u64;
    let fit = TransitionFit {
        closeness: 0.3,
        energy_gap: Some(0.0),
    };
    for adaptive in [false, true] {
        let opener = TestOpener::default()
            .with("a", level(frames, 0.5))
            .with("b", level(frames, 0.4));
        let (mut session, mut renderer) = PlaybackSession::new(opener, config(false));
        let asked = AskedFits::default();
        session.set_transition_fits(Box::new(asked.clone()));
        session.set_crossfade_seconds(10);
        session.set_adaptive_crossfade(adaptive);
        assert_eq!(session.adaptive_crossfade(), adaptive);
        session.play(vec![track("a"), track("b")], 0);
        let mut out = left(&run(&mut session, &mut renderer, 4_800, 480));
        let asks = asked.0.lock().unwrap().clone();
        if adaptive {
            // The seam a → b is asked about once, when b is queued behind a; until the answer
            // lands it keeps the slider, as on the phone.
            assert_eq!(asks, [("a".to_string(), "b".to_string())]);
            session.transition_fit_arrived(&TrackId("a".into()), &TrackId("b".into()), Some(fit));
        } else {
            assert!(asks.is_empty(), "{asks:?}");
            // An answer while off changes nothing.
            session.transition_fit_arrived(&TrackId("a".into()), &TrackId("b".into()), Some(fit));
        }
        out.extend(left(&run(
            &mut session,
            &mut renderer,
            frames as usize,
            480,
        )));
        // fitted_crossfade_ms(10 000, closeness 0.3) = 30 % of the slider: 3 s; off, 10 s.
        let overlap_ms = if adaptive {
            fitted_crossfade_ms(10_000, Some(fit))
        } else {
            10_000
        };
        assert_eq!(overlap_ms, if adaptive { 3_000 } else { 10_000 });
        let begins = frames as usize - overlap_ms as usize * 48;
        assert_eq!(overlap_start(&out), begins, "adaptive {adaptive}");
        assert_eq!(session.now_playing().queue_index, 1);
    }
}

#[test]
fn an_album_seam_is_not_crossfaded() {
    let mut a = track("a");
    let mut b = track("b");
    for (t, n) in [(&mut a, 1), (&mut b, 2)] {
        t.album = Some("Live".into());
        t.artist = Some("Band".into());
        t.track_number = Some(n);
    }
    let opener = TestOpener::default()
        .with("a", ramp(144_000, 0))
        .with("b", ramp(144_000, 2_000_000));
    let (mut session, mut renderer) = PlaybackSession::new(opener, config(false));
    session.set_crossfade_seconds(5);
    session.play(vec![a, b], 0);
    let out = left(&run(&mut session, &mut renderer, 288_000, 1_000));
    let mut expected = expected_ramp(0, 0, 144_000);
    expected.extend(expected_ramp(2_000_000, 0, 144_000));
    assert_eq!(out, expected);
}

/// New tags for the songs of the queue: nothing is opened again unless they change the seam.
#[test]
fn fresh_tags_open_nothing_again_but_the_song_whose_seam_they_change() {
    let opener = TestOpener::default()
        .with("a", ramp(144_000, 0))
        .with("b", ramp(144_000, 2_000_000));
    let (mut session, mut renderer) = PlaybackSession::new(opener, config(false));
    session.set_crossfade_seconds(1);
    session.play(vec![track("a"), track("b")], 0);
    let mut out = left(&run(&mut session, &mut renderer, 48_000, 480));
    let mut fresh = vec![track("a"), track("b")];
    fresh[0].title = Some("A new title".into());
    session.refresh_tracks(fresh.clone());
    assert_eq!(session.queue(), fresh);
    assert_eq!(session.position_ms(), 1_000);
    assert_eq!(session.opener_mut().opened.len(), 2);
    // Other rows are no fresh tags.
    session.refresh_tracks(vec![track("b"), track("a")]);
    assert_eq!(session.queue(), fresh);
    // Two songs of an album in order: no crossfade between them.
    for (t, n) in fresh.iter_mut().zip(1..) {
        t.album = Some("Live".into());
        t.artist = Some("Band".into());
        t.track_number = Some(n);
    }
    session.refresh_tracks(fresh);
    assert_eq!(session.opener_mut().opened.len(), 3);
    out.extend(left(&run(&mut session, &mut renderer, 240_000, 480)));
    let mut expected = expected_ramp(0, 0, 144_000);
    expected.extend(expected_ramp(2_000_000, 0, 144_000));
    assert_eq!(out, expected);
}

#[test]
fn a_track_of_unknown_length_joins_without_an_overlap() {
    let mut spec = ramp(10_000, 0);
    spec.known_length = false;
    let opener = TestOpener::default()
        .with("a", spec)
        .with("b", ramp(10_000, 4_000_000));
    let (mut session, mut renderer) = PlaybackSession::new(opener, config(false));
    session.set_crossfade_seconds(3);
    session.play(vec![track("a"), track("b")], 0);
    let out = left(&run(&mut session, &mut renderer, 20_000, 700));
    let mut expected = expected_ramp(0, 0, 10_000);
    expected.extend(expected_ramp(4_000_000, 0, 10_000));
    assert_eq!(out, expected);
}

#[test]
fn a_pause_fades_out_holds_its_place_and_a_resume_fades_back_in() {
    let opener = TestOpener::default().with("a", level(480_000, 0.5));
    let (mut session, mut renderer) = PlaybackSession::new(opener, config(false));
    session.play(vec![track("a")], 0);
    run(&mut session, &mut renderer, 48_000, 480);
    session.pause();
    let fade_out = left(&run(&mut session, &mut renderer, 48_000, 480));
    let out_frames = (TRANSPORT_FADE_OUT_MS as usize) * 48;
    // Falls without a step back up, reaches silence at 160 ms and stays there.
    for pair in fade_out[..out_frames].windows(2) {
        assert!(pair[1] <= pair[0] + 1e-7, "{pair:?}");
    }
    assert!(fade_out[0] > 0.49);
    assert!(fade_out[out_frames / 2] > 0.3 && fade_out[out_frames / 2] < 0.4);
    assert!(fade_out[out_frames..].iter().all(|&s| s == 0.0));
    let paused_at = session.position_ms();
    assert_eq!(paused_at, 1_160);
    run(&mut session, &mut renderer, 96_000, 480);
    assert_eq!(session.position_ms(), paused_at);
    assert!(!session.status().sounding());
    session.resume();
    let fade_in = left(&run(&mut session, &mut renderer, 48_000, 480));
    let in_frames = (TRANSPORT_FADE_IN_MS as usize) * 48;
    for pair in fade_in[..in_frames].windows(2) {
        assert!(pair[1] + 1e-7 >= pair[0]);
    }
    assert!(fade_in[0] < 0.01);
    assert!(fade_in[in_frames..].iter().all(|&s| s == 0.5));
    assert_eq!(session.position_ms(), paused_at + 1_000);
}

#[test]
fn a_seek_leaves_over_60_ms_and_lands_on_the_new_place_over_100_ms() {
    let opener = TestOpener::default().with("a", ramp(480_000, 0));
    let (mut session, mut renderer) = PlaybackSession::new(opener, config(false));
    session.play(vec![track("a")], 0);
    run(&mut session, &mut renderer, 4_800, 480);
    session.seek_to(5_000);
    let out = left(&run(&mut session, &mut renderer, 20_000, 480));
    let out_frames = 60 * 48;
    let in_frames = 100 * 48;
    // The old place goes on under the fade-out, then the new place (frame 240 000) comes in.
    let old = expected_ramp(0, 4_800, out_frames as u64);
    for (k, (&got, &plain)) in out[..out_frames].iter().zip(&old).enumerate() {
        assert!(got <= plain && got >= 0.0, "fade-out frame {k}");
    }
    assert!(out[out_frames - 1] < old[out_frames - 1] * 0.05);
    let new = expected_ramp(0, 240_000, (20_000 - out_frames) as u64);
    let arriving = &out[out_frames..];
    for (k, (&got, &plain)) in arriving.iter().zip(&new).enumerate() {
        if k < in_frames {
            assert!(got <= plain + 1e-9, "fade-in frame {k}");
        } else {
            assert_eq!(got, plain, "after the fade, frame {k}");
        }
    }
    assert_eq!(
        session.position_ms(),
        5_000 + (20_000 - out_frames as i64) * 1000 / 48_000
    );
    assert_eq!(
        session.opener_mut().opened,
        vec![("a".into(), 0), ("a".into(), 5_000)]
    );
}

#[test]
fn next_by_hand_fades_150_ms_out_and_150_ms_in() {
    let opener = TestOpener::default()
        .with("a", level(480_000, 0.5))
        .with("b", level(480_000, 0.25));
    let (mut session, mut renderer) = PlaybackSession::new(opener, config(false));
    session.play(vec![track("a"), track("b")], 0);
    run(&mut session, &mut renderer, 4_800, 480);
    assert!(session.skip_next());
    let out = left(&run(&mut session, &mut renderer, 24_000, 480));
    let leave = 150 * 48;
    assert!(out[..leave].iter().all(|&s| (0.0..=0.5).contains(&s)));
    assert!(out[leave - 1] < 0.01);
    assert!(out[leave..2 * leave]
        .iter()
        .all(|&s| (0.0..=0.25).contains(&s)));
    assert!(out[2 * leave..].iter().all(|&s| s == 0.25));
    let now = session.now_playing();
    assert_eq!(now.queue_index, 1);
    assert_eq!(
        now.playback_start.unwrap().cause,
        Some(StartCause::SkipNext)
    );
}

/// A change by hand made so late that the track ends, or its crossfade is due, before the sound
/// has left: the track asked for plays, not first the one behind it, and the session names it.
#[test]
fn a_change_by_hand_at_the_very_end_of_a_track_lands_where_it_was_asked_to() {
    type Change = fn(&mut PlaybackSession<TestOpener>);
    let next: Change = |s| assert!(s.skip_next());
    let back: Change = |s| s.seek_to(200);
    let next_then_pause: Change = |s| {
        assert!(s.skip_next());
        s.pause();
        s.resume();
    };
    let twice: Change = |s| {
        assert!(s.skip_next());
        s.previous();
        assert!(s.skip_next());
    };
    let tracks = ["a", "b", "c", "d"];
    for crossfade in [0, 1] {
        for (what, change, row) in [
            ("next", next, 1),
            ("a seek back", back, 0),
            ("next, pause, play", next_then_pause, 1),
            ("next twice", twice, 1),
        ] {
            for (rows, before_ms) in [(4, 30), (4, 1), (row + 1, 30)] {
                let what = format!("{what}, {crossfade} s, {rows} rows, {before_ms} ms before");
                let opener = tracks
                    .iter()
                    .enumerate()
                    .fold(TestOpener::default(), |o, (i, id)| {
                        o.with(id, level(144_000, 0.1 * (i + 1) as f32))
                    });
                let (mut session, mut renderer) = PlaybackSession::new(opener, config(false));
                session.set_crossfade_seconds(crossfade);
                session.play(tracks[..rows].iter().map(|id| track(id)).collect(), 0);
                // The last row has no crossfade into the next one.
                let seam = if rows > 1 { crossfade as usize } else { 0 };
                let until = 144_000 - seam * 48_000 - before_ms * 48;
                run(&mut session, &mut renderer, until, 48);
                change(&mut session);
                let out = run(&mut session, &mut renderer, 14_400, 48);
                // One more block than the fades need: fade out, silence, and the row asked for.
                let heard = left(&out);
                assert!(
                    (heard[14_399] - 0.1 * (row + 1) as f32).abs() < 1e-6,
                    "{what}: {}",
                    heard[14_399]
                );
                let now = session.now_playing_without_queue();
                assert!(now.is_playing, "{what}");
                assert_eq!(
                    (now.queue_index, now.track.map(|t| t.id.0)),
                    (row as i32, Some(tracks[row].to_string())),
                    "{what}"
                );
                let from = if row == 0 { 200 } else { 0 };
                assert!(
                    (from + 100..=from + 300).contains(&now.position_ms),
                    "{what}: {}",
                    now.position_ms
                );
            }
        }
    }
}

/// Another song chosen while paused, or while the pause still fades: it plays.
#[test]
fn a_song_chosen_while_paused_plays() {
    type Choice = fn(&mut PlaybackSession<TestOpener>);
    let choices: [(&str, Choice); 3] = [
        ("a row", |s| s.play_at(1)),
        ("a queue", |s| s.play(vec![track("x"), track("b")], 1)),
        ("a row after a seek and a Next at rest", |s| {
            s.seek_to(100);
            assert!(s.skip_next());
            s.play_at(1);
        }),
    ];
    for (what, choose) in choices {
        for paused_ms in [0, 40, 159, 160, 161, 1_000] {
            for parked in [false, true] {
                let what = format!("{what}, {paused_ms} ms after the pause, parked {parked}");
                let opener = TestOpener::default()
                    .with("a", level(480_000, 0.5))
                    .with("b", level(480_000, 0.25))
                    .with("x", level(480_000, 0.75));
                let (mut session, mut renderer) = PlaybackSession::new(opener, config(false));
                session.play(vec![track("a"), track("b")], 0);
                run(&mut session, &mut renderer, 48_000, 48);
                session.pause();
                run(&mut session, &mut renderer, paused_ms * 48, 48);
                if parked && paused_ms > 160 {
                    session.park();
                }
                choose(&mut session);
                session.unpark();
                let heard = left(&run(&mut session, &mut renderer, 24_000, 48));
                // No click: from the level it had, in steps no larger than the fades'.
                let first = if paused_ms == 0 { 0.5 } else { heard[0] };
                assert!((heard[0] - first).abs() < 0.01, "{what}: {}", heard[0]);
                assert!(
                    heard.windows(2).all(|w| (w[1] - w[0]).abs() < 0.001),
                    "{what}: a click"
                );
                assert_eq!(heard[23_999], 0.25, "{what}");
                let now = session.now_playing_without_queue();
                assert!(now.is_playing, "{what}");
                assert_eq!(now.queue_index, 1, "{what}");
                assert!(now.position_ms >= 300, "{what}: {}", now.position_ms);
                let start = now.playback_start.expect("a start");
                assert_eq!(
                    (start.track_id.0.as_str(), start.cause),
                    ("b", Some(StartCause::UserPick)),
                    "{what}"
                );
            }
        }
    }
}

/// An opener during whose work the device goes on taking blocks, as with a slow disk.
pub(super) struct SlowOpener {
    pub(super) inner: TestOpener,
    pub(super) device: Arc<std::sync::Mutex<Option<SessionRenderer>>>,
    pub(super) heard: Arc<std::sync::Mutex<Vec<f32>>>,
}

impl SourceOpener for SlowOpener {
    fn open(&mut self, track: &TrackDescriptor, start_ms: i64) -> lj_core::Result<OpenedSource> {
        if let Some(renderer) = self.device.lock().unwrap().as_mut() {
            let mut block = [0f32; 96];
            for _ in 0..200 {
                renderer.render(&mut block);
                self.heard.lock().unwrap().extend_from_slice(&block);
            }
        }
        self.inner.open(track, start_ms)
    }
}

/// The song paused does not come back while the one chosen in its place opens.
#[test]
fn a_song_chosen_while_paused_opens_in_silence() {
    let device = Arc::new(std::sync::Mutex::new(None));
    let heard = Arc::new(std::sync::Mutex::new(Vec::new()));
    let opener = SlowOpener {
        inner: TestOpener::default()
            .with("a", level(480_000, 0.5))
            .with("b", level(480_000, 0.25)),
        device: device.clone(),
        heard: heard.clone(),
    };
    let (mut session, renderer) = PlaybackSession::new(opener, config(false));
    session.play(vec![track("a"), track("b")], 0);
    *device.lock().unwrap() = Some(renderer);
    let render = |frames: usize| {
        let mut out = vec![0f32; frames * 2];
        for block in out.chunks_mut(96) {
            device.lock().unwrap().as_mut().unwrap().render(block);
        }
        out
    };
    render(4_800);
    session.pause();
    render(48_000);
    heard.lock().unwrap().clear();
    session.play_at(1);
    let meanwhile = heard.lock().unwrap().clone();
    assert!(!meanwhile.is_empty());
    assert!(
        meanwhile.iter().all(|s| *s == 0.0),
        "the old song came back"
    );
    assert_eq!(render(24_000).last(), Some(&0.25));
}

/// Pause, a change, and Play, each before the one before it has faded: the pause stays silent
/// at the new place, and Play goes on from there.
#[test]
fn a_change_while_a_pause_fades_is_made_and_play_goes_on_from_it() {
    for (next, row) in [(false, 0), (true, 1)] {
        for wait_ms in [0, 30, 59, 60, 150, 170, 1_000] {
            let what = format!("next {next}, Play {wait_ms} ms after");
            let opener = TestOpener::default()
                .with("a", level(480_000, 0.5))
                .with("b", level(480_000, 0.25));
            let (mut session, mut renderer) = PlaybackSession::new(opener, config(false));
            session.play(vec![track("a"), track("b")], 0);
            run(&mut session, &mut renderer, 48_000, 48);
            session.pause();
            run(&mut session, &mut renderer, 20 * 48, 48);
            if next {
                assert!(session.skip_next());
            } else {
                session.seek_to(5_000);
            }
            let quiet = left(&run(&mut session, &mut renderer, wait_ms * 48, 48));
            assert!(
                quiet.windows(2).all(|w| w[1] <= w[0]),
                "{what}: the sound came back"
            );
            assert!(!session.is_playing());
            session.resume();
            let heard = left(&run(&mut session, &mut renderer, 24_000, 48));
            assert!(
                heard.windows(2).all(|w| (w[1] - w[0]).abs() < 0.001),
                "{what}: a click"
            );
            assert_eq!(heard[23_999], if next { 0.25 } else { 0.5 }, "{what}");
            let now = session.now_playing_without_queue();
            assert_eq!((now.is_playing, now.queue_index), (true, row), "{what}");
            let from = if next { 0 } else { 5_000 };
            assert!(
                (from + 300..=from + 500).contains(&now.position_ms),
                "{what}: {}",
                now.position_ms
            );
        }
    }
}

#[test]
fn previous_restarts_after_three_seconds_and_goes_back_before() {
    let opener = TestOpener::default()
        .with("a", ramp(480_000, 0))
        .with("b", ramp(480_000, 1_000_000));
    let (mut session, mut renderer) = PlaybackSession::new(opener, config(false));
    session.play(vec![track("a"), track("b")], 1);
    run(&mut session, &mut renderer, 4 * 48_000, 4_800);
    session.previous();
    run(&mut session, &mut renderer, 9_600, 480);
    assert_eq!(session.now_playing().queue_index, 1);
    assert!(session.position_ms() < 200);
    session.previous();
    run(&mut session, &mut renderer, 9_600, 480);
    let now = session.now_playing();
    assert_eq!(now.queue_index, 0);
    assert_eq!(
        now.playback_start.unwrap().cause,
        Some(StartCause::SkipPrevious)
    );
}

#[test]
fn repeat_one_loops_the_track_gaplessly() {
    let opener = TestOpener::default().with("a", ramp(1_000, 7));
    let (mut session, mut renderer) = PlaybackSession::new(opener, config(false));
    session.set_repeat_mode(RepeatMode::One);
    session.play(vec![track("a")], 0);
    let out = left(&run(&mut session, &mut renderer, 3_500, 300));
    let one = expected_ramp(7, 0, 1_000);
    let expected: Vec<f32> = one.iter().cycle().take(3_500).copied().collect();
    assert_eq!(out, expected);
    let start = session.now_playing().playback_start.unwrap();
    assert_eq!(start.cause, Some(StartCause::Repeat));
    assert_eq!(start.sequence, 4);
}

/// As on the phone: a track that follows itself starts at its first sample, not under its own end.
#[test]
fn a_track_never_crossfades_into_itself() {
    for (repeat, rows) in [
        (RepeatMode::One, 1),
        (RepeatMode::All, 1),
        (RepeatMode::Off, 4),
    ] {
        let opener = TestOpener::default().with("a", ramp(48_000, 7));
        let (mut session, mut renderer) = PlaybackSession::new(opener, config(false));
        session.set_crossfade_seconds(1);
        session.set_repeat_mode(repeat);
        session.play(vec![track("a"); rows], 0);
        let out = left(&run(&mut session, &mut renderer, 144_000, 480));
        let one = expected_ramp(7, 0, 48_000);
        let expected: Vec<f32> = one.iter().cycle().take(144_000).copied().collect();
        assert!(out == expected, "{repeat:?}");
    }
}

#[test]
fn repeat_all_wraps_to_the_first_row() {
    let opener = TestOpener::default()
        .with("a", ramp(500, 0))
        .with("b", ramp(300, 900_000));
    let (mut session, mut renderer) = PlaybackSession::new(opener, config(false));
    session.set_repeat_mode(RepeatMode::All);
    session.play(vec![track("a"), track("b")], 0);
    let out = left(&run(&mut session, &mut renderer, 1_700, 64));
    let mut expected = Vec::new();
    for _ in 0..3 {
        expected.extend(expected_ramp(0, 0, 500));
        expected.extend(expected_ramp(900_000, 0, 300));
    }
    expected.truncate(1_700);
    assert_eq!(out, expected);
}

#[test]
fn repeat_off_at_the_end_stops_and_play_again_restarts() {
    let opener = TestOpener::default().with("a", ramp(500, 0));
    let (mut session, mut renderer) = PlaybackSession::new(opener, config(false));
    session.play(vec![track("a")], 0);
    let out = left(&run(&mut session, &mut renderer, 1_000, 100));
    assert!(out[500..].iter().all(|&s| s == 0.0));
    assert!(!session.is_playing());
    assert!(!session.skip_next());
    session.resume();
    let again = left(&run(&mut session, &mut renderer, 500, 100));
    assert_eq!(again, expected_ramp(0, 0, 500));
}

#[test]
fn the_sleep_timer_s_end_of_track_queues_nothing_after_it() {
    let opener = TestOpener::default()
        .with("a", ramp(500, 0))
        .with("b", ramp(500, 1_000));
    let (mut session, mut renderer) = PlaybackSession::new(opener, config(false));
    session.play(vec![track("a"), track("b")], 0);
    session.set_finishing_current_track(true);
    let out = left(&run(&mut session, &mut renderer, 1_000, 100));
    assert_eq!(&out[..500], &expected_ramp(0, 0, 500)[..]);
    assert!(out[500..].iter().all(|&s| s == 0.0));
    assert!(!session.is_playing());
}

#[test]
fn a_track_that_will_not_open_is_reported_and_passed_over() {
    let mut broken = ramp(500, 0);
    broken.fails = true;
    let opener = TestOpener::default()
        .with("x", broken)
        .with("a", ramp(500, 0));
    let (mut session, mut renderer) = PlaybackSession::new(opener, config(false));
    session.play(vec![track("x"), track("a")], 0);
    let out = left(&run(&mut session, &mut renderer, 500, 100));
    assert_eq!(out, expected_ramp(0, 0, 500));
    let failures = session.take_failures();
    assert_eq!(failures.len(), 1);
    assert_eq!(failures[0].track_id.0, "x");
    assert!(failures[0].unsupported_format);
}

#[test]
fn normalisation_gain_applies_and_moves_over_400_ms() {
    let opener = TestOpener::default().with("a", level(480_000, 0.5));
    let (mut session, mut renderer) = PlaybackSession::new(opener, config(false));
    session.set_track_volumes(HashMap::from([(TrackId("a".into()), 0.5)]));
    session.play(vec![track("a")], 0);
    let before = left(&run(&mut session, &mut renderer, 4_800, 480));
    assert!(before.iter().all(|&s| s == 0.25));
    session.set_track_volumes(HashMap::from([(TrackId("a".into()), 1.0)]));
    let ramp_out = left(&run(&mut session, &mut renderer, 48_000, 480));
    // dB-linear from 0.5 to 1 over 400 ms: halfway is 0.5 · 2^0.5 · 0.5.
    let half = ramp_out[200 * 48];
    assert!(
        (half - 0.5 * std::f32::consts::SQRT_2 * 0.5).abs() < 0.002,
        "{half}"
    );
    assert!(ramp_out[400 * 48..].iter().all(|&s| s == 0.5));
    for pair in ramp_out.windows(2) {
        assert!(pair[1] >= pair[0]);
    }
}

/// Normalisation switched off while one song goes out under the next: both follow.
#[test]
fn a_gain_changed_during_an_overlap_reaches_the_song_that_leaves() {
    let opener = TestOpener::default()
        .with("a", level(480_000, 0.5))
        .with("b", level(480_000, 0.0));
    let (mut session, mut renderer) = PlaybackSession::new(opener, config(false));
    session.set_track_volumes(HashMap::from([(TrackId("a".into()), 0.5)]));
    session.set_crossfade_seconds(3);
    session.play(vec![track("a"), track("b")], 0);
    let overlap = 3 * 48_000usize;
    let before = left(&run(&mut session, &mut renderer, 336_000 + 24_000, 480));
    assert_eq!(session.now_playing().queue_index, 1);
    let heard = |k: usize, gain: f32| {
        let p = k as f32 / overlap as f32;
        let (out, into) = (overlap_out_gain(p), overlap_in_gain(p));
        soft_clip(0.5 * gain * out, overlap_knee(4.0 * out * into))
    };
    assert!((before[336_000 + 12_000] - heard(12_000, 0.5)).abs() < 1e-6);
    session.set_track_volumes(HashMap::new());
    let after = left(&run(&mut session, &mut renderer, 48_000, 480));
    for k in (24_000..48_000).step_by(100) {
        let want = heard(24_000 + k, 1.0);
        assert!((after[k] - want).abs() < 1e-6, "{k}: {} {want}", after[k]);
    }
}

/// The next song is measured while the one before it plays: it begins at its gain, with no slide.
#[test]
fn a_gain_that_comes_before_the_song_sounds_is_there_from_its_first_sample() {
    for crossfade in [0, 1] {
        let opener = TestOpener::default()
            .with("a", level(96_000, 0.5))
            .with("b", level(480_000, 0.5));
        let (mut session, mut renderer) = PlaybackSession::new(opener, config(false));
        session.set_crossfade_seconds(crossfade);
        session.play(vec![track("a"), track("b")], 0);
        run(&mut session, &mut renderer, 4_800, 480);
        session.set_track_volumes(HashMap::from([(TrackId("b".into()), 0.5)]));
        let out = left(&run(&mut session, &mut renderer, 144_000, 480));
        // From the end of a on, b alone.
        assert!(out[91_200..].iter().all(|&s| s == 0.25), "{crossfade}");
    }
}

/// A change of the queue or a setting that leaves the next song the next one leaves it open: a
/// join sample after sample would break with a second opening.
#[test]
fn the_next_song_stays_open_while_it_stays_the_next() {
    let opener = TestOpener::default()
        .with("a", ramp(48_000, 0))
        .with("b", ramp(48_000, 1_000_000))
        .with("c", ramp(48_000, 2_000_000));
    let (mut session, mut renderer) = PlaybackSession::new(opener, config(false));
    session.play(vec![track("a"), track("b")], 0);
    let mut out = left(&run(&mut session, &mut renderer, 4_800, 480));
    session.edit_queue(vec![track("a"), track("b"), track("c")], 0);
    session.set_repeat_mode(RepeatMode::All);
    // A row before the playing one: every row is another.
    session.edit_queue(vec![track("c"), track("a"), track("b")], 1);
    assert_eq!(session.opener_mut().opened.len(), 2);
    out.extend(left(&run(&mut session, &mut renderer, 72_000, 480)));
    assert_eq!(session.now_playing().queue_index, 2);
    let mut expected = expected_ramp(0, 0, 48_000);
    expected.extend(expected_ramp(1_000_000, 0, 28_800));
    assert_eq!(out, expected);
    // Its file written anew: opened again.
    let before = session.opener_mut().opened.len();
    session.reread(|t| t.id.0 == "c");
    assert_eq!(session.opener_mut().opened.len(), before + 1);
}

#[test]
fn the_volume_scales_the_output_after_a_one_block_ramp() {
    let opener = TestOpener::default().with("a", level(480_000, 0.5));
    let (mut session, mut renderer) = PlaybackSession::new(opener, config(false));
    session.play(vec![track("a")], 0);
    run(&mut session, &mut renderer, 1_000, 1_000);
    session.set_volume(0.5);
    let out = left(&run(&mut session, &mut renderer, 2_000, 1_000));
    assert!((out[0] - 0.5 * (1.0 - 0.5 / 1000.0)).abs() < 1e-6);
    assert!(out[999] == 0.25 && out[1_000..].iter().all(|&s| s == 0.25));
}

/// Set with the stream asleep after the last song, the volume is there from the next one's first
/// sample: a ramp from the old one would let it in loud.
#[test]
fn a_volume_set_after_the_queue_ended_is_there_from_the_first_sample() {
    let opener = TestOpener::default().with("a", level(48_000, 0.5));
    let (mut session, mut renderer) = PlaybackSession::new(opener, config(false));
    session.play(vec![track("a")], 0);
    run(&mut session, &mut renderer, 60_000, 480);
    session.poll();
    assert!(!session.is_playing());
    session.set_volume(0.1);
    session.play(vec![track("a")], 0);
    let out = left(&run(&mut session, &mut renderer, 960, 480));
    assert!(out.iter().all(|s| (s - 0.05).abs() < 1e-6), "{}", out[0]);
}

#[test]
fn a_render_call_bigger_than_the_block_is_cut_up() {
    let opener = TestOpener::default().with("a", ramp(10_000, 0));
    let (mut session, mut renderer) = PlaybackSession::new(opener, config(false));
    session.play(vec![track("a")], 0);
    let out = left(&run(&mut session, &mut renderer, 10_000, 3_333));
    assert_eq!(out, expected_ramp(0, 0, 10_000));
}

struct FakeDecoder {
    frames: u64,
    position: u64,
}

impl Decoder for FakeDecoder {
    fn format(&self) -> PcmFormat {
        PcmFormat {
            sample_rate: RATE as u32,
            channels: 2,
        }
    }
    fn duration_ms(&self) -> Option<u64> {
        Some(self.frames * 1000 / RATE)
    }
    fn read(&mut self, out: &mut Vec<f32>) -> lj_core::Result<usize> {
        out.clear();
        let count = 1_152.min(self.frames - self.position);
        for f in self.position..self.position + count {
            let value = f as f32 / SCALE;
            out.push(value);
            out.push(-value);
        }
        self.position += count;
        Ok(count as usize)
    }
    fn seek(&mut self, ms: u64) -> lj_core::Result<u64> {
        self.position = (ms * RATE / 1000).min(self.frames);
        Ok(self.position * 1000 / RATE)
    }
}

/// A decoder that notes the warm-up in force at each seek.
struct NotingDecoder {
    inner: FakeDecoder,
    warmup: SeekWarmup,
    seeks: std::sync::Arc<std::sync::Mutex<Vec<SeekWarmup>>>,
}

impl Decoder for NotingDecoder {
    fn format(&self) -> PcmFormat {
        self.inner.format()
    }
    fn duration_ms(&self) -> Option<u64> {
        self.inner.duration_ms()
    }
    fn read(&mut self, out: &mut Vec<f32>) -> lj_core::Result<usize> {
        self.inner.read(out)
    }
    fn seek(&mut self, ms: u64) -> lj_core::Result<u64> {
        self.seeks.lock().unwrap().push(self.warmup);
        self.inner.seek(ms)
    }
    fn set_seek_warmup(&mut self, warmup: SeekWarmup) {
        self.warmup = warmup;
    }
}

struct NotingFactory(std::sync::Arc<std::sync::Mutex<Vec<SeekWarmup>>>);

impl DecoderFactory for NotingFactory {
    fn open(&self, _path: &Path) -> lj_core::Result<Box<dyn Decoder>> {
        Ok(Box::new(NotingDecoder {
            inner: FakeDecoder {
                frames: 20_000,
                position: 0,
            },
            warmup: SeekWarmup::default(),
            seeks: self.0.clone(),
        }))
    }
}

#[test]
fn playback_seeks_with_the_full_warm_up() {
    let seeks = std::sync::Arc::default();
    let mut opener = DecoderOpener {
        factory: NotingFactory(std::sync::Arc::clone(&seeks)),
        format: PcmFormat {
            sample_rate: RATE as u32,
            channels: 2,
        },
        ring_frames: 3_000,
    };
    let mut row = track("a");
    row.audio_uri = Some("a".into());
    assert_eq!(opener.open(&row, 100).unwrap().start_ms, 100);
    assert_eq!(*seeks.lock().unwrap(), [SeekWarmup::Full]);
}

#[test]
fn a_decoder_feeds_the_audio_thread_through_its_ring() {
    let decoder = FakeDecoder {
        frames: 20_000,
        position: 0,
    };
    let format = PcmFormat {
        sample_rate: RATE as u32,
        channels: 2,
    };
    let (mut pump, mut source) = DecoderPump::new(Box::new(decoder), format, 3_000).unwrap();
    let mut out = Vec::new();
    let mut buffer = [0f32; 2 * 700];
    while !source.ended() {
        pump.pump();
        let got = source.read(&mut buffer);
        out.extend_from_slice(&buffer[..got]);
    }
    assert!(pump.done());
    assert_eq!(out.len(), 40_000);
    assert_eq!(left(&out), expected_ramp(0, 0, 20_000));
}

#[test]
fn a_late_decoder_is_an_underrun_in_silence_not_the_end() {
    let decoder = FakeDecoder {
        frames: 5_000,
        position: 0,
    };
    let format = PcmFormat {
        sample_rate: RATE as u32,
        channels: 2,
    };
    let (_pump, mut source) = DecoderPump::new(Box::new(decoder), format, 1_000).unwrap();
    let mut buffer = [1f32; 8];
    assert_eq!(source.read(&mut buffer), 0);
    assert!(!source.ended());
}

#[test]
fn a_decoder_of_another_format_is_refused() {
    let decoder = FakeDecoder {
        frames: 10,
        position: 0,
    };
    let other = PcmFormat {
        sample_rate: 44_100,
        channels: 2,
    };
    assert!(DecoderPump::new(Box::new(decoder), other, 100).is_err());
}

#[test]
fn the_renderer_runs_on_its_own_thread() {
    let opener = TestOpener::default()
        .with("a", ramp(30_000, 0))
        .with("b", ramp(30_000, 5_000_000));
    let (mut session, mut renderer) = PlaybackSession::new(opener, config(true));
    session.play(vec![track("a"), track("b")], 0);
    session.poll();
    let audio = std::thread::spawn(move || {
        let mut out = vec![0f32; 2 * 70_000];
        for block in out.chunks_mut(2 * 500) {
            renderer.render(block);
            std::thread::yield_now();
        }
        out
    });
    while !audio.is_finished() {
        session.poll();
        std::thread::yield_now();
    }
    let out = left(&audio.join().unwrap());
    let latency = 240;
    let mut expected = vec![0f32; latency];
    expected.extend(expected_ramp(0, 0, 30_000));
    expected.extend(expected_ramp(5_000_000, 0, 30_000));
    expected.resize(70_000, 0.0);
    let worst = out
        .iter()
        .zip(&expected)
        .map(|(a, b)| (a - b).abs())
        .fold(0f32, f32::max);
    assert!(worst <= 1e-6, "worst {worst}");
    session.poll();
    assert!(!session.is_playing());
}

/// What a listener does at rest: seeks, settings that choose the next track again, more seeks.
fn changes_at_rest(session: &mut PlaybackSession<TestOpener>, crossfade: i32) {
    for k in 0..40 {
        session.seek_to(1_000 + k * 100);
    }
    session.set_repeat_mode(RepeatMode::All);
    session.set_crossfade_seconds(2);
    session.set_adaptive_crossfade(true);
    session.set_repeat_mode(RepeatMode::Off);
    session.set_adaptive_crossfade(false);
    session.set_crossfade_seconds(crossfade);
    session.set_volume(0.5);
    session.edit_queue(vec![track("a"), track("b")], 0);
    for k in 0..40 {
        session.seek_to(8_000 + k * 10);
    }
}

#[test]
fn parked_changes_wait_on_this_side_and_drop_the_decks_they_replace() {
    let opener = TestOpener::default()
        .with("a", ramp(480_000, 0))
        .with("b", ramp(480_000, 1_000_000));
    let live = opener.live.clone();
    let (mut session, mut renderer) = PlaybackSession::new(opener, config(false));
    session.play(vec![track("a"), track("b")], 0);
    run(&mut session, &mut renderer, 4_800, 480);
    session.pause();
    run(&mut session, &mut renderer, 48_000, 480);
    assert!(!session.status().sounding());
    // The renderer holds a and the queued b.
    assert_eq!(live.load(Ordering::SeqCst), 2);
    session.park();
    assert!(session.parked());
    changes_at_rest(&mut session, 0);
    for _ in 0..10 {
        session.poll();
    }
    // 80 seeks opened a and the b behind it each, the crossfade set and unset a b each: 164
    // decks (the other changes leave the seam to b as it is). Kept: the
    // last place of a and the b behind it, as two commands, beside the two the renderer holds.
    assert_eq!(session.opener_mut().opened.len(), 2 + 80 * 2 + 2);
    assert_eq!(session.held_commands(), 2);
    assert_eq!(live.load(Ordering::SeqCst), 4);
    // Nothing reached the renderer: rendering now (it is not called while parked) changes nothing.
    assert_eq!(session.position_ms(), 8_390);

    session.unpark();
    assert_eq!(session.held_commands(), 0);
    session.resume();
    let out = left(&run(&mut session, &mut renderer, 24_000, 480));
    // From the last place asked, in from silence over the resume's fade, then exactly the track.
    let from = 8_390 * 48;
    let expected = expected_ramp(0, from, 24_000);
    let in_frames = (TRANSPORT_FADE_IN_MS as usize) * 48;
    assert!(out[0] < expected[0] * 0.05, "{} of {}", out[0], expected[0]);
    for (k, (&got, &plain)) in out.iter().zip(&expected).enumerate() {
        if k < in_frames {
            assert!(got <= plain + 1e-9, "fade-in frame {k}");
        } else {
            assert!(
                (got - plain * 0.5).abs() <= 1e-6,
                "frame {k}: {got} vs {plain}"
            );
        }
    }
    // The renderer handed back what it held: the playing deck and the queued one are left.
    assert_eq!(live.load(Ordering::SeqCst), 2);
}

#[test]
fn what_is_kept_while_parked_plays_as_if_the_renderer_had_heard_each_change() {
    // Gapless (no crossfade at the end) and an overlap (1 s): the queued track survives.
    for crossfade in [0, 1] {
        let outputs: Vec<Vec<f32>> = [false, true]
            .into_iter()
            .map(|parked| {
                let opener = TestOpener::default()
                    .with("a", level(480_000, 0.5))
                    .with("b", level(480_000, 0.25));
                let (mut session, mut renderer) = PlaybackSession::new(opener, config(true));
                session.play(vec![track("a"), track("b")], 0);
                run(&mut session, &mut renderer, 4_800, 480);
                session.pause();
                run(&mut session, &mut renderer, 48_000, 480);
                if parked {
                    session.park();
                    changes_at_rest(&mut session, crossfade);
                    session.unpark();
                } else {
                    // The stream running at rest, as before: the renderer hears each change.
                    changes_at_rest(&mut session, crossfade);
                    run(&mut session, &mut renderer, 24_000, 480);
                }
                session.resume();
                // a from 8.39 s to its end at 10 s, then b.
                let out = left(&run(&mut session, &mut renderer, 192_000, 480));
                assert_eq!(session.now_playing().queue_index, 1);
                out
            })
            .collect();
        let first = outputs[0].iter().zip(&outputs[1]).position(|(a, b)| a != b);
        assert_eq!(first, None, "crossfade {crossfade}: the outputs part");
        let out = &outputs[1];
        let a_end = (10_000 - 8_390) * 48;
        let fade = (TRANSPORT_FADE_IN_MS as usize) * 48 + 240;
        // Never a gap: sound from the end of the fade-in to past the seam.
        assert!(out[fade..a_end + 48_000].iter().all(|&s| s > 0.1));
        // At half volume: a is 0.25, b 0.125; a blend is neither.
        let between = out[fade..]
            .iter()
            .filter(|&&s| (s - 0.25).abs() > 0.005 && (s - 0.125).abs() > 0.005)
            .count();
        if crossfade == 0 {
            assert_eq!(between, 0, "a gapless seam has no blend");
        } else {
            assert!(between > 40_000, "{between} frames of overlap");
        }
    }
}

#[test]
fn a_start_or_a_stop_while_parked_makes_everything_kept_before_it_moot() {
    let opener = TestOpener::default()
        .with("a", ramp(480_000, 0))
        .with("b", ramp(480_000, 1_000_000));
    let live = opener.live.clone();
    let (mut session, mut renderer) = PlaybackSession::new(opener, config(false));
    session.play(vec![track("a"), track("b")], 0);
    run(&mut session, &mut renderer, 4_800, 480);
    session.pause();
    run(&mut session, &mut renderer, 48_000, 480);
    session.park();
    session.seek_to(3_000);
    session.set_repeat_mode(RepeatMode::All);
    assert_eq!(session.held_commands(), 2);
    session.stop();
    assert_eq!(session.held_commands(), 1);
    // The renderer's a and b; the kept Stop holds nothing.
    assert_eq!(live.load(Ordering::SeqCst), 2);
    session.play_at(1);
    // A start: its deck and the one queued behind it (repeat all: a).
    assert_eq!(session.held_commands(), 2);
    assert_eq!(live.load(Ordering::SeqCst), 4);
    session.unpark();
    let out = left(&run(&mut session, &mut renderer, 4_800, 480));
    assert_eq!(out, expected_ramp(1_000_000, 0, 4_800));
    assert_eq!(live.load(Ordering::SeqCst), 2);
}

#[test]
fn a_seek_into_the_crossfade_shortens_it_to_what_is_left() {
    let opener = TestOpener::default()
        .with("a", level(30 * 48_000, 0.5))
        .with("b", level(30 * 48_000, 0.4));
    let (mut session, mut renderer) = PlaybackSession::new(opener, config(false));
    session.set_crossfade_seconds(10);
    session.play(vec![track("a"), track("b")], 0);
    run(&mut session, &mut renderer, 48_000, 480);
    session.seek_to(29_000);
    let out = left(&run(&mut session, &mut renderer, 96_000, 480));
    // The first had one second left: by now the second is alone, at its full level.
    assert!((out[95_999] - 0.4).abs() < 1e-6, "{}", out[95_999]);
}
