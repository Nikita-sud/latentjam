// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Volume normalization, as the phone's `LoudnessNormalizer` (LoudnessNormalization.kt) does it:
//! each track is measured once, in full (EBU R128 integrated loudness and true peak through
//! [`lj_playback::loudness::NativeLoudnessMeter`], as the phone's libebur128 meter), while the
//! track before it plays or on its own first play, and remembered until its file changes. The
//! gain is `IntegratedLoudness::normalization_volume`: attenuation only, toward -14 LUFS, the
//! true peak kept under -1 dBTP. There is no library-wide pass.
//!
//! The scan decodes the file on a thread of its own, started at the first scan and then waiting
//! on its channel (no timer, no polling); a scan no longer wanted (the track and the one after it
//! changed) stops at its next chunk. A file whose tags this program saved sounds as before: its
//! measurement is kept, not made again ([`lj_core::tag_saves`]). Each scan's end wakes the player
//! ([`Normalizer::set_wake`]), which takes the result in at once. A failed scan is not tried again
//! in this run. Files opened from outside the library play at their own level and are not
//! measured.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use lj_core::tag_saves::{Revision, TagSaves};
use lj_core::{DecoderFactory, Wake};
use lj_playback::loudness::{IntegratedLoudness, LoudnessScanLimits, NativeLoudnessMeter};
use lj_playback::model::{TrackDescriptor, TrackId};
use lj_playback::temporary::is_temporary_track_id;

/// The measurements, in the data folder.
pub const FILE_NAME: &str = "track-loudness.txt";

/// The rows' version: the phone's R128 measurement (one-channel files counted as they play, from
/// both speakers), without the sound edges the phone's rows also carry (the desktop's seams do
/// not use them).
const CACHE_VERSION: &str = "desktop-r128-v1";

/// Where normalization stands for the playing track (`NormalizationPhase`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NormalizationPhase {
    /// Normalization is off.
    #[default]
    Off,
    /// Nothing plays (or a file from outside the library, which is not measured).
    Waiting,
    Measuring,
    Ready,
    /// The track could not be measured: it plays at its own level.
    Unavailable,
}

/// `NormalizationStatus`: the phase and, when ready, how far the track is turned down.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct NormalizationStatus {
    pub phase: NormalizationPhase,
    /// dB the track is reduced by (0 when it needs no reduction).
    pub reduction_db: f32,
}

/// What a scan of one file came to.
#[derive(Clone, Debug, PartialEq)]
pub enum Scan {
    Measured(IntegratedLoudness),
    /// Unreadable, unsupported, too long, incomplete or silent: the track keeps its own level.
    Failed,
    /// Stopped because it was no longer wanted.
    Dropped,
}

/// The most one read counts for against the wall budget. No clock of the standard library's leaves
/// out the computer's sleep on every system (on Windows it goes on), and a read that came back has
/// not stalled: a long one was a sleep, or a drive that had to spin up. One that goes on being
/// slow still uses the budget up.
const LONGEST_STEP: Duration = Duration::from_secs(1);

/// Measures the whole file at `path` (`AndroidIntegratedLoudnessMeter.measure`): the meter takes
/// the decoded PCM at the file's own rate and channels (one or two; others are refused, as on the
/// phone), in chunks of [`LoudnessScanLimits::CHUNK_FRAMES`]. The scan must reach the end of the
/// file and be complete for the length the container (else the library) gives
/// ([`LoudnessScanLimits::complete`]), within the wall budget. `keep` is asked before
/// each read: false stops the scan ([`Scan::Dropped`]).
pub fn scan_file(
    factory: &dyn DecoderFactory,
    path: &Path,
    duration_ms: Option<i64>,
    keep: &dyn Fn() -> bool,
) -> Scan {
    scan_by(factory, path, duration_ms, keep, &Instant::now)
}

