// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The audio side of the analysis: a track's 960-d sound vector as the phone computes it
//! (`OnnxEmbeddingBackend.embedDecoded`, EmbeddingBackend.android.kt:262-418, and
//! `AndroidAudioDecoder.decodeWindowMono`/`decodeLoop`, AndroidAudioDecoder.kt:328-816).
//!
//! Per track: three 10-s windows starting at 20 %, 50 % and 80 % of (duration − 10 s), or one at
//! 0 when the duration is unknown or at most 10 s. Each window is decoded from its start, mixed to
//! mono, resampled to 32 kHz by linear interpolation, repeated or dropped when short
//! ([`coverage`]), run through `mnv4_audio.onnx` (retried at gain 0.5 and 0.25 when the output is
//! unusable), and the window vectors are summed and L2-normalized in float32. When every window
//! fails, the head of the file is tried once more.

pub mod coverage;
pub mod decode;
pub mod pcm;

use std::cell::RefCell;
use std::path::Path;
use std::sync::Arc;

use lj_infer::{Model, Options, Session, TensorView};

pub use coverage::{repeat, use_window, WindowUse};
pub use decode::{
    decode_window, window_from_pcm, CodecKind, DecodedWindow, TrackWindows, WindowError,
};

use crate::Error;

/// The model's sample rate.
pub const SAMPLE_RATE: u32 = 32_000;
/// One window: 10 s at 32 kHz.
pub const WINDOW_SAMPLES: usize = 320_000;
/// One window in milliseconds.
pub const WINDOW_MS: i64 = WINDOW_SAMPLES as i64 * 1000 / SAMPLE_RATE as i64;
/// Where the windows start, as fractions of (duration − one window).
pub const WINDOW_POSITIONS: [f64; 3] = [0.2, 0.5, 0.8];
/// The gains a window is tried at when the model's output is unusable.
pub const INFERENCE_GAINS: [f32; 3] = [1.0, 0.5, 0.25];
/// Width of a sound vector.
pub const EMBEDDING_DIM: usize = 960;
/// The audio store version (`AUDIO_MODEL_VERSION`, SmartModelVersion.kt); must match the asset
/// `embedding_version.txt`.
pub const AUDIO_MODEL_VERSION: &str = "mnv4-960-clean-a0-fma-v1-p50q4aq";

const INPUT_NAME: &str = "waveform";

/// The window start times of a track (EmbeddingBackend.android.kt:487-491): `Long * Double`,
/// truncated toward zero.
pub fn window_starts_ms(duration_ms: Option<i64>) -> Vec<i64> {
    match duration_ms {
        Some(d) if d > WINDOW_MS => {
            let span = d - WINDOW_MS;
            WINDOW_POSITIONS
                .iter()
                .map(|&f| (span as f64 * f) as i64)
                .collect()
        }
        _ => vec![0],
    }
}

/// Every component finite, and the float32 sum of squares finite and positive
/// (`isUsableEmbedding`).
pub fn is_usable_embedding(v: &[f32]) -> bool {
    let mut sum = 0f32;
    for &c in v {
        if !c.is_finite() {
            return false;
        }
        sum += c * c;
    }
    sum.is_finite() && sum > 0.0
}

/// `l2NormalizeInPlace`: float32 sum of squares, float32 square root, then a division per
/// component. `false` (and the vector untouched past the check) when it cannot be normalized.
pub fn l2_normalize_in_place(v: &mut [f32]) -> bool {
    let mut sum = 0f32;
    for &c in v.iter() {
        if !c.is_finite() {
            return false;
        }
        sum += c * c;
    }
    let norm = sum.sqrt();
    if !norm.is_finite() || norm <= 0.0 {
        return false;
    }
    for c in v.iter_mut() {
        *c /= norm;
    }
    true
}

/// Why a track has no sound vector. Only [`AudioError::Invalid`] is remembered across launches (as
/// a failure identity): it is a property of the file's bytes.
#[derive(Debug, Clone, PartialEq)]
pub enum AudioError {
    /// The model broke its contract (another output width): a bug, never remembered.
    Backend(String),
    /// The audio could not be read now (I/O); `track_local` when the file's own data failed.
    Unavailable {
        /// What failed.
        detail: String,
        /// Whether the file's own data, not the system, failed.
        track_local: bool,
    },
    /// The file's audio is unusable (undecodable, too short, silent to the model).
    Invalid(String),
}

impl std::fmt::Display for AudioError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AudioError::Backend(d) => write!(f, "backend: {d}"),
            AudioError::Unavailable { detail, .. } => write!(f, "unavailable: {detail}"),
            AudioError::Invalid(d) => write!(f, "invalid audio: {d}"),
        }
    }
}

/// The audio model, shared by every worker.
pub struct AudioModel {
    model: Arc<Model>,
}

