// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Which tracks are copies of one recording (`TrackDuplicates.kt`, lines 29–542): the pair rule,
//! the complete-link scan over the stored audio vectors, and the evidence gathered only for the
//! pairs the audio nearly matches but the declared lengths could not settle.
//!
//! Ids are the tracks' opaque ids, ordered as Kotlin orders strings (UTF-16 code units). A scan
//! never runs on its own: the caller starts one when asked and when the library changed, on a
//! thread of its own, and can stop it with the cancel flag.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use lj_backup::dismissals::Exclusions;
use lj_library::kt;
use lj_playback::sound_edges::SoundSpan;
use lj_tags::TrackRecordingIds;

use crate::parts::ReleaseParts;

/// Two files closer than this in audio space sound like the same recording. The audio
/// embeddings are L2-normalized, so different encodes of one recording land at ~0.995+, while
/// covers, remixes and live versions stay clearly below. Not only encodes reach it: so do
/// different texts read by one voice, the parts of an audiobook. [`ReleaseParts`] tells those
/// apart.
pub const DUPLICATE_SIMILARITY: f32 = 0.99;

/// How much lower the similarity of two files may be when they carry an equal MusicBrainz
/// recording id: a low-bitrate copy of a FLAC can fall just under [`DUPLICATE_SIMILARITY`]. The
/// audio still has to agree — tags can be wrong.
pub const SAME_RECORDING_SIMILARITY_SLACK: f32 = 0.01;

/// Two copies of one recording differ in length by at most this much.
pub const DUPLICATE_LENGTH_TOLERANCE_MS: i64 = 2_000;

/// The length gap tags naming one recording can explain: one master fades out a few seconds
/// later, a digital release adds a pause.
pub const SAME_RECORDING_LENGTH_TOLERANCE_MS: i64 = 10_000;

/// The widest gap between two files' declared lengths the finder ever looks across.
pub const DUPLICATE_MAX_LENGTH_GAP_MS: i64 = 15_000;

/// The most undecided pairs one scan keeps; past it the rest stay as the plain rule left them.
pub const MAX_UNDECIDED_DUPLICATE_PAIRS: usize = 2_000;

/// What the finder knows of one file beyond its audio vector. Unknown evidence never makes a pair
/// a duplicate, and never stops one the audio and lengths alone accept.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DuplicateEvidence {
    /// Length from the first to the last sound, without the silence at either edge.
    pub sound_ms: Option<i64>,
    /// Tag identity; `None` when not read (or unreadable).
    pub ids: Option<TrackRecordingIds>,
}

/// Whether two files' tags name one recording (`namesSameRecording`): an equal MusicBrainz
/// recording id, or a shared ISRC unless both recording ids are present and differ.
pub fn names_same_recording(a: Option<&TrackRecordingIds>, b: Option<&TrackRecordingIds>) -> bool {
    let (Some(a), Some(b)) = (a, b) else {
        return false;
    };
    if let (Some(left), Some(right)) = (&a.recording, &b.recording) {
        return left == right;
    }
    a.isrcs.iter().any(|isrc| b.isrcs.contains(isrc))
}

/// Whether both files carry the same MusicBrainz recording id.
pub fn same_recording_id(a: Option<&TrackRecordingIds>, b: Option<&TrackRecordingIds>) -> bool {
    match (a.and_then(|a| a.recording.as_ref()), b) {
        (Some(left), Some(b)) => b.recording.as_ref() == Some(left),
        _ => false,
    }
}

/// The finder's rule for one pair of files, given their audio `similarity` (cosine), declared
/// durations and evidence (`isDuplicatePair`, TrackDuplicates.kt:100):
/// - `threshold` similarity and declared lengths within [`DUPLICATE_LENGTH_TOLERANCE_MS`] (or a
///   length unknown), or sound lengths within the same tolerance;
/// - tags naming one recording: declared lengths, both known, within
///   [`SAME_RECORDING_LENGTH_TOLERANCE_MS`]; an equal recording id also lowers the similarity by
///   [`SAME_RECORDING_SIMILARITY_SLACK`], a shared ISRC alone does not.
///
/// Declared lengths further apart than [`DUPLICATE_MAX_LENGTH_GAP_MS`] are never one copy.
pub fn is_duplicate_pair(
    similarity: f32,
    threshold: f32,
    duration_a: Option<i64>,
    duration_b: Option<i64>,
    evidence_a: Option<&DuplicateEvidence>,
    evidence_b: Option<&DuplicateEvidence>,
) -> bool {
    similarity.is_finite()
        && is_duplicate_verdict(
            similarity >= threshold,
            similarity >= threshold - SAME_RECORDING_SIMILARITY_SLACK,
            duration_a,
            duration_b,
            evidence_a,
            evidence_b,
        )
}