/// [`scan_file`] by the clock `now`.
fn scan_by(
    factory: &dyn DecoderFactory,
    path: &Path,
    duration_ms: Option<i64>,
    keep: &dyn Fn() -> bool,
    now: &dyn Fn() -> Instant,
) -> Scan {
    let mut looked = now();
    let mut ran = Duration::ZERO;
    let wall = Duration::from_millis(LoudnessScanLimits::WALL_BUDGET_MS as u64);
    if duration_ms.is_some_and(|d| d > LoudnessScanLimits::MAX_DURATION_MS) {
        return Scan::Failed;
    }
    let Ok(mut decoder) = factory.open(path) else {
        return Scan::Failed;
    };
    let format = decoder.format();
    let expected = decoder
        .duration_ms()
        .map(|d| d.min(i64::MAX as u64) as i64)
        .filter(|d| *d > 0)
        .or(duration_ms);
    if expected.is_some_and(|d| d > LoudnessScanLimits::MAX_DURATION_MS) {
        return Scan::Failed;
    }
    let channels = usize::from(format.channels);
    let rate = i32::try_from(format.sample_rate).unwrap_or(0);
    if !(1..=2).contains(&channels) || !(8_000..=192_000).contains(&rate) {
        return Scan::Failed;
    }
    let mut meter = NativeLoudnessMeter::new(rate, channels);
    let mut block = Vec::new();
    let mut frames: i64 = 0;
    let chunk = LoudnessScanLimits::CHUNK_FRAMES as usize;
    loop {
        if !keep() {
            return Scan::Dropped;
        }
        let at = now();
        ran += (at - looked).min(LONGEST_STEP);
        looked = at;
        if ran > wall {
            return Scan::Failed;
        }
        let n = match decoder.read(&mut block) {
            Ok(n) => n,
            Err(_) => return Scan::Failed,
        };
        if n == 0 {
            break;
        }
        if block.len() < n * channels {
            return Scan::Failed;
        }
        let mut at = 0;
        while at < n {
            let count = chunk.min(n - at);
            if !meter.add(&block[at * channels..], count) {
                return Scan::Failed;
            }
            at += count;
            frames += count as i64;
        }
    }
    if !LoudnessScanLimits::complete(frames, rate, expected, true) {
        return Scan::Failed;
    }
    match meter.finish() {
        Some(loudness) => Scan::Measured(loudness),
        None => Scan::Failed,
    }
}

/// A track's measurement and the file it was made of.
#[derive(Clone, Debug, PartialEq)]
pub struct StoredLoudness {
    pub loudness: IntegratedLoudness,
    /// [`audio_identity`] of the file measured.
    pub identity: String,
}

/// What names the audio a measurement was made of (`loudnessAudioIdentity`): the same id is not
/// the same audio. The file's path, the track's length, and the file's size and modification
/// time where the desktop's descriptor has no source revision.
pub fn audio_identity(track: &TrackDescriptor) -> String {
    identity_at(track, track.file().and_then(|p| Revision::of(&p)))
}

/// [`audio_identity`] with the track's file as `file` says.
fn identity_at(track: &TrackDescriptor, file: Option<Revision>) -> String {
    let size = file.map(|f| f.size.to_string());
    let modified = file
        .filter(|f| f.mtime_ms >= 0)
        .map(|f| f.mtime_ms.to_string());
    let mut out = String::from("lj-r128");
    for field in [
        track.audio_uri.clone(),
        track.duration_ms.map(|d| d.to_string()),
        size,
        modified,
    ] {
        out.push('|');
        match field {
            Some(f) => {
                out.push_str(&f.len().to_string());
                out.push(':');
                out.push_str(&f);
            }
            None => out.push_str("-1:"),
        }
    }
    out
}

fn hex(s: &str) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(s.len() * 2);
    for b in s.bytes() {
        for digit in [b >> 4, b & 15] {
            out.push(char::from(DIGITS[usize::from(digit)]));
        }
    }
    out
}

fn unhex(s: &str) -> Option<String> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    let bytes: Option<Vec<u8>> = (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok())
        .collect();
    String::from_utf8(bytes?).ok()
}

