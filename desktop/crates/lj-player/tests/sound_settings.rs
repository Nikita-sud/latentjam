// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Settings → Sound's two switches through the player: volume normalization and smart crossfade.
//! Their defaults and their keeping are the phone's (AppSettings.kt: `normalizeVolume` and
//! `adaptiveCrossfade`, both off); files written here, no sound device anywhere.

mod common;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::*;
use lj_playback::adaptive_crossfade::{fitted_crossfade_ms, TransitionFit, TransitionFitSource};
use lj_player::loudness::NormalizationPhase;
use lj_player::{Command, PlayerState, SmartPlanner, SmartRequest, TrackDescriptor, TrackId};

fn state(rig: &mut Rig) -> PlayerState {
    rig.core.publish_now().clone()
}

/// `seconds` of a 1 kHz sine at `amplitude` on both channels.
fn sine(amplitude: f64, seconds: f64) -> Frames {
    (0..(seconds * f64::from(RATE)) as usize)
        .map(|i| {
            let v = amplitude
                * (2.0 * std::f64::consts::PI * 1000.0 * i as f64 / f64::from(RATE)).sin();
            let s = (v * 32767.0).round() as i16;
            [s, s]
        })
        .collect()
}

#[test]
fn both_switches_start_off_as_on_the_phone_and_are_kept() {
    let dir = temp_dir("sound-settings");
    let mut rig = Rig::new(config(Some(dir.clone())));
    let s = state(&mut rig);
    assert!(!s.normalize_volume, "normalizeVolume is off by default");
    assert!(!s.adaptive_crossfade, "adaptiveCrossfade is off by default");
    assert_eq!(s.normalization.phase, NormalizationPhase::Off);

    rig.send(Command::SetNormalizeVolume(true));
    rig.send(Command::SetAdaptiveCrossfade(true));
    let s = state(&mut rig);
    assert!(s.normalize_volume && s.adaptive_crossfade);
    drop(rig);

    // A new start reads them back.
    let mut rig = Rig::new(config(Some(dir.clone())));
    let s = state(&mut rig);
    assert!(s.normalize_volume && s.adaptive_crossfade);
    rig.send(Command::SetNormalizeVolume(false));
    drop(rig);
    let mut rig = Rig::new(config(Some(dir.clone())));
    let s = state(&mut rig);
    assert!(!s.normalize_volume && s.adaptive_crossfade);
    // A file from before the switches existed: both off.
    let saved = dir.join(lj_player::persist::FILE_NAME);
    std::fs::write(&saved, r#"{"version":1,"crossfade_seconds":4}"#).unwrap();
    drop(rig);
    let mut rig = Rig::new(config(Some(dir.clone())));
    let s = state(&mut rig);
    assert!(!s.normalize_volume && !s.adaptive_crossfade);
    assert_eq!(s.crossfade_seconds, 4);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Ticks the player (with real time for the measuring thread) until `done` holds.
fn until(rig: &mut Rig, what: &str, done: impl Fn(&mut Rig) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !done(rig) {
        assert!(Instant::now() < deadline, "{what}");
        std::thread::sleep(Duration::from_millis(5));
        rig.core.tick();
    }
}

/// A start with the drive of the saved song away: the song's measurement is kept, and is applied
/// when the drive is back and Play is pressed.
#[test]
fn a_measured_song_whose_drive_comes_back_has_its_gain_again() {
    let dir = temp_dir("normalize-away");
    let (data, drive, away) = (dir.join("data"), dir.join("drive"), dir.join("away"));
    std::fs::create_dir_all(&drive).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    let path = drive.join("loud.wav");
    write_wav(&path, RATE, &sine(0.5, 8.0));
    let mut rig = Rig::new(config(Some(data.clone())));
    rig.send(Command::SetNormalizeVolume(true));
    rig.send(Command::PlayTracks {
        tracks: vec![track(&path, "loud", 8_000)],
        index: 0,
    });
    rig.run_ms(500);
    until(&mut rig, "measured", |r| r.core.track_volumes().len() == 1);
    let gain = rig.core.track_volumes();
    rig.send(Command::Pause);
    rig.run_ms(500);
    rig.send(Command::Shutdown);
    drop(rig);

    std::fs::rename(&drive, &away).unwrap();
    let mut rig = Rig::new(config(Some(data)));
    until(&mut rig, "away", |r| {
        state(r).normalization.phase == NormalizationPhase::Unavailable
    });
    std::fs::rename(&away, &drive).unwrap();
    rig.send(Command::Play);
    rig.run_ms(500);
    assert_eq!(
        state(&mut rig).normalization.phase,
        NormalizationPhase::Ready
    );
    assert_eq!(rig.core.track_volumes(), gain);
    rig.send(Command::Shutdown);
    let _ = std::fs::remove_dir_all(&dir);
}

/// (b) With normalization on, the session gets each measured track's gain (the playing track's
/// and the next one's, measured as they come to play) and the loud track sounds turned down;
/// off, it gets none, and every track plays at 1.
#[test]
fn normalization_gives_the_session_each_track_s_gain_and_off_gives_none() {
    let dir = temp_dir("normalize");
    let mut tracks = Vec::new();
    for (name, amplitude) in [("loud", 0.5), ("medium", 0.25), ("quiet", 0.1)] {
        let path = dir.join(format!("{name}.wav"));
        write_wav(&path, RATE, &sine(amplitude, 4.0));
        tracks.push(track(&path, name, 4_000));
    }
    let mut rig = Rig::new(config(Some(dir.join("data"))));
    std::fs::create_dir_all(dir.join("data")).unwrap();
    rig.send(Command::PlayTracks {
        tracks: tracks.clone(),
        index: 0,
    });
    rig.run_ms(200);
    assert!(rig.core.track_volumes().is_empty(), "off: every track at 1");
    let peak = |out: &[f32]| out.iter().fold(0f32, |m, s| m.max(s.abs()));
    let before = peak(&rig.run_ms(500));
    assert!((before - 0.5).abs() < 0.01, "{before}");

    rig.send(Command::SetNormalizeVolume(true));
    until(&mut rig, "the playing and the next track measured", |r| {
        r.core.track_volumes().len() == 2
    });
    let id = |s: &str| TrackId(format!("id:{s}"));
    let v = rig.core.track_volumes();
    // A 1 kHz sine at x in two channels reads 20·log10(x) LUFS: 0.5 is -6.02 LUFS, down 7.98 dB
    // to -14 LUFS; 0.25 is -12.04, down 1.96 dB (IntegratedLoudness.normalizationVolume).
    assert!((v[&id("loud")] - 0.399).abs() < 0.01, "{v:?}");
    assert!((v[&id("medium")] - 0.798).abs() < 0.01, "{v:?}");
    let s = state(&mut rig);
    assert_eq!(s.normalization.phase, NormalizationPhase::Ready);
    assert!((s.normalization.reduction_db - 7.98).abs() < 0.1);
    // The playing track moves to its gain over 400 ms, then sounds turned down.
    rig.run_ms(500);
    let after = peak(&rig.run_ms(300));
    assert!((after - 0.5 * 0.399).abs() < 0.01, "{after}");

    // Off: the session holds no gain, and the track sounds at its own level again.
    rig.send(Command::SetNormalizeVolume(false));
    assert!(rig.core.track_volumes().is_empty());
    assert_eq!(state(&mut rig).normalization.phase, NormalizationPhase::Off);
    rig.run_ms(500);
    let back = peak(&rig.run_ms(300));
    assert!((back - 0.5).abs() < 0.01, "{back}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Seams asked about, as the SMART service's source records them.
#[derive(Clone, Default)]
struct Asked(Arc<Mutex<Vec<(TrackId, TrackId)>>>);

impl TransitionFitSource for Asked {
    fn fit(&mut self, from: &TrackId, to: &TrackId) -> Option<TransitionFit> {
        self.0.lock().unwrap().push((from.clone(), to.clone()));
        None
    }
}

struct FitPlanner(Asked);

impl SmartPlanner for FitPlanner {
    fn plan(&mut self, _request: SmartRequest) {}

    fn transition_fits(&self) -> Option<Box<dyn TransitionFitSource + Send>> {
        Some(Box::new(self.0.clone()))
    }
}

/// The last frame of `out` (left channel) at `level`: where the outgoing track last sounds alone.
fn last_alone(out: &[f32], level: f32) -> usize {
    out.iter()
        .step_by(2)
        .rposition(|&s| s == level)
        .expect("the outgoing track")
}

/// (c) Smart crossfade on: the seam is asked of SMART, and its fit sizes the overlap as
/// `fittedCrossfadeMs` prescribes; off, the plain slider.
#[test]
fn smart_crossfade_shortens_a_seam_by_its_fit_and_off_keeps_the_slider() {
    let dir = temp_dir("smart-crossfade");
    let a = dir.join("a.flac");
    let b = dir.join("b.flac");
    write_flac(&a, RATE, &level(16_384, 30.0, RATE));
    write_flac(&b, RATE, &level(8_192, 30.0, RATE));
    let tracks: Vec<TrackDescriptor> = vec![track(&a, "a", 30_000), track(&b, "b", 30_000)];
    let fit = TransitionFit {
        closeness: 0.3,
        energy_gap: Some(0.0),
    };
    let mut seam_end = Vec::new();
    for adaptive in [false, true] {
        let mut rig = Rig::new(config(None));
        let asked = Asked::default();
        rig.core
            .set_smart_planner(Box::new(FitPlanner(asked.clone())));
        rig.send(Command::SetCrossfadeSeconds(10));
        rig.send(Command::SetAdaptiveCrossfade(adaptive));
        rig.send(Command::PlayTracks {
            tracks: tracks.clone(),
            index: 0,
        });
        rig.run_ms(100);
        let asks = asked.0.lock().unwrap().clone();
        if adaptive {
            assert_eq!(asks, [(TrackId("id:a".into()), TrackId("id:b".into()))]);
        } else {
            assert!(asks.is_empty(), "{asks:?}");
        }
        // SMART's answer (as the service sends it), whether or not it was asked.
        rig.send(Command::TransitionFit {
            outgoing: TrackId("id:a".into()),
            incoming: TrackId("id:b".into()),
            fit: Some(fit),
        });
        rig.run_ms(32_000);
        seam_end.push(last_alone(&rig.out, 0.5));
    }
    // fitted_crossfade_ms(10 s, closeness 0.3) = 3 s: the overlap begins 7 s later than the
    // plain 10 s one.
    assert_eq!(fitted_crossfade_ms(10_000, Some(fit)), 3_000);
    assert_eq!(seam_end[1] - seam_end[0], 7 * RATE as usize);
    let _ = std::fs::remove_dir_all(&dir);
}