/// [`is_duplicate_pair`] with the similarity already compared (TrackDuplicates.kt:121).
pub fn is_duplicate_verdict(
    audio_matches: bool,
    audio_matches_same_recording: bool,
    duration_a: Option<i64>,
    duration_b: Option<i64>,
    evidence_a: Option<&DuplicateEvidence>,
    evidence_b: Option<&DuplicateEvidence>,
) -> bool {
    if !audio_matches_same_recording {
        return false;
    }
    let declared_gap = match (duration_a, duration_b) {
        (Some(a), Some(b)) => Some(a.abs_diff(b)),
        _ => None,
    };
    if declared_gap.is_some_and(|gap| gap > DUPLICATE_MAX_LENGTH_GAP_MS as u64) {
        return false;
    }
    let sound_gap = match (
        evidence_a.and_then(|e| e.sound_ms),
        evidence_b.and_then(|e| e.sound_ms),
    ) {
        (Some(a), Some(b)) => Some(a.abs_diff(b)),
        _ => None,
    };
    let lengths_within = |tolerance: i64| {
        let tolerance = tolerance as u64;
        declared_gap.is_none_or(|gap| gap <= tolerance)
            || sound_gap.is_some_and(|gap| gap <= tolerance)
    };
    if audio_matches && lengths_within(DUPLICATE_LENGTH_TOLERANCE_MS) {
        return true;
    }
    // The tags' wider length gap needs both lengths: an unknown one would leave no length check.
    match declared_gap {
        Some(gap) if gap <= SAME_RECORDING_LENGTH_TOLERANCE_MS as u64 => {}
        _ => return false,
    }
    let ids_a = evidence_a.and_then(|e| e.ids.as_ref());
    let ids_b = evidence_b.and_then(|e| e.ids.as_ref());
    if !names_same_recording(ids_a, ids_b) {
        return false;
    }
    // Only an equal recording id lowers the similarity: one ISRC is often copied onto every track
    // of a badly tagged album.
    audio_matches || same_recording_id(ids_a, ids_b)
}

/// Whether two files may be one copy: not two parts of one work, unless both carry one recording
/// id.
fn may_be_one(
    separate_parts: bool,
    a: Option<&DuplicateEvidence>,
    b: Option<&DuplicateEvidence>,
) -> bool {
    !separate_parts
        || same_recording_id(
            a.and_then(|e| e.ids.as_ref()),
            b.and_then(|e| e.ids.as_ref()),
        )
}

/// Two files the audio nearly matches but that the rule could not accept with what it knew.
/// `audio_matches`: the similarity meets the plain threshold, as the scan compared it.
/// `separate_parts`: their tags or names say they are different parts of one work
/// ([`ReleaseParts::are_different`]), which only an equal recording id outweighs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UndecidedPair {
    pub a: String,
    pub b: String,
    pub audio_matches: bool,
    pub separate_parts: bool,
}

/// A scan's complete-link groups, and the pairs more evidence might still turn into duplicates.
/// Those kept apart as parts of one work are in a list of their own: one audiobook has enough of
/// them to leave no room for any other pair.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DuplicateScan {
    pub groups: Vec<Vec<String>>,
    pub undecided: Vec<UndecidedPair>,
    pub separate_parts: Vec<UndecidedPair>,
}

/// Why a scan gave no groups.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScanError {
    /// The cancel flag was raised.
    Cancelled,
    /// The similarity threshold is not a finite number (Kotlin's `require`).
    InvalidThreshold,
}

impl std::fmt::Display for ScanError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ScanError::Cancelled => f.write_str("the duplicate scan was cancelled"),
            ScanError::InvalidThreshold => f.write_str("Duplicate threshold must be finite"),
        }
    }
}

impl std::error::Error for ScanError {}