/// One measurement as the file holds it: the version, the id and the identity in hex, the loudness
/// and the true peak in hundredths (cut toward zero, as the phone's `toInt()`). Empty when invalid.
fn row(id: &str, stored: &StoredLoudness) -> String {
    if !stored.loudness.is_valid() {
        return String::new();
    }
    format!(
        "{CACHE_VERSION}|{}|{}|{}|{}\n",
        hex(id),
        hex(&stored.identity),
        hundredths(stored.loudness.lufs),
        hundredths(stored.loudness.true_peak_dbtp),
    )
}

/// Cut toward zero; a value read from the file is the number it was read from, whatever the
/// product comes to, so that a row written again and again stays as it is.
fn hundredths(value: f32) -> i32 {
    let near = (value * 100.0).round();
    if near / 100.0 == value {
        near as i32
    } else {
        (value * 100.0) as i32
    }
}

/// The measurements as the file holds them, one per line (`encodeTrackLoudness`). Invalid ones are
/// left out.
pub fn encode(measured: &HashMap<String, StoredLoudness>) -> String {
    let mut ids: Vec<&String> = measured.keys().collect();
    ids.sort();
    ids.iter().map(|id| row(id, &measured[*id])).collect()
}

/// [`encode`]'s lines read back, a later line of a song before an earlier one; a line of another
/// version or that does not read is skipped.
pub fn decode(payload: &str) -> HashMap<String, StoredLoudness> {
    let mut out = HashMap::new();
    for line in payload.lines() {
        let parts: Vec<&str> = line.split('|').collect();
        if parts.len() != 5 || parts[0] != CACHE_VERSION {
            continue;
        }
        let (Some(id), Some(identity)) = (unhex(parts[1]), unhex(parts[2])) else {
            continue;
        };
        let (Ok(lufs), Ok(peak)) = (parts[3].parse::<i32>(), parts[4].parse::<i32>()) else {
            continue;
        };
        let loudness = IntegratedLoudness::new(lufs as f32 / 100.0, peak as f32 / 100.0);
        if loudness.is_valid() {
            out.insert(id, StoredLoudness { loudness, identity });
        }
    }
    out
}

/// What is asked of the measuring thread.
enum Work {
    /// Which file this track has now ([`Seen::of`]): asked of the drive, which may be slow.
    Look(TrackDescriptor),
    Scan(Job),
}

/// What it answers.
enum News {
    Looked(Seen),
    /// The measurement of the song made under this identity is of another sound than its file has
    /// now.
    Outdated {
        id: TrackId,
        identity: String,
    },
    Done(Done),
}

/// One scan.
struct Job {
    attempt: String,
    track: TrackDescriptor,
    identity: String,
    path: PathBuf,
    /// The file as it was looked at.
    file: Option<Revision>,
    /// What is known of the song under another identity.
    kept: Option<StoredLoudness>,
}

impl Job {
    /// Whether only our own tag saves lie between the file `kept` was measured from and this one.
    fn is_of(&self, kept: &StoredLoudness, saves: &TagSaves) -> bool {
        self.file.is_some_and(|now| {
            let before = saves.read().before(&self.track.id.0, now);
            (before.into_iter()).any(|file| identity_at(&self.track, Some(file)) == kept.identity)
        })
    }
}

/// A scan's end.
struct Done {
    attempt: String,
    id: TrackId,
    identity: String,
    scan: Scan,
    /// The song as its file is now, when that was written while it was measured: what was
    /// measured is of neither the old file nor the new.
    changed: Option<Seen>,
}

/// The measuring thread and the scans it is to keep going.
struct Measurer {
    work: Sender<Work>,
    news: Receiver<News>,
    wanted: Arc<Mutex<HashSet<String>>>,
}