impl AudioModel {
    /// From `mnv4_audio.onnx`'s bytes.
    pub fn new(bytes: &[u8]) -> Result<AudioModel, Error> {
        let model =
            Model::from_bytes(bytes).map_err(|e| Error::Model(format!("audio model: {e}")))?;
        Ok(AudioModel {
            model: Arc::new(model),
        })
    }

    /// From a file.
    pub fn load(path: &Path) -> Result<AudioModel, Error> {
        let bytes =
            std::fs::read(path).map_err(|e| Error::Model(format!("{}: {e}", path.display())))?;
        Self::new(&bytes)
    }

    /// A session for one thread.
    pub fn session(&self) -> AudioSession<'_> {
        AudioSession {
            session: Session::new(&self.model, Options::default()),
        }
    }
}

/// One thread's audio model.
pub struct AudioSession<'a> {
    session: Session<'a>,
}

/// Called between windows: `false` stops the track (it is then neither a vector nor a failure).
pub type Checkpoint<'a> = dyn FnMut() -> bool + 'a;

/// Gives the window starting at a time (ms): the decoder.
pub type WindowSource<'a> = dyn FnMut(i64) -> Result<DecodedWindow, WindowError> + 'a;

/// A track was stopped between windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stopped;

impl AudioSession<'_> {
    /// Runs one 320,000-sample window; the raw output row.
    pub fn run_window(&mut self, waveform: &[f32]) -> Result<Vec<f32>, AudioError> {
        let shape = [1, WINDOW_SAMPLES];
        let out = self
            .session
            .run(&[(INPUT_NAME, TensorView::f32(&shape, waveform))])
            .map_err(|e| AudioError::Backend(format!("inference failed: {e}")))?;
        let (_, t) = out
            .into_iter()
            .next()
            .ok_or_else(|| AudioError::Backend("the model gave no output".into()))?;
        let data = t
            .as_f32()
            .ok_or_else(|| AudioError::Backend("the model's output is not float".into()))?;
        // result[0]: the first row of [1, D].
        let width = t.shape.last().copied().unwrap_or(data.len());
        Ok(data[..width.min(data.len())].to_vec())
    }

    /// Frees the session's idle buffers (between tracks when memory matters).
    pub fn release_memory(&mut self) {
        self.session.release_memory();
    }

    /// `inferStable`: the window at gain 1, then 0.5, then 0.25 (the waveform scaled in place)
    /// until the output is usable.
    fn infer_stable(
        &mut self,
        waveform: &mut [f32],
        start_ms: i64,
        state: &mut Failures,
    ) -> Result<Option<Vec<f32>>, AudioError> {
        let mut applied = 1f32;
        for &target in &INFERENCE_GAINS {
            let scale = target / applied;
            if scale != 1.0 {
                for s in waveform.iter_mut() {
                    *s *= scale;
                }
            }
            applied = target;
            let embedding = self.run_window(waveform)?;
            if embedding.len() != EMBEDDING_DIM {
                state.backend = Some(format!(
                    "Model produced {}-dim embedding, expected {EMBEDDING_DIM}",
                    embedding.len()
                ));
                return Ok(None);
            }
            if is_usable_embedding(&embedding) {
                return Ok(Some(embedding));
            }
        }
        // Unlike a decode failure, this one replaces an earlier message (as on the phone).
        state.invalid = Some(format!(
            "Model produced a non-finite or zero-norm embedding at {start_ms}ms {}",
            waveform_summary(waveform, applied)
        ));
        Ok(None)
    }

    /// One window into `acc` (`tryWindow`). `may_be_short`: the window holds all the audio the
    /// file may have (its only window, or the head retry).
    fn try_window(
        &mut self,
        source: &mut WindowSource<'_>,
        start_ms: i64,
        may_be_short: bool,
        acc: &mut Accumulator,
    ) -> Result<(), AudioError> {
        match source(start_ms) {
            Ok(mut decoded) => {
                let valid = decoded.valid_samples;
                match use_window(valid, decoded.waveform.len(), may_be_short) {
                    WindowUse::AsDecoded => {}
                    WindowUse::Repeated => repeat(&mut decoded.waveform, valid),
                    WindowUse::Dropped => {
                        acc.failures.invalid.get_or_insert_with(|| {
                            format!(
                                "Window at {start_ms}ms decoded {valid} of {} samples",
                                decoded.waveform.len()
                            )
                        });
                        return Ok(());
                    }
                }
                if let Some(embedding) =
                    self.infer_stable(&mut decoded.waveform, start_ms, &mut acc.failures)?
                {
                    for (p, e) in acc.pooled.iter_mut().zip(&embedding) {
                        *p += *e;
                    }
                    acc.windows += 1;
                }
            }
            Err(WindowError::Invalid(detail)) => {
                acc.failures.invalid.get_or_insert(detail);
            }
            Err(WindowError::Unavailable {
                detail,
                track_local,
            }) => {
                acc.failures.unavailable.get_or_insert(detail);
                if !track_local {
                    acc.failures.unavailable_track_local = false;
                }
            }
        }
        Ok(())
    }

    /// The track's unit sound vector, the phone's arithmetic step for step. The windows come
    /// from [`TrackWindows`]: the samples of each are those of the file opened anew for it, as
    /// the phone does. `checkpoint` runs before each window; when it says stop, the track is
    /// [`Stopped`] (neither a vector nor a failure).
    pub fn embed(
        &mut self,
        path: &Path,
        duration_ms: Option<i64>,
        checkpoint: &mut Checkpoint<'_>,
    ) -> Result<Result<Vec<f32>, AudioError>, Stopped> {
        let windows = RefCell::new(TrackWindows::new(path, SAMPLE_RATE, WINDOW_SAMPLES));
        self.embed_windows(&windows, duration_ms, checkpoint)
    }

    /// [`embed`](Self::embed) over windows the caller keeps a hand on: a checkpoint about to wait
    /// for long lets the file go with [`TrackWindows::release`].
    pub fn embed_windows(
        &mut self,
        windows: &RefCell<TrackWindows<'_>>,
        duration_ms: Option<i64>,
        checkpoint: &mut Checkpoint<'_>,
    ) -> Result<Result<Vec<f32>, AudioError>, Stopped> {
        let mut source = |start_ms: i64| windows.borrow_mut().window(start_ms);
        self.embed_with(&mut source, duration_ms, checkpoint)
    }

    /// [`embed`](Self::embed) over any window source (a stand-in decoder, tests).
    pub fn embed_with(
        &mut self,
        source: &mut WindowSource<'_>,
        duration_ms: Option<i64>,
        checkpoint: &mut Checkpoint<'_>,
    ) -> Result<Result<Vec<f32>, AudioError>, Stopped> {
        let mut acc = Accumulator {
            pooled: vec![0f32; EMBEDDING_DIM],
            windows: 0,
            failures: Failures::default(),
        };
        let single = crate::identity::is_single_window(duration_ms);
        for start in window_starts_ms(duration_ms) {
            if !checkpoint() {
                return Err(Stopped);
            }
            if let Err(e) = self.try_window(source, start, single, &mut acc) {
                return Ok(Err(e));
            }
        }
        // Some files reject random access though they decode from the head: the beginning is
        // tried only after every preferred window failed.
        if acc.windows == 0 && duration_ms.is_some_and(|d| d > WINDOW_MS) {
            if !checkpoint() {
                return Err(Stopped);
            }
            if let Err(e) = self.try_window(source, 0, true, &mut acc) {
                return Ok(Err(e));
            }
        }
        if acc.windows == 0 {
            return Ok(Err(acc.failures.zero_windows_error()));
        }
        if !l2_normalize_in_place(&mut acc.pooled) {
            return Ok(Err(AudioError::Invalid(
                "Pooled embedding was non-finite or zero-norm".into(),
            )));
        }
        Ok(Ok(acc.pooled))
    }
}