/// One scan's inputs (`scanAudioDuplicates`' parameters with their defaults). A duration that is
/// absent or not positive is unknown.
pub struct Scan<'a> {
    pub vectors: &'a HashMap<String, Vec<f32>>,
    pub threshold: f32,
    pub durations_ms: Option<&'a HashMap<String, i64>>,
    pub dismissed: Option<&'a Exclusions>,
    pub evidence: Option<&'a HashMap<String, DuplicateEvidence>>,
    /// Keeps the different parts of one work apart; without it only sound and length decide.
    pub parts: Option<&'a ReleaseParts<'a>>,
    pub max_undecided: usize,
    pub cancel: Option<&'a AtomicBool>,
}

impl<'a> Scan<'a> {
    pub fn new(vectors: &'a HashMap<String, Vec<f32>>) -> Scan<'a> {
        Scan {
            vectors,
            threshold: DUPLICATE_SIMILARITY,
            durations_ms: None,
            dismissed: None,
            evidence: None,
            parts: None,
            max_undecided: MAX_UNDECIDED_DUPLICATE_PAIRS,
            cancel: None,
        }
    }

    pub fn durations(mut self, durations: &'a HashMap<String, i64>) -> Self {
        self.durations_ms = Some(durations);
        self
    }

    pub fn dismissed(mut self, dismissed: &'a Exclusions) -> Self {
        self.dismissed = Some(dismissed);
        self
    }

    pub fn evidence(mut self, evidence: &'a HashMap<String, DuplicateEvidence>) -> Self {
        self.evidence = Some(evidence);
        self
    }

    pub fn parts(mut self, parts: &'a ReleaseParts<'a>) -> Self {
        self.parts = Some(parts);
        self
    }

    pub fn threshold(mut self, threshold: f32) -> Self {
        self.threshold = threshold;
        self
    }

    pub fn cancel(mut self, cancel: &'a AtomicBool) -> Self {
        self.cancel = Some(cancel);
        self
    }

    fn duration(&self, id: &str) -> Option<i64> {
        self.durations_ms
            .and_then(|d| d.get(id).copied())
            .filter(|d| *d > 0)
    }

    fn check(&self) -> Result<(), ScanError> {
        match self.cancel {
            Some(flag) if flag.load(Ordering::Relaxed) => Err(ScanError::Cancelled),
            _ => Ok(()),
        }
    }

    /// The groups alone (`audioDuplicateGroups`).
    pub fn groups(&self) -> Result<Vec<Vec<String>>, ScanError> {
        self.run(&mut |_, _| {}).map(|s| s.groups)
    }

    /// The scan (`scanAudioDuplicates`, TrackDuplicates.kt:198). `progress` hears rows processed
    /// against the total, every 128 rows and once at the end.
    pub fn run(&self, progress: &mut dyn FnMut(usize, usize)) -> Result<DuplicateScan, ScanError> {
        if !self.threshold.is_finite() {
            return Err(ScanError::InvalidThreshold);
        }
        self.check()?;
        let mut ids: Vec<&str> = self.vectors.keys().map(String::as_str).collect();
        ids.sort_by(|a, b| kt::compare_utf16(a, b));
        // Rows are scaled to unit length once, per row; zero and non-finite rows have no audio
        // direction and read as none.
        let mut rows: Vec<Option<Cow<'_, [f32]>>> = Vec::with_capacity(ids.len());
        for (index, id) in ids.iter().enumerate() {
            if index & 127 == 0 {
                self.check()?;
            }
            rows.push(unit_row_or_none(&self.vectors[*id]));
        }
        let strict = 2.0f32 * (1.0f32 - self.threshold.clamp(-1.0, 1.0));
        let maximum =
            2.0f32 * (1.0f32 - (self.threshold - SAME_RECORDING_SIMILARITY_SLACK).clamp(-1.0, 1.0));
        let durations: Vec<Option<i64>> = ids.iter().map(|id| self.duration(id)).collect();
        let facts: Vec<Option<&DuplicateEvidence>> = ids
            .iter()
            .map(|id| self.evidence.and_then(|e| e.get(*id)))
            .collect();
        let mut undecided: Vec<UndecidedPair> = Vec::new();
        let mut part_pairs: Vec<UndecidedPair> = Vec::new();

        let squared_distance = |a_index: usize, b_index: usize, bound: f32| -> Option<f32> {
            if let Some(dismissed) = self.dismissed {
                if dismissed.excludes(ids[a_index], ids[b_index]) {
                    return None;
                }
            }
            let a = rows[a_index].as_deref()?;
            let b = rows[b_index].as_deref()?;
            if a.len() != b.len() {
                return None;
            }
            squared_distance_within(a, b, bound)
        };

        let mut are_duplicates = |a_index: usize, b_index: usize| -> bool {
            let (duration_a, duration_b) = (durations[a_index], durations[b_index]);
            let bound = match (duration_a, duration_b) {
                (Some(a), Some(b)) if a.abs_diff(b) > SAME_RECORDING_LENGTH_TOLERANCE_MS as u64 => {
                    strict
                }
                _ => maximum,
            };
            let Some(distance) = squared_distance(a_index, b_index, bound) else {
                return false;
            };
            let audio_matches = distance <= strict;
            let separate_parts =
                (self.parts).is_some_and(|p| p.are_different(ids[a_index], ids[b_index]));
            let duplicate = may_be_one(separate_parts, facts[a_index], facts[b_index])
                && is_duplicate_verdict(
                    audio_matches,
                    true,
                    duration_a,
                    duration_b,
                    facts[a_index],
                    facts[b_index],
                );
            let open = match separate_parts {
                true => &mut part_pairs,
                false => &mut undecided,
            };
            if !duplicate && open.len() < self.max_undecided {
                open.push(UndecidedPair {
                    a: ids[b_index].to_owned(),
                    b: ids[a_index].to_owned(),
                    audio_matches,
                    separate_parts,
                });
            }
            duplicate
        };

        // Complete-link groups (A≈B and B≈C does not make A≈C), compared only within the duration
        // windows a binary search finds; unknown durations compare against every earlier row.
        let window = DUPLICATE_MAX_LENGTH_GAP_MS;
        let mut by_duration: Vec<usize> =
            (0..ids.len()).filter(|i| durations[*i].is_some()).collect();
        by_duration.sort_by_key(|i| (durations[*i].unwrap_or_default(), *i));
        let sorted: Vec<i64> = by_duration
            .iter()
            .map(|i| durations[*i].unwrap_or_default())
            .collect();
        let mut unknown: Vec<usize> = Vec::new();
        let mut groups: Vec<Vec<usize>> = Vec::new();
        let mut group_of: Vec<Option<usize>> = vec![None; ids.len()];
        let mut pair_checks: usize = 0;
        for candidate in 0..ids.len() {
            if candidate & 127 == 0 {
                self.check()?;
                progress(candidate, ids.len());
            }
            let duration = durations[candidate];
            let mut duplicate_prior: HashSet<usize> = HashSet::new();
            let mut consider = |prior: usize| -> Result<(), ScanError> {
                if pair_checks & 1023 == 0 {
                    self.check()?;
                }
                pair_checks = pair_checks.wrapping_add(1);
                if are_duplicates(candidate, prior) {
                    duplicate_prior.insert(prior);
                }
                Ok(())
            };
            match duration {
                None => {
                    for prior in 0..candidate {
                        consider(prior)?;
                    }
                }
                Some(duration) => {
                    for &prior in &unknown {
                        consider(prior)?;
                    }
                    let mut position =
                        sorted.partition_point(|d| *d < duration.saturating_sub(window));
                    let last = duration.saturating_add(window);
                    while position < sorted.len() && sorted[position] <= last {
                        let prior = by_duration[position];
                        position += 1;
                        if prior < candidate {
                            consider(prior)?;
                        }
                    }
                }
            }
            let mut candidates: Vec<usize> = duplicate_prior
                .iter()
                .filter_map(|p| group_of[*p])
                .collect();
            candidates.sort_unstable();
            candidates.dedup();
            let compatible = candidates
                .into_iter()
                .find(|g| groups[*g].iter().all(|m| duplicate_prior.contains(m)));
            let index = match compatible {
                Some(g) => {
                    groups[g].push(candidate);
                    g
                }
                None => {
                    groups.push(vec![candidate]);
                    groups.len() - 1
                }
            };
            group_of[candidate] = Some(index);
            if duration.is_none() {
                unknown.push(candidate);
            }
        }
        progress(ids.len(), ids.len());

        let mut found: Vec<Vec<String>> = groups
            .into_iter()
            .filter(|g| g.len() > 1)
            .map(|g| g.into_iter().map(|i| ids[i].to_owned()).collect())
            .collect();
        found.sort_by(|a: &Vec<String>, b: &Vec<String>| {
            b.len()
                .cmp(&a.len())
                .then_with(|| kt::compare_utf16(&a[0], &b[0]))
        });
        Ok(DuplicateScan {
            groups: found,
            undecided,
            separate_parts: part_pairs,
        })
    }
}

/// The squared distance of `a` and `b` when it is at most `bound`; checked every four dimensions,
/// which only delays a rejection (the sum is the same).
fn squared_distance_within(a: &[f32], b: &[f32], bound: f32) -> Option<f32> {
    let mut sum = 0.0f32;
    let blocked = a.len() - a.len() % 4;
    let mut d = 0;
    while d < blocked {
        let d0 = a[d] - b[d];
        let d1 = a[d + 1] - b[d + 1];
        let d2 = a[d + 2] - b[d + 2];
        let d3 = a[d + 3] - b[d + 3];
        sum += d0 * d0;
        sum += d1 * d1;
        sum += d2 * d2;
        sum += d3 * d3;
        if sum > bound {
            return None;
        }
        d += 4;
    }
    while d < a.len() {
        let difference = a[d] - b[d];
        sum += difference * difference;
        d += 1;
    }
    (sum <= bound).then_some(sum)
}

/// The groups of the plain scan with every default (`audioDuplicateGroups(vectors)`).
pub fn audio_duplicate_groups(vectors: &HashMap<String, Vec<f32>>) -> Vec<Vec<String>> {
    Scan::new(vectors).groups().unwrap_or_default()
}

const UNIT_ROW_TOLERANCE: f64 = 1e-4;

/// The row at unit length, or `None` for an empty, zero or non-finite row (`unitRowOrNull`). A
/// row already at unit length is borrowed as is.
fn unit_row_or_none(row: &[f32]) -> Option<Cow<'_, [f32]>> {
    if row.is_empty() {
        return None;
    }
    let mut squared = 0.0f64;
    for component in row {
        squared += f64::from(*component) * f64::from(*component);
    }
    if squared <= 0.0 || !squared.is_finite() {
        return None;
    }
    let scale = 1.0 / squared.sqrt();
    if (scale - 1.0).abs() < UNIT_ROW_TOLERANCE {
        return Some(Cow::Borrowed(row));
    }
    Some(Cow::Owned(
        row.iter().map(|v| (f64::from(*v) * scale) as f32).collect(),
    ))
}