impl Measurer {
    fn start(
        factory: Arc<dyn DecoderFactory + Sync>,
        wake: WakeSlot,
        saves: Option<TagSaves>,
    ) -> Option<Measurer> {
        let (work, inbox) = mpsc::channel::<Work>();
        let (report, news) = mpsc::channel::<News>();
        let wanted: Arc<Mutex<HashSet<String>>> = Arc::default();
        let theirs = Arc::clone(&wanted);
        std::thread::Builder::new()
            .name("loudness".into())
            .spawn(move || {
                // Background work the listener is not waiting on: below the window and the
                // player, as the map thread.
                lj_platform::prio::lower_this_thread();
                while let Ok(work) = inbox.recv() {
                    let job = match work {
                        Work::Scan(job) => job,
                        Work::Look(track) => {
                            if report.send(News::Looked(Seen::of(&track))).is_err() {
                                return;
                            }
                            wake.wake();
                            continue;
                        }
                    };
                    let known = job.kept.as_ref();
                    let same = known.filter(|k| saves.as_ref().is_some_and(|s| job.is_of(k, s)));
                    if let (Some(known), None) = (known, same) {
                        // Told before the file is measured, which takes seconds.
                        let outdated = News::Outdated {
                            id: job.track.id.clone(),
                            identity: known.identity.clone(),
                        };
                        if report.send(outdated).is_err() {
                            return;
                        }
                        wake.wake();
                    }
                    let keep = || {
                        theirs
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .contains(&job.attempt)
                    };
                    let scan = if let Some(same) = same {
                        Scan::Measured(same.loudness.clone())
                    } else if keep() {
                        let duration_ms = job.track.duration_ms;
                        scan_file(factory.as_ref(), &job.path, duration_ms, &keep)
                    } else {
                        Scan::Dropped
                    };
                    let now = (!matches!(scan, Scan::Dropped)).then(|| Seen::of(&job.track));
                    let changed = now.filter(|now| now.file != job.file);
                    let done = Done {
                        attempt: job.attempt,
                        id: job.track.id,
                        identity: job.identity,
                        scan: if changed.is_some() {
                            Scan::Dropped
                        } else {
                            scan
                        },
                        changed,
                    };
                    if report.send(News::Done(done)).is_err() {
                        return;
                    }
                    wake.wake();
                }
            })
            .ok()?;
        Some(Measurer { work, news, wanted })
    }

    fn want(&self, attempts: HashSet<String>) {
        *self.wanted.lock().unwrap_or_else(PoisonError::into_inner) = attempts;
    }
}

/// The player's wake, given after the measuring thread may already have started.
#[derive(Clone, Default)]
struct WakeSlot(Arc<Mutex<Option<Wake>>>);

impl WakeSlot {
    fn is_set(&self) -> bool {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some()
    }

    fn wake(&self) {
        if let Some(wake) = self
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
        {
            wake();
        }
    }
}

/// A track the normalizer looks at: its id, its identity and the attempt that names both.
#[derive(Clone, Debug, PartialEq)]
struct Seen {
    track: TrackDescriptor,
    identity: String,
    attempt: String,
    /// The file as it was looked at; `None` when it was not there (its drive may be away).
    file: Option<Revision>,
}

impl Seen {
    fn of(track: &TrackDescriptor) -> Seen {
        let file = track.file().and_then(|p| Revision::of(&p));
        let identity = identity_at(track, file);
        Seen {
            attempt: format!("{}|{identity}", track.id.0),
            identity,
            file,
            track: track.clone(),
        }
    }
}

/// The phone's `LoudnessNormalizer`, driven by the player: [`Normalizer::step`] with the playing
/// track and the one after it, whenever the player publishes.
pub struct Normalizer {
    enabled: bool,
    factory: Arc<dyn DecoderFactory + Sync>,
    cache_path: Option<PathBuf>,
    loaded: bool,
    measured: HashMap<String, StoredLoudness>,
    failed: HashSet<String>,
    in_flight: HashSet<String>,
    measurer: Option<Measurer>,
    /// The playing and the next track's ids last stepped with, and what was made of them.
    ids: (Option<TrackId>, Option<TrackId>),
    current: Option<Seen>,
    /// `None`, too, while the measuring thread looks at its file.
    upcoming: Option<Seen>,
    /// The looks not answered yet.
    looks: usize,
    status: NormalizationStatus,
    /// The gains changed since the last [`Normalizer::step`] said so.
    dirty: bool,
    wake: WakeSlot,
}

