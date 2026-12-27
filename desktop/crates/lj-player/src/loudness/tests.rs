// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Synthetic tones written here (no sound device, no music of anyone's): the scan, the file of
//! measurements and the normalizer's choice of what to measure.

use std::f64::consts::PI;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use super::*;

const RATE: u32 = 48_000;

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "lj-loudness-test-{}-{name}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A 16-bit WAV of a 1 kHz sine at `amplitude` on `channels` channels.
fn tone(path: &Path, channels: u16, amplitude: f64, seconds: f64) {
    let frames = (seconds * f64::from(RATE)) as usize;
    let data = (frames * usize::from(channels) * 2) as u32;
    let mut b = Vec::with_capacity(44 + data as usize);
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + data).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&channels.to_le_bytes());
    b.extend_from_slice(&RATE.to_le_bytes());
    b.extend_from_slice(&(RATE * u32::from(channels) * 2).to_le_bytes());
    b.extend_from_slice(&(channels * 2).to_le_bytes());
    b.extend_from_slice(&16u16.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&data.to_le_bytes());
    for i in 0..frames {
        let v = amplitude * (2.0 * PI * 1000.0 * i as f64 / f64::from(RATE)).sin();
        let s = (v * 32767.0).round() as i16;
        for _ in 0..channels {
            b.extend_from_slice(&s.to_le_bytes());
        }
    }
    std::fs::write(path, b).unwrap();
}

fn track(path: &Path, id: &str, seconds: f64) -> TrackDescriptor {
    TrackDescriptor {
        duration_ms: Some((seconds * 1000.0) as i64),
        audio_uri: Some(path.to_string_lossy().into_owned()),
        ..TrackDescriptor::new(TrackId(id.into()))
    }
}

fn decoders() -> Arc<dyn DecoderFactory + Sync> {
    Arc::new(lj_audio::AppDecoders)
}

fn measured(scan: Scan) -> IntegratedLoudness {
    match scan {
        Scan::Measured(l) => l,
        other => panic!("not measured: {other:?}"),
    }
}