/// A measured end may run this far past the file's declared duration (container rounding).
const SOUND_SPAN_SLACK_MS: i64 = 2_000;

/// The length of `span`'s sound, the silence at both edges left out, or `None` when there is no
/// span or it does not fit a file of `duration_ms` (`soundLengthMs`).
pub fn sound_length_ms(span: Option<SoundSpan>, duration_ms: Option<i64>) -> Option<i64> {
    let span = span.filter(SoundSpan::is_valid)?;
    if let Some(duration) = duration_ms.filter(|d| *d > 0) {
        if span.end_ms > duration + SOUND_SPAN_SLACK_MS {
            return None;
        }
    }
    Some(span.end_ms - span.start_ms)
}

/// Per-scan bounds on the evidence the finder gathers for undecided pairs
/// (`DuplicateEvidenceLimits`); [`EvidenceLimits::PHONE`] holds the phone's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EvidenceLimits {
    pub max_tag_reads: usize,
    /// Those of them spent on parts of one work, after all other pairs: few carry the one id that
    /// could join them.
    pub max_part_tag_reads: usize,
    pub tag_read_timeout_ms: u64,
    pub tag_read_budget_ms: i64,
    pub max_sound_measurements: usize,
    pub sound_measurement_timeout_ms: u64,
    pub sound_budget_ms: i64,
}