impl Normalizer {
    /// Off; measurements are kept in `data_dir` (none with `None`).
    pub fn new(factory: Arc<dyn DecoderFactory + Sync>, data_dir: Option<&Path>) -> Normalizer {
        Normalizer {
            enabled: false,
            factory,
            cache_path: data_dir.map(|d| d.join(FILE_NAME)),
            loaded: false,
            measured: HashMap::new(),
            failed: HashSet::new(),
            in_flight: HashSet::new(),
            measurer: None,
            ids: (None, None),
            current: None,
            upcoming: None,
            looks: 0,
            status: NormalizationStatus::default(),
            dirty: false,
            wake: WakeSlot::default(),
        }
    }

    /// Called on the measuring thread after every scan's end, so the result is taken in at the
    /// next [`step`](Self::step) without anyone asking on a timer. From now on that thread also
    /// looks at the file of the track to come, which may lie on a drive that is slow to answer.
    pub fn set_wake(&mut self, wake: Wake) {
        *self.wake.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(wake);
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    /// Switches normalization on or off; the gains follow at the next [`step`](Self::step).
    pub fn set_enabled(&mut self, enabled: bool) {
        if self.enabled != enabled {
            self.enabled = enabled;
            // Looked at afresh: a track seen while off was not measured.
            self.ids = (None, None);
            self.dirty = true;
        }
    }

    /// Whether a file was away when it was looked at; the next [`step`](Self::step) looks again.
    pub fn look_again(&mut self) -> bool {
        let mut seen = [&self.current, &self.upcoming].into_iter().flatten();
        let away = seen.any(|seen| seen.file.is_none());
        if away {
            self.ids = (None, None);
        }
        away
    }

    pub fn status(&self) -> NormalizationStatus {
        self.status
    }

    /// The per-track gains playback applies (`normalizationVolumes`): every measured track's
    /// with normalization on, none (every track at 1) with it off.
    pub fn volumes(&self) -> HashMap<TrackId, f32> {
        if !self.enabled {
            return HashMap::new();
        }
        self.measured
            .iter()
            .map(|(id, s)| (TrackId(id.clone()), s.loudness.normalization_volume()))
            .collect()
    }

    /// Takes in finished scans, measures what is wanted and sets the status, for `current` (the
    /// playing track) and `upcoming` (the row after it). True when [`volumes`](Self::volumes)
    /// changed. Cheap when nothing changed: the ids are compared, nothing else.
    pub fn step(
        &mut self,
        current: Option<&TrackDescriptor>,
        upcoming: Option<&TrackDescriptor>,
    ) -> bool {
        self.take_finished();
        if !self.enabled {
            if !self.in_flight.is_empty() {
                if let Some(m) = &self.measurer {
                    m.want(HashSet::new());
                }
            }
            self.current = None;
            self.upcoming = None;
            self.status = NormalizationStatus::default();
            return std::mem::take(&mut self.dirty);
        }
        if !self.loaded {
            self.loaded = true;
            if let Some(path) = &self.cache_path {
                if let Ok(bytes) = std::fs::read(path) {
                    // A damaged byte costs its own line only.
                    let mut text = String::from_utf8_lossy(&bytes).into_owned();
                    // A line cut short by a power cut may still read as a whole one, its last
                    // number shorter.
                    text.truncate(text.rfind('\n').map_or(0, |end| end + 1));
                    self.measured = decode(&text);
                    self.dirty = true;
                    // Songs measured again leave their old lines ([`Normalizer::add`]).
                    if text.lines().count() > 2 * self.measured.len() {
                        self.write();
                    }
                }
            }
        }
        // A file opened from outside the library plays at its own level.
        let current = current.filter(|t| !is_temporary_track_id(&t.id.0));
        let upcoming = upcoming
            .filter(|t| !is_temporary_track_id(&t.id.0))
            .filter(|t| current.is_none_or(|c| c.id != t.id));
        if self.ids.0.as_ref() != current.map(|t| &t.id)
            || self.ids.1.as_ref() != upcoming.map(|t| &t.id)
        {
            self.ids = (
                current.map(|t| t.id.clone()),
                upcoming.map(|t| t.id.clone()),
            );
            self.current = current.map(Seen::of);
            self.upcoming = match upcoming {
                Some(track) if self.wake.is_set() && self.look_at(track) => None,
                other => other.map(Seen::of),
            };
            self.measure_wanted();
        }
        self.status = match &self.current {
            None => NormalizationStatus {
                phase: NormalizationPhase::Waiting,
                reduction_db: 0.0,
            },
            Some(seen) if seen.file.is_none() => NormalizationStatus {
                phase: NormalizationPhase::Unavailable,
                reduction_db: 0.0,
            },
            Some(seen) => match self.measured.get(&seen.track.id.0) {
                Some(stored) if stored.identity == seen.identity => {
                    let volume = stored.loudness.normalization_volume();
                    NormalizationStatus {
                        phase: NormalizationPhase::Ready,
                        reduction_db: if volume >= 1.0 {
                            0.0
                        } else {
                            -20.0 * volume.log10()
                        },
                    }
                }
                _ if self.failed.contains(&seen.attempt) => NormalizationStatus {
                    phase: NormalizationPhase::Unavailable,
                    reduction_db: 0.0,
                },
                _ => NormalizationStatus {
                    phase: NormalizationPhase::Measuring,
                    reduction_db: 0.0,
                },
            },
        };
        std::mem::take(&mut self.dirty)
    }

    /// Has the measuring thread look at the file of `track`; false when there is no such thread.
    fn look_at(&mut self, track: &TrackDescriptor) -> bool {
        let asked = self
            .measurer()
            .is_some_and(|m| m.work.send(Work::Look(track.clone())).is_ok());
        self.looks += usize::from(asked);
        asked
    }

    /// The measuring thread, started when there is none yet.
    fn measurer(&mut self) -> Option<&Measurer> {
        if self.measurer.is_none() {
            let data_dir = self.cache_path.as_deref().and_then(Path::parent);
            let saves = data_dir.map(TagSaves::in_dir);
            self.measurer = Measurer::start(Arc::clone(&self.factory), self.wake.clone(), saves);
        }
        self.measurer.as_ref()
    }

    /// Finished scans: a measurement is kept and written down, a failure remembered for this run.
    fn take_finished(&mut self) {
        let Some(m) = &self.measurer else {
            return;
        };
        let mut looked = false;
        let mut rows = String::new();
        while let Ok(news) = m.news.try_recv() {
            let done = match news {
                News::Done(done) => done,
                News::Looked(seen) => {
                    self.looks -= 1;
                    // Another track may be next by now, or none (normalization is off).
                    if self.upcoming.is_none() && self.ids.1.as_ref() == Some(&seen.track.id) {
                        self.upcoming = Some(seen);
                        looked = true;
                    }
                    continue;
                }
                News::Outdated { id, identity } => {
                    let known = self.measured.get(&id.0);
                    if known.is_some_and(|known| known.identity == identity) {
                        self.measured.remove(&id.0);
                        self.dirty = true;
                    }
                    continue;
                }
            };
            self.in_flight.remove(&done.attempt);
            if let Some(now) = done.changed {
                for seen in [&mut self.current, &mut self.upcoming] {
                    if seen.as_ref().is_some_and(|s| s.attempt == done.attempt) {
                        *seen = Some(now.clone());
                    }
                }
            }
            match done.scan {
                Scan::Measured(loudness) => {
                    let stored = StoredLoudness {
                        loudness,
                        identity: done.identity,
                    };
                    rows.push_str(&row(&done.id.0, &stored));
                    self.measured.insert(done.id.0, stored);
                    self.dirty = true;
                }
                Scan::Failed => {
                    self.failed.insert(done.attempt);
                }
                // The listener may have come back to it before this was heard.
                Scan::Dropped => looked = true,
            }
        }
        if !rows.is_empty() {
            self.add(&rows);
        }
        if looked {
            self.measure_wanted();
        }
    }

    /// Starts the scans the playing track and the next one need (the playing one first) and lets
    /// every other go.
    fn measure_wanted(&mut self) {
        let mut wanted = HashSet::new();
        let mut jobs = Vec::new();
        for seen in [&self.current, &self.upcoming].into_iter().flatten() {
            // Nothing to measure, and what is known of it is no other file's.
            if seen.file.is_none() {
                continue;
            }
            let id = &seen.track.id.0;
            // Another file under this id: its old gain goes before the new one is measured, once
            // the measuring thread has seen that it is not the same song with new tags. (Its line
            // in the file is told by its identity.)
            let kept = match self.measured.get(id) {
                Some(stored) if stored.identity == seen.identity => continue,
                other => other.cloned(),
            };
            if self.failed.contains(&seen.attempt) {
                if self.measured.remove(id).is_some() {
                    self.dirty = true;
                }
                continue;
            }
            let Some(path) = seen.track.file() else {
                continue;
            };
            wanted.insert(seen.attempt.clone());
            if !self.in_flight.contains(&seen.attempt) {
                jobs.push(Job {
                    attempt: seen.attempt.clone(),
                    track: seen.track.clone(),
                    identity: seen.identity.clone(),
                    path,
                    file: seen.file,
                    kept,
                });
            }
        }
        if !jobs.is_empty() {
            self.measurer();
        }
        if let Some(m) = &self.measurer {
            m.want(wanted);
            for job in jobs {
                let attempt = job.attempt.clone();
                if m.work.send(Work::Scan(job)).is_ok() {
                    self.in_flight.insert(attempt);
                }
            }
        }
    }

    /// Adds `rows` to the file: the whole of it, with tens of thousands of songs, would hold the
    /// player up at every new one. A failure only costs measuring again next time.
    fn add(&self, rows: &str) {
        use std::io::{Read as _, Seek as _, SeekFrom, Write as _};
        let Some(path) = &self.cache_path else {
            return;
        };
        let added = || -> std::io::Result<()> {
            let mut file = std::fs::File::options()
                .read(true)
                .append(true)
                .create(true)
                .open(path)?;
            // A line cut short by a power cut costs only itself: closed so that it never reads
            // as a whole one.
            let mut last = *b"\n";
            if file.metadata()?.len() > 0 {
                file.seek(SeekFrom::End(-1))?;
                file.read_exact(&mut last)?;
            }
            let start = if last == *b"\n" { "" } else { "|\n" };
            file.write_all(format!("{start}{rows}").as_bytes())
        };
        if let Err(e) = added() {
            eprintln!("[loudness] a measurement could not be saved: {e}");
        }
    }

    /// Writes all measurements down anew.
    fn write(&self) {
        let Some(path) = &self.cache_path else {
            return;
        };
        let tmp = path.with_extension("tmp");
        let written =
            std::fs::write(&tmp, encode(&self.measured)).and_then(|()| std::fs::rename(&tmp, path));
        if let Err(e) = written {
            // On a full disk it would hold the last of the room.
            let _ = std::fs::remove_file(&tmp);
            eprintln!("[loudness] the measurements could not be saved: {e}");
        }
    }

    /// Blocks until every scan started has ended and its result is taken in (tests).
    #[doc(hidden)]
    pub fn settle(&mut self, timeout: Duration) -> bool {
        let until = Instant::now() + timeout;
        while !self.in_flight.is_empty() || self.looks > 0 {
            if Instant::now() > until {
                return false;
            }
            std::thread::sleep(Duration::from_millis(5));
            // Taken in: the gains and the status follow at the next step.
            self.take_finished();
        }
        true
    }
}

#[cfg(test)]
mod tests;