struct Accumulator {
    pooled: Vec<f32>,
    windows: usize,
    failures: Failures,
}

/// The first failure of each kind across a track's windows.
#[derive(Debug)]
struct Failures {
    backend: Option<String>,
    unavailable: Option<String>,
    unavailable_track_local: bool,
    invalid: Option<String>,
}

impl Default for Failures {
    fn default() -> Self {
        Failures {
            backend: None,
            unavailable: None,
            unavailable_track_local: true,
            invalid: None,
        }
    }
}

impl Failures {
    /// `zeroSuccessfulAudioWindowsError`: backend first, then a transient failure, then invalid.
    fn zero_windows_error(self) -> AudioError {
        if let Some(b) = self.backend {
            AudioError::Backend(b)
        } else if let Some(u) = self.unavailable {
            AudioError::Unavailable {
                detail: u,
                track_local: self.unavailable_track_local,
            }
        } else if let Some(i) = self.invalid {
            AudioError::Invalid(i)
        } else {
            AudioError::Unavailable {
                detail: "No audio decode attempt completed".into(),
                track_local: false,
            }
        }
    }
}

fn waveform_summary(waveform: &[f32], applied_gain: f32) -> String {
    let mut peak = 0f32;
    let mut sum = 0f64;
    let mut non_zero = 0;
    for &s in waveform {
        let a = s.abs();
        if a > peak {
            peak = a;
        }
        sum += f64::from(s) * f64::from(s);
        if a > 1e-6 {
            non_zero += 1;
        }
    }
    let rms = (sum / waveform.len() as f64).sqrt() as f32;
    let inverse = 1f32 / applied_gain;
    format!(
        "(peak={}, rms={}, nonZero={non_zero})",
        peak * inverse,
        rms * inverse
    )
}

#[cfg(test)]
pub(crate) mod tests;