impl EvidenceLimits {
    pub const PHONE: EvidenceLimits = EvidenceLimits {
        max_tag_reads: 256,
        max_part_tag_reads: 64,
        tag_read_timeout_ms: 5_000,
        tag_read_budget_ms: 20_000,
        max_sound_measurements: 24,
        sound_measurement_timeout_ms: 30_000,
        sound_budget_ms: 90_000,
    };
}

impl Default for EvidenceLimits {
    fn default() -> Self {
        EvidenceLimits::PHONE
    }
}

type Reader<T> = Arc<dyn Fn(&str) -> Option<T> + Send + Sync>;

/// Where the evidence comes from. `read_ids` and `measure_sound_ms` each run on a thread of their
/// own under their time limit: one that panics, gives nothing or is late leaves its file unknown.
/// `known_sound_ms` is what playback measured already (it costs nothing). `now_ms` is the clock
/// the budgets are spent on.
#[derive(Clone)]
pub struct Gatherers {
    pub read_ids: Reader<TrackRecordingIds>,
    pub measure_sound_ms: Reader<i64>,
    pub known_sound_ms: Reader<i64>,
    pub limits: EvidenceLimits,
    pub now_ms: Arc<dyn Fn() -> i64 + Send + Sync>,
}

impl Gatherers {
    /// No stored sound lengths, the phone's limits, the monotonic clock.
    pub fn new(read_ids: Reader<TrackRecordingIds>, measure_sound_ms: Reader<i64>) -> Gatherers {
        let started = Instant::now();
        Gatherers {
            read_ids,
            measure_sound_ms,
            known_sound_ms: Arc::new(|_| None),
            limits: EvidenceLimits::PHONE,
            now_ms: Arc::new(move || started.elapsed().as_millis() as i64),
        }
    }
}