#[test]
fn a_tone_is_measured_at_its_calibrated_loudness() {
    let dir = scratch("scan");
    // A 1 kHz sine at 0.1 reads -20 LUFS and -20 dBTP, one channel as two (it plays from both).
    for channels in [1, 2] {
        let path = dir.join(format!("tone{channels}.wav"));
        tone(&path, channels, 0.1, 3.0);
        let l = measured(scan_file(decoders().as_ref(), &path, Some(3_000), &|| true));
        assert!((l.lufs + 20.0).abs() < 0.15, "{channels} ch: {l:?}");
        assert!(
            (l.true_peak_dbtp + 20.0).abs() < 0.15,
            "{channels} ch: {l:?}"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_scan_that_is_not_whole_or_not_wanted_measures_nothing() {
    let dir = scratch("refused");
    let path = dir.join("tone.wav");
    tone(&path, 2, 0.1, 3.0);
    let f = decoders();
    // Stopped: not wanted any more.
    assert_eq!(scan_file(f.as_ref(), &path, None, &|| false), Scan::Dropped);
    // Silence has no integrated loudness; a missing file is no file.
    let quiet = dir.join("quiet.wav");
    tone(&quiet, 2, 0.0, 3.0);
    assert_eq!(scan_file(f.as_ref(), &quiet, None, &|| true), Scan::Failed);
    assert_eq!(
        scan_file(f.as_ref(), &dir.join("gone.wav"), None, &|| true),
        Scan::Failed
    );
    // Longer than six hours by the library's word: not opened.
    assert_eq!(
        scan_file(
            f.as_ref(),
            &path,
            Some(LoudnessScanLimits::MAX_DURATION_MS + 1),
            &|| true
        ),
        Scan::Failed
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_measurements_file_reads_back_in_hundredths() {
    let mut m = HashMap::new();
    m.insert(
        "id:é|1".to_string(),
        StoredLoudness {
            loudness: IntegratedLoudness::new(-9.876, -0.129),
            identity: "lj-r128|4:/a|b".into(),
        },
    );
    m.insert(
        "bad".to_string(),
        StoredLoudness {
            loudness: IntegratedLoudness::new(f32::NAN, 0.0),
            identity: "x".into(),
        },
    );
    let text = encode(&m);
    assert_eq!(text.lines().count(), 1, "an invalid row is left out");
    let back = decode(&format!("{text}garbage|line\nr128-v4|00|00|1|2|3|4\n"));
    assert_eq!(back.len(), 1);
    let row = &back["id:é|1"];
    assert_eq!(row.identity, "lj-r128|4:/a|b");
    // Cut toward zero, as the phone's `toInt()`.
    assert_eq!(row.loudness.lufs, -9.87);
    assert_eq!(row.loudness.true_peak_dbtp, -0.12);
}

#[test]
fn the_identity_changes_with_the_file() {
    let dir = scratch("identity");
    let path = dir.join("a.wav");
    tone(&path, 2, 0.1, 1.0);
    let t = track(&path, "a", 1.0);
    let first = audio_identity(&t);
    assert_eq!(first, audio_identity(&t));
    tone(&path, 2, 0.1, 2.0);
    assert_ne!(first, audio_identity(&t), "a new file of another size");
    let _ = std::fs::remove_dir_all(&dir);
}

/// (b) at the normalizer: on, each track of a small queue gets the gain its measurement gives;
/// off, none (every track at 1).
#[test]
fn on_the_playing_and_next_track_get_their_gains_and_off_none() {
    let dir = scratch("normalizer");
    let loud = dir.join("loud.wav");
    let medium = dir.join("medium.wav");
    let quiet = dir.join("quiet.wav");
    tone(&loud, 2, 0.5, 2.0);
    tone(&medium, 2, 0.25, 2.0);
    tone(&quiet, 2, 0.1, 2.0);
    let (a, b, c) = (
        track(&loud, "a", 2.0),
        track(&medium, "b", 2.0),
        track(&quiet, "c", 2.0),
    );
    let mut n = Normalizer::new(decoders(), Some(&dir));
    // Off: nothing is measured, nothing is applied.
    assert!(!n.step(Some(&a), Some(&b)));
    assert!(n.volumes().is_empty());
    assert_eq!(n.status().phase, NormalizationPhase::Off);

    n.set_enabled(true);
    n.step(Some(&a), Some(&b));
    assert_eq!(n.status().phase, NormalizationPhase::Measuring);
    assert!(n.settle(Duration::from_secs(20)));
    assert!(n.step(Some(&a), Some(&b)), "the gains changed");
    let v = n.volumes();
    assert_eq!(v.len(), 2, "the playing track and the next: {v:?}");
    // A 1 kHz sine at amplitude x in two channels reads 20·log10(x) LUFS and dBTP. 0.5 is
    // -6.02 LUFS: down 7.98 dB to -14 LUFS (0.399); 0.25 is -12.04: down 1.96 dB (0.798).
    assert!((v[&TrackId("a".into())] - 0.399).abs() < 0.01, "{v:?}");
    assert!((v[&TrackId("b".into())] - 0.798).abs() < 0.01, "{v:?}");
    let status = n.status();
    assert_eq!(status.phase, NormalizationPhase::Ready);
    assert!((status.reduction_db - 7.98).abs() < 0.1, "{status:?}");

    // The queue moves on: the quiet track is measured and not boosted (attenuation only).
    n.step(Some(&b), Some(&c));
    assert!(n.settle(Duration::from_secs(20)));
    n.step(Some(&b), Some(&c));
    assert_eq!(n.volumes()[&TrackId("c".into())], 1.0);
    assert!((n.status().reduction_db - 1.96).abs() < 0.1);

    // Remembered across runs, in the data folder.
    let mut again = Normalizer::new(decoders(), Some(&dir));
    again.set_enabled(true);
    assert!(again.step(Some(&a), None));
    assert_eq!(again.status().phase, NormalizationPhase::Ready);
    assert_eq!(again.volumes().len(), 3);

    // Off: every track at 1 again.
    n.set_enabled(false);
    assert!(n.step(Some(&b), Some(&c)));
    assert!(n.volumes().is_empty());
    assert_eq!(n.status().phase, NormalizationPhase::Off);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A new measurement is added to the file, not all of them written anew; a line cut short and a
/// song measured again cost nothing else.
#[test]
fn a_new_measurement_is_added_to_the_file() {
    let dir = scratch("added");
    let path = dir.join(FILE_NAME);
    let (one, two) = (dir.join("one.wav"), dir.join("two.wav"));
    tone(&one, 2, 0.5, 1.0);
    tone(&two, 2, 0.25, 1.0);
    let measure = |file: &Path, id: &str, seconds: f64| {
        let mut n = Normalizer::new(decoders(), Some(&dir));
        n.set_enabled(true);
        let t = track(file, id, seconds);
        n.step(Some(&t), None);
        assert!(n.settle(Duration::from_secs(20)));
        n.step(Some(&t), None);
        assert_eq!(n.status().phase, NormalizationPhase::Ready);
    };
    let text = || std::fs::read_to_string(&path).unwrap();
    measure(&one, "b", 1.0);
    let first = text();
    // Before "b" in the order of ids.
    measure(&two, "a", 1.0);
    let both = text();
    assert!(both.starts_with(&first) && both.len() > first.len());
    // The last line cut inside its last number: it is not taken for a whole one.
    std::fs::write(&path, &both[..both.len() - 3]).unwrap();
    measure(&two, "a", 1.0);
    assert_eq!(decode(&text()), decode(&both), "{}", text());
    // The last line cut short, and the song it was measured again.
    std::fs::write(&path, &both[..both.len() - 5]).unwrap();
    tone(&two, 2, 0.25, 2.0);
    measure(&two, "a", 2.0);
    assert_eq!(decode(&text()).len(), 2, "{}", text());
    assert_eq!(text().lines().count(), 3);
    // Mostly old lines: written anew at the next start.
    std::fs::write(&path, first.repeat(3)).unwrap();
    measure(&one, "b", 1.0);
    assert_eq!(text(), first);
    // A damaged line before a good one: only it is lost.
    std::fs::write(&path, [b"\xff\n", first.as_bytes()].concat()).unwrap();
    let mut n = Normalizer::new(decoders(), Some(&dir));
    n.set_enabled(true);
    n.step(None, None);
    assert_eq!(n.volumes().len(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_file_from_outside_and_an_unreadable_one_play_at_their_own_level() {
    let dir = scratch("outside");
    let mut n = Normalizer::new(decoders(), None);
    n.set_enabled(true);
    let path = dir.join("opened.wav");
    tone(&path, 2, 0.5, 2.0);
    let opened = TrackDescriptor {
        id: lj_playback::temporary::temporary_track_id("0123456789abcdef"),
        ..track(&path, "opened", 2.0)
    };
    n.step(Some(&opened), None);
    assert_eq!(n.status().phase, NormalizationPhase::Waiting);
    assert!(n.volumes().is_empty());
    // A file that will not decode: unavailable, and not tried again in this run.
    let broken = dir.join("broken.wav");
    std::fs::write(&broken, b"not a wav").unwrap();
    let t = track(&broken, "broken", 2.0);
    n.step(Some(&t), None);
    assert!(n.settle(Duration::from_secs(5)));
    n.step(Some(&t), None);
    assert_eq!(n.status().phase, NormalizationPhase::Unavailable);
    n.step(None, None);
    assert_eq!(n.status().phase, NormalizationPhase::Waiting);
    n.step(Some(&t), None);
    assert_eq!(n.status().phase, NormalizationPhase::Unavailable);
    assert!(n.in_flight.is_empty(), "not scanned again");
    let _ = std::fs::remove_dir_all(&dir);
}

/// On some systems the clock goes on while the computer sleeps. A drive that is slow all the time
/// still runs out of it.
#[test]
fn the_computer_sleeping_during_a_scan_fails_no_file() {
    let dir = scratch("asleep");
    let path = dir.join("tone.wav");
    tone(&path, 2, 0.1, 30.0);
    // Each look at the clock is `each` ms after the last, the 50th `at_once`.
    let scan = |each: u64, at_once: u64| {
        let (began, looks) = (Instant::now(), std::cell::Cell::new(0));
        let ran = std::cell::Cell::new(Duration::ZERO);
        let now = || {
            looks.set(looks.get() + 1);
            let step = if looks.get() == 50 { at_once } else { each };
            ran.set(ran.get() + Duration::from_millis(step));
            began + ran.get()
        };
        let scan = scan_by(decoders().as_ref(), &path, None, &|| true, &now);
        assert!(looks.get() >= 50, "{} looks", looks.get());
        scan
    };
    measured(scan(1, 1));
    // A nap, and a night.
    measured(scan(1, 20_000));
    measured(scan(1, 8 * 3_600_000));
    assert_eq!(scan(900, 900), Scan::Failed);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The next song may lie on a drive that is slow to answer: the player's thread does not ask it.
#[test]
fn the_file_of_the_next_song_is_looked_at_on_the_measuring_thread() {
    let dir = scratch("elsewhere");
    let (a, b) = (dir.join("a.wav"), dir.join("b.wav"));
    tone(&a, 2, 0.5, 2.0);
    tone(&b, 2, 0.25, 2.0);
    let (a, b) = (track(&a, "a", 2.0), track(&b, "b", 2.0));
    let mut n = Normalizer::new(decoders(), None);
    n.set_wake(Arc::new(|| {}));
    n.set_enabled(true);
    n.step(Some(&a), Some(&b));
    assert!(n.upcoming.is_none(), "looked at here");
    assert!(n.settle(Duration::from_secs(20)));
    n.step(Some(&a), Some(&b));
    assert_eq!(n.volumes().len(), 2);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Gives the file another time, as a save does; what it was and what it is.
fn touch(path: &Path, seconds: u64) -> (Revision, Revision) {
    let old = Revision::of(path).unwrap();
    let file = std::fs::File::options().write(true).open(path).unwrap();
    let time = std::time::UNIX_EPOCH + Duration::from_secs(1_600_000_000 + seconds);
    file.set_modified(time).unwrap();
    drop(file);
    (old, Revision::of(path).unwrap())
}

/// Decoders that count the files opened.
struct Counted(std::sync::atomic::AtomicUsize);

impl DecoderFactory for Counted {
    fn open(&self, path: &Path) -> lj_core::Result<Box<dyn lj_core::Decoder>> {
        self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        lj_audio::AppDecoders.open(path)
    }
}

#[test]
fn a_song_whose_tags_were_saved_keeps_its_level() {
    let dir = scratch("tag-saved");
    let path = dir.join("loud.wav");
    tone(&path, 2, 0.5, 2.0);
    let t = track(&path, "a", 2.0);
    let opened = Arc::new(Counted(Default::default()));
    let opens = || opened.0.load(std::sync::atomic::Ordering::SeqCst);
    let play = |n: &mut Normalizer| {
        n.set_enabled(true);
        n.step(None, None);
        n.step(Some(&t), None);
    };
    let mut n = Normalizer::new(opened.clone(), Some(&dir));
    play(&mut n);
    assert!(n.settle(Duration::from_secs(20)));
    n.step(Some(&t), None);
    let level = n.volumes()[&t.id];
    assert!(level < 0.5);
    assert_eq!(opens(), 1);

    // Two saves before it is looked at again, in this run and in the next.
    let saves = TagSaves::in_dir(&dir);
    for seconds in [1, 2] {
        let (old, new) = touch(&path, seconds);
        saves.saved("a", old, new);
    }
    let mut next = Normalizer::new(opened.clone(), Some(&dir));
    for n in [&mut n, &mut next] {
        play(n);
        let now = n.volumes()[&t.id];
        assert!((now - level).abs() < 0.001, "its level went: {now}");
        assert!(n.settle(Duration::from_secs(20)));
        n.step(Some(&t), None);
        assert_eq!(n.status().phase, NormalizationPhase::Ready);
        assert!((n.volumes()[&t.id] - level).abs() < 0.001);
    }
    assert_eq!(opens(), 1, "measured again");
    // It was written down under the file as it is now.
    let text = std::fs::read_to_string(dir.join(FILE_NAME)).unwrap();
    assert_eq!(decode(&text)["a"].identity, audio_identity(&t));

    // Changed by another program: the old level goes, and it is measured.
    touch(&path, 3);
    play(&mut n);
    assert!(n.settle(Duration::from_secs(20)));
    n.step(Some(&t), None);
    assert_eq!(opens(), 2);
    assert_eq!(n.status().phase, NormalizationPhase::Ready);
    // One that cannot be measured any more plays at its own level.
    std::fs::write(&path, b"not a wav").unwrap();
    play(&mut n);
    assert!(n.settle(Duration::from_secs(20)));
    n.step(Some(&t), None);
    assert!(n.volumes().is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

/// Decoders whose first file is saved by us as soon as it is open.
struct SavedMeanwhile(Counted, TagSaves);

impl DecoderFactory for SavedMeanwhile {
    fn open(&self, path: &Path) -> lj_core::Result<Box<dyn lj_core::Decoder>> {
        let decoder = self.0.open(path);
        if self.0 .0.load(std::sync::atomic::Ordering::SeqCst) == 1 {
            let (old, new) = touch(path, 1);
            self.1.saved("a", old, new);
        }
        decoder
    }
}

/// What was read is of neither the old file nor the new: nothing of it is kept, and the song is
/// measured once more.
#[test]
fn a_song_saved_while_it_is_measured_is_measured_again() {
    let dir = scratch("saved-meanwhile");
    let path = dir.join("loud.wav");
    tone(&path, 2, 0.5, 2.0);
    let t = track(&path, "a", 2.0);
    let opened = Arc::new(SavedMeanwhile(
        Counted(Default::default()),
        TagSaves::in_dir(&dir),
    ));
    let mut n = Normalizer::new(opened.clone(), Some(&dir));
    n.set_enabled(true);
    n.step(Some(&t), None);
    assert!(n.settle(Duration::from_secs(20)));
    n.step(Some(&t), None);
    assert_eq!(n.status().phase, NormalizationPhase::Ready);
    assert_eq!(opened.0 .0.load(std::sync::atomic::Ordering::SeqCst), 2);
    let text = std::fs::read_to_string(dir.join(FILE_NAME)).unwrap();
    assert_eq!(text.lines().count(), 1);
    assert_eq!(decode(&text)["a"].identity, audio_identity(&t));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_row_read_and_written_again_stays_as_it_is() {
    for hundredth in -7_000..=2_000 {
        assert_eq!(hundredths(hundredth as f32 / 100.0), hundredth);
    }
    assert_eq!(hundredths(-9.876), -987);
}