/// `reader(id)` on a thread of its own, or `None` where it panicked or took longer than
/// `timeout_ms` (`withTimeoutOrNull { gathered { … } }`). A late reader is left to finish on its
/// own; its answer is dropped.
fn gathered<T: Send + 'static>(reader: &Reader<T>, id: &str, timeout_ms: u64) -> Option<T> {
    let (tx, rx) = mpsc::channel();
    let reader = Arc::clone(reader);
    let id = id.to_owned();
    let spawned = std::thread::Builder::new()
        .name("lj-duplicates-evidence".into())
        .spawn(move || {
            let answer = catch_unwind(AssertUnwindSafe(|| reader(&id)))
                .ok()
                .flatten();
            let _ = tx.send(answer);
        });
    if spawned.is_err() {
        return None;
    }
    rx.recv_timeout(Duration::from_millis(timeout_ms))
        .ok()
        .flatten()
}

fn known(reader: &Reader<i64>, id: &str) -> Option<i64> {
    catch_unwind(AssertUnwindSafe(|| reader(id)))
        .ok()
        .flatten()
        .filter(|l| *l > 0)
}

const FIRST_SCAN_SHARE: f32 = 0.75;
const TAG_SHARE: f32 = 0.05;
const SOUND_SHARE: f32 = 0.1;

/// The finder's whole scan (`findAudioDuplicates`, TrackDuplicates.kt:404): the plain scan, then,
/// only for its undecided pairs, the files' recording ids, then, where the declared lengths still
/// disagree, their sound lengths, and one more scan when that evidence decides a pair. `parts`
/// keeps the different parts of one work apart in both scans: their tags are read for an equal
/// recording id, and no sound is measured for them.
/// `progress` runs from 0 to 1.
pub fn find_audio_duplicates(
    vectors: &HashMap<String, Vec<f32>>,
    durations_ms: &HashMap<String, i64>,
    dismissed: &Exclusions,
    parts: &ReleaseParts<'_>,
    gather: &Gatherers,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(f32),
) -> Result<Vec<Vec<String>>, ScanError> {
    let check = || {
        if cancel.load(Ordering::Relaxed) {
            Err(ScanError::Cancelled)
        } else {
            Ok(())
        }
    };
    let base = Scan::new(vectors)
        .durations(durations_ms)
        .dismissed(dismissed)
        .parts(parts)
        .cancel(cancel);
    let first = base.run(&mut |done, total| {
        if total > 0 {
            progress(FIRST_SCAN_SHARE * done as f32 / total as f32);
        }
    })?;
    if first.undecided.is_empty() && first.separate_parts.is_empty() {
        progress(1.0);
        return Ok(first.groups);
    }
    let limits = gather.limits;
    let now = || (gather.now_ms)();

    let mut ids: HashMap<String, TrackRecordingIds> = HashMap::new();
    let mut seen: HashSet<&str> = HashSet::new();
    let mut to_read: Vec<&str> = Vec::new();
    for (pairs, most) in [
        (&first.undecided, limits.max_tag_reads),
        (&first.separate_parts, limits.max_part_tag_reads),
    ] {
        let most = (to_read.len() + most).min(limits.max_tag_reads);
        for id in pairs.iter().flat_map(|p| [p.a.as_str(), p.b.as_str()]) {
            if to_read.len() < most && seen.insert(id) {
                to_read.push(id);
            }
        }
    }
    let reads_started = now();
    for (index, id) in to_read.iter().enumerate() {
        check()?;
        let left = limits.tag_read_budget_ms - (now() - reads_started);
        if left <= 0 {
            break;
        }
        let timeout = (left as u64).min(limits.tag_read_timeout_ms);
        if let Some(found) = gathered(&gather.read_ids, id, timeout).filter(|i| !i.is_empty()) {
            ids.insert((*id).to_owned(), found);
        }
        progress(FIRST_SCAN_SHARE + TAG_SHARE * (index + 1) as f32 / to_read.len() as f32);
    }

    let duration = |id: &str| durations_ms.get(id).copied().filter(|d| *d > 0);
    let evidence_of = |id: &str, sound: &HashMap<String, i64>| DuplicateEvidence {
        sound_ms: sound.get(id).copied(),
        ids: ids.get(id).cloned(),
    };
    let decides = |pair: &UndecidedPair, sound: &HashMap<String, i64>| {
        let (a, b) = (evidence_of(&pair.a, sound), evidence_of(&pair.b, sound));
        may_be_one(pair.separate_parts, Some(&a), Some(&b))
            && is_duplicate_verdict(
                pair.audio_matches,
                true,
                duration(&pair.a),
                duration(&pair.b),
                Some(&a),
                Some(&b),
            )
    };
    let none = HashMap::new();
    // Sound lengths can only win a pair whose audio meets the plain threshold and whose declared
    // lengths are both known.
    let wants_sound: Vec<&UndecidedPair> = first
        .undecided
        .iter()
        .filter(|p| {
            p.audio_matches
                && duration(&p.a).is_some()
                && duration(&p.b).is_some()
                && !decides(p, &none)
        })
        .collect();
    let mut sound: HashMap<String, i64> = HashMap::new();
    let mut unmeasurable: HashSet<String> = HashSet::new();
    let sound_started = now();
    let mut measured = 0usize;
    let mut sound_of =
        |id: &str, sound: &mut HashMap<String, i64>, measured: &mut usize| -> Option<i64> {
            if let Some(length) = sound.get(id) {
                return Some(*length);
            }
            if unmeasurable.contains(id) {
                return None;
            }
            if let Some(length) = known(&gather.known_sound_ms, id) {
                sound.insert(id.to_owned(), length);
                return Some(length);
            }
            let left = limits.sound_budget_ms - (now() - sound_started);
            if left <= 0 {
                unmeasurable.insert(id.to_owned());
                return None;
            }
            *measured += 1;
            let timeout = (left as u64).min(limits.sound_measurement_timeout_ms);
            let length = gathered(&gather.measure_sound_ms, id, timeout).filter(|l| *l > 0);
            match length {
                Some(l) => {
                    sound.insert(id.to_owned(), l);
                }
                None => {
                    unmeasurable.insert(id.to_owned());
                }
            }
            length
        };
    for (index, pair) in wants_sound.iter().enumerate() {
        check()?;
        // A decode is spent only when the pair's other side can be had too.
        let cached = [&pair.a, &pair.b]
            .iter()
            .filter(|id| {
                sound.contains_key(id.as_str()) || known(&gather.known_sound_ms, id).is_some()
            })
            .count();
        if measured + (2 - cached) > limits.max_sound_measurements {
            continue;
        }
        if sound_of(&pair.a, &mut sound, &mut measured).is_some() {
            sound_of(&pair.b, &mut sound, &mut measured);
        }
        progress(
            FIRST_SCAN_SHARE
                + TAG_SHARE
                + SOUND_SHARE * (index + 1) as f32 / wants_sound.len() as f32,
        );
    }

    // A second full scan only when the evidence turns at least one undecided pair into a duplicate.
    let mut open = first.undecided.iter().chain(&first.separate_parts);
    if !open.any(|p| decides(p, &sound)) {
        progress(1.0);
        return Ok(first.groups);
    }
    let mut evidence: HashMap<String, DuplicateEvidence> = HashMap::new();
    for id in ids.keys().chain(sound.keys()) {
        evidence.insert(id.clone(), evidence_of(id, &sound));
    }
    let second_start = FIRST_SCAN_SHARE + TAG_SHARE + SOUND_SHARE;
    let second = Scan {
        evidence: Some(&evidence),
        max_undecided: 0,
        ..base
    };
    second
        .run(&mut |done, total| {
            if total > 0 {
                progress(second_start + (1.0 - second_start) * done as f32 / total as f32);
            }
        })
        .map(|s| s.groups)
}

#[cfg(test)]
#[path = "scan_tests.rs"]
mod tests;
