// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! One analysis window from a file: the phone's `decodeWindowMono` (AndroidAudioDecoder.kt:328-457)
//! over the app's own decoders.
//!
//! The file is opened, moved to the window's start (only when it is past 0), and decoded block by
//! block until 10 s plus 100 ms of source audio are in hand or the file ends. Each block is mixed
//! to mono the way the phone's decoder path for that format does it, and the whole is resampled
//! to 32 kHz. Memory per window: the decoder's state, one block, and at most ~10.1 s of mono
//! source samples (plus one block) — never the whole track.
//!
//! Where the phone and this differ (and the bytes cannot be equal):
//! - Android's platform codecs (everything except ALAC) hand the analysis 16-bit PCM; the desktop
//!   decoders give float. The float is brought to 16 bits here the way the phone does it per
//!   format ([`CodecKind`]), which reproduces the phone's windows of WAV and FLAC bit for bit; a
//!   lossy codec's decoded values differ anyway (another decoder implementation).
//! - The phone seeks with `SEEK_TO_PREVIOUS_SYNC` and does not trim, so its window starts at the
//!   sync frame at or before the start (for MP3 a frame of 1152 samples; for FLAC a frame of
//!   typically 4096; for VBR MP3 with a Xing table, wherever the table points). The desktop
//!   decoders seek to the exact sample.
//! - Encoder delay and padding are trimmed by the desktop decoders (MP3 LAME tag, AAC/Opus
//!   pre-roll); whether the phone's extractor trims them depends on the Android version.
//! - More than two channels: both sides take the plain average of every channel the decoder
//!   gives, the LFE included (`monoFromPcm16` / `monoFromFloat`: sum over the channels divided by
//!   their count), which is independent of the channels' order, so the desktop decoders' canonical
//!   order changes nothing here. It is not the playback downmix (`lj_audio::downmix`, BS.775
//!   without LFE), on purpose: the analysis follows the phone. What differs is how many channels
//!   the phone's decoder hands over: if Android's platform AAC decoder folds 5.1 to stereo itself
//!   (not verified; it depends on the device and on Media3's channel settings), the phone averages
//!   that stereo pair while the desktop averages all six channels of its own multichannel AAC
//!   decode.
//! - Matroska/WebM: Android's extractor reads the container and hands the track to the same
//!   platform codec as the codec's own container would, so each Matroska track is mixed along
//!   its codec's path ([`matroska_kind`]): FLAC and integer PCM as platform integer, float PCM
//!   as platform float, Opus, Vorbis, AAC and MPEG as platform lossy; ALAC (no platform codec
//!   on the phone) as the app's own. Every path averages the channels (sum / channels).

use std::path::Path;

use lj_core::{Decoder, Error as CoreError, SeekWarmup};

use super::pcm::{
    mono_from_float, mono_from_pcm16, resample_linear, to_pcm16, to_pcm16_truncating,
};

/// Which of the phone's decode paths a format takes, and how its samples reach 16 bits there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodecKind {
    /// A platform codec over integer PCM (WAV, FLAC, Ogg FLAC, AIFF): Android hands the analysis
    /// 16-bit PCM cut from deeper samples by truncation (measured: the phone's windows of 24-bit
    /// FLAC and WAV are reproduced bit for bit with truncation, not with rounding).
    PlatformInteger,
    /// A platform codec over float WAV: rounded to 16 bits (measured bit-equal on the phone's
    /// float WAV windows).
    PlatformFloat,
    /// A platform lossy codec (MP3, AAC, Vorbis, Opus): 16-bit output of another decoder; the
    /// float is rounded to the nearest step as a stand-in (the values differ anyway).
    PlatformLossy,
    /// The app's own decoder (Apple Lossless): integer PCM divided by 2^(bits−1), averaged in
    /// `monoFromPcmBytes` — the same floats the desktop ALAC decoder gives.
    AppOwned,
}

/// A decoded, resampled window.
#[derive(Debug, Clone, PartialEq)]
pub struct DecodedWindow {
    /// Exactly the requested sample count, zero past the audio.
    pub waveform: Vec<f32>,
    /// How many leading samples the audio covered.
    pub valid_samples: usize,
}

/// Why a window has no audio (`AudioDecodeResult.InvalidAudio` / `.Unavailable`).
#[derive(Debug, Clone, PartialEq)]
pub enum WindowError {
    /// The file's own bytes cannot give this window (remembered as a failure of the file).
    Invalid(String),
    /// Not readable now (missing, no permission, I/O). `track_local`: the file's own data failed.
    Unavailable {
        /// What failed.
        detail: String,
        /// Whether the file's own data, not the system, failed.
        track_local: bool,
    },
}

type Open = fn(&Path) -> lj_core::Result<Box<dyn Decoder>>;
type NotOurs = fn(&CoreError) -> bool;
/// The path for one file, given the decoder's usual one.
type Refine = fn(&Path, CodecKind) -> CodecKind;

fn as_listed(_: &Path, kind: CodecKind) -> CodecKind {
    kind
}

/// WAV of float samples takes the platform float path.
fn float_wav(path: &Path, kind: CodecKind) -> CodecKind {
    if is_float_wav(path) {
        CodecKind::PlatformFloat
    } else {
        kind
    }
}

/// A Matroska track takes the path its codec takes in its own container.
pub fn matroska_kind(path: &Path, kind: CodecKind) -> CodecKind {
    match lj_codec_mkv::audio_codec_id(path).as_deref() {
        Ok("A_FLAC") => CodecKind::PlatformInteger,
        Ok(id) if id.starts_with("A_PCM/INT/") => CodecKind::PlatformInteger,
        Ok("A_PCM/FLOAT/IEEE") => CodecKind::PlatformFloat,
        Ok("A_ALAC") => CodecKind::AppOwned,
        _ => kind,
    }
}

/// The app's decoders in `lj_audio::AppDecoders`' order (that crate also brings the sound output,
/// so the list is repeated here rather than depended on), with the phone's path for each.
const DECODERS: &[(Open, NotOurs, CodecKind, Refine)] = &[
    (
        lj_codecs::open,
        lj_codecs::is_not_our_format,
        CodecKind::PlatformInteger,
        float_wav,
    ),
    (
        lj_codec_alac::open,
        lj_codec_alac::is_not_our_format,
        CodecKind::AppOwned,
        as_listed,
    ),
    (
        lj_codec_vorbis::open,
        lj_codec_vorbis::is_not_our_format,
        CodecKind::PlatformLossy,
        as_listed,
    ),
    (
        lj_codec_opus::open,
        lj_codec_opus::is_not_our_format,
        CodecKind::PlatformLossy,
        as_listed,
    ),
    (
        lj_codec_mkv::open,
        lj_codec_mkv::is_not_our_format,
        CodecKind::PlatformLossy,
        matroska_kind,
    ),
    (
        lj_codec_aac::open,
        lj_codec_aac::is_not_our_format,
        CodecKind::PlatformLossy,
        as_listed,
    ),
    (
        lj_codec_mp3::open,
        lj_codec_mp3::is_not_our_format,
        CodecKind::PlatformLossy,
        as_listed,
    ),
];

/// A WAV file of float samples.
fn is_float_wav(path: &Path) -> bool {
    matches!(lj_codecs::sniff(path), Ok(lj_codecs::Format::Wav))
        && lj_codecs::wav::open_reader(path).is_ok_and(|r| r.layout().encoding.is_float())
}

/// The warm-up of the analysis' seeks. The stored sound vectors were made with the frozen one, in
/// which a window of an HE-AAC v2 file starts mono for up to a second (and one of HE-AAC in
/// Matroska may start without its highs). The full one that playback has gives other samples, so
/// other vectors: switching is this line and a new analysis of those files, together.
pub const SEEK_WARMUP: SeekWarmup = SeekWarmup::Frozen;

/// Opens `path` with the first decoder that takes it; `None` when none does.
pub fn open(path: &Path) -> lj_core::Result<Option<(Box<dyn Decoder>, CodecKind)>> {
    Ok(open_first(path)?.map(|o| (o.decoder, o.kind)))
}

/// A decoder as [`open`] found it, with its place in [`DECODERS`].
struct Opened {
    decoder: Box<dyn Decoder>,
    kind: CodecKind,
    which: usize,
}

fn open_first(path: &Path) -> lj_core::Result<Option<Opened>> {
    for (which, &(open, not_ours, kind, refine)) in DECODERS.iter().enumerate() {
        match open(path) {
            Err(e) if not_ours(&e) => {}
            Ok(mut decoder) => {
                decoder.set_seek_warmup(SEEK_WARMUP);
                return Ok(Some(Opened {
                    decoder,
                    kind: refine(path, kind),
                    which,
                }));
            }
            Err(e) => return Err(e),
        }
    }
    Ok(None)
}

/// The track length the container states, for a file whose library entry has none.
pub fn probe_duration_ms(path: &Path) -> Result<Option<u64>, WindowError> {
    match open(path) {
        Ok(Some((d, _))) => Ok(d.duration_ms()),
        Ok(None) => Err(WindowError::Invalid("No decoder for this format".into())),
        Err(e) => Err(classify(&e, 0)),
    }
}

/// `classifyAudioDecodeException` for the desktop's errors: missing or unreadable files stay
/// retryable; a container the decoder rejects is the file's own (invalid, remembered).
fn classify(e: &CoreError, start_ms: i64) -> WindowError {
    let detail = format!("{e} at {start_ms}ms");
    match e {
        CoreError::Io(io) => {
            use std::io::ErrorKind::*;
            let access = matches!(io.kind(), NotFound | PermissionDenied);
            // A short or broken read inside the file is its own data.
            let own = matches!(io.kind(), UnexpectedEof | InvalidData);
            if own && !access {
                WindowError::Invalid(detail)
            } else {
                WindowError::Unavailable {
                    detail,
                    track_local: false,
                }
            }
        }
        CoreError::Unsupported(_) | CoreError::Decode(_) | CoreError::Format(_) => {
            WindowError::Invalid(detail)
        }
        CoreError::Device(_) => WindowError::Unavailable {
            detail,
            track_local: false,
        },
    }
}

/// The source frames one window needs: `targetSamples * rate / targetRate` (in Long, truncated)
/// plus 100 ms, so interpolation never reads past the end.
pub fn source_needed(target_samples: usize, source_rate: u32, target_rate: u32) -> usize {
    (target_samples as u64 * u64::from(source_rate) / u64::from(target_rate)) as usize
        + (source_rate / 10) as usize
}

/// Mixes one interleaved block to mono along the phone's path for `kind`.
pub fn block_to_mono(
    block: &[f32],
    channels: usize,
    kind: CodecKind,
    scratch: &mut Vec<i16>,
) -> Vec<f32> {
    match kind {
        CodecKind::PlatformInteger => {
            scratch.clear();
            scratch.extend(block.iter().map(|&s| to_pcm16_truncating(s)));
            mono_from_pcm16(scratch, channels)
        }
        CodecKind::PlatformFloat | CodecKind::PlatformLossy => {
            scratch.clear();
            scratch.extend(block.iter().map(|&s| to_pcm16(s)));
            mono_from_pcm16(scratch, channels)
        }
        // The app's decoder's floats are integer / 2^(bits-1), in [-1, 1): monoFromPcmBytes' sum
        // and division, which `mono_from_float` does too (its clamp never acts on them).
        CodecKind::AppOwned => mono_from_float(block, channels),
    }
}

/// Whether a decoder of [`DECODERS`], after a window was read from it, gives for a seek to a
/// later window exactly the samples a fresh open and the same seek give. A `true` rests on the
/// decoder's seek rebuilding every piece of state its output depends on (see [`TrackWindows`])
/// and on the window digests of both ways agreeing bit for bit on a synthetic library. AAC does
/// not: the noise its bands of substituted noise are filled with comes from one generator that
/// runs on through every seek, so after a window it is other noise of the same level than after
/// an open (every second and third window of the synthetic set; with the generator set back they
/// are equal bit for bit), and parametric stereo keeps its last parameters too. So it is opened
/// anew; Matroska hands its packets to the same decoders
/// and learns cluster positions while it reads, so it is opened anew too.
const REUSABLE: [bool; 7] = [true, true, true, true, false, false, true];

/// The windows of one track, in the order the analysis asks for them. The phone opens the file
/// anew for each window; here the decoder of one window is kept for the next one when that one
/// starts later in the file and the decoder is one of those whose seek leaves no trace of what
/// was read before ([`REUSABLE`]): a seek restarts the decoder's state at a sync point before
/// the target and decodes its pre-roll again (MP3: the frames before it and the bit reservoir
/// from scratch, found by the same walk of frame headers; Vorbis: no overlap, the first packet
/// only primes; Opus: a new decoder and 80 ms of pre-roll; FLAC, ALAC and PCM keep no state
/// between frames; the Ogg links are found once at the open). Any other window (the first one,
/// the head, an earlier start, one after a failed or damaged window, every window of AAC and
/// Matroska) opens the file again, with the decoder that took it the first time: the decoders
/// before it in the chain said "not ours" then and would again.
pub struct TrackWindows<'a> {
    path: &'a Path,
    target_rate: u32,
    target_samples: usize,
    /// The decoder that took the file, and its path.
    chosen: Option<(usize, CodecKind)>,
    /// The decoder of the last window and where it started, when it may serve the next one.
    kept: Option<(Box<dyn Decoder>, i64)>,
}

impl<'a> TrackWindows<'a> {
    /// The windows of the file at `path`, resampled to `target_rate`, `target_samples` long.
    pub fn new(path: &'a Path, target_rate: u32, target_samples: usize) -> Self {
        TrackWindows {
            path,
            target_rate,
            target_samples,
            chosen: None,
            kept: None,
        }
    }

    /// Closes the file if it is kept open for the next window, which then opens it again as if
    /// for the first time (it may have been replaced by then). For a wait between two windows: a
    /// pause, and also the short rests while music plays (the scheduler's checkpoint says why).
    pub fn release(&mut self) {
        self.kept = None;
        self.chosen = None;
    }

    /// Whether the file is kept open for the next window.
    #[cfg(test)]
    pub(crate) fn holds_the_file(&self) -> bool {
        self.kept.is_some()
    }

    /// Opens the file the way [`open`] does, starting with the decoder that took it before.
    fn open(&mut self) -> lj_core::Result<Option<(Box<dyn Decoder>, CodecKind)>> {
        if let Some((which, kind)) = self.chosen {
            let (open, not_ours, _, _) = DECODERS[which];
            match open(self.path) {
                Ok(mut d) => {
                    d.set_seek_warmup(SEEK_WARMUP);
                    return Ok(Some((d, kind)));
                }
                // Not the file it was a moment ago: the whole chain again.
                Err(e) if not_ours(&e) => self.chosen = None,
                Err(e) => return Err(e),
            }
        }
        Ok(open_first(self.path)?.map(|o| {
            self.chosen = Some((o.which, o.kind));
            (o.decoder, o.kind)
        }))
    }

    /// The window starting at `start_ms`: exactly what [`decode_window`] gives for it.
    pub fn window(&mut self, start_ms: i64) -> Result<DecodedWindow, WindowError> {
        let kept = self.kept.take();
        let mut decoder = match kept {
            Some((d, last)) if start_ms > 0 && start_ms > last => d,
            _ => match self.open() {
                Ok(Some((d, _))) => d,
                Ok(None) => {
                    return Err(WindowError::Invalid(format!(
                        "No decoder for this format at {start_ms}ms"
                    )))
                }
                Err(e) => return Err(classify(&e, start_ms)),
            },
        };
        let (which, kind) = self
            .chosen
            .expect("an open decoder has a place in the chain");
        let (result, clean) = decode_into(
            decoder.as_mut(),
            kind,
            start_ms,
            self.target_rate,
            self.target_samples,
        );
        if clean && result.is_ok() && REUSABLE[which] {
            self.kept = Some((decoder, start_ms));
        }
        result
    }
}

/// Decodes the window starting at `start_ms` of the file at `path`.
pub fn decode_window(
    path: &Path,
    start_ms: i64,
    target_rate: u32,
    target_samples: usize,
) -> Result<DecodedWindow, WindowError> {
    let (mut decoder, kind) = match open(path) {
        Ok(Some(opened)) => opened,
        Ok(None) => {
            return Err(WindowError::Invalid(format!(
                "No decoder for this format at {start_ms}ms"
            )))
        }
        Err(e) => return Err(classify(&e, start_ms)),
    };
    decode_from(
        decoder.as_mut(),
        kind,
        start_ms,
        target_rate,
        target_samples,
    )
}

/// [`decode_window`] over an open decoder.
pub fn decode_from(
    decoder: &mut dyn Decoder,
    kind: CodecKind,
    start_ms: i64,
    target_rate: u32,
    target_samples: usize,
) -> Result<DecodedWindow, WindowError> {
    decode_into(decoder, kind, start_ms, target_rate, target_samples).0
}

/// [`decode_from`], and whether the decoder read the window without meeting damage (an error
/// that ends the window early).
fn decode_into(
    decoder: &mut dyn Decoder,
    kind: CodecKind,
    start_ms: i64,
    target_rate: u32,
    target_samples: usize,
) -> (Result<DecodedWindow, WindowError>, bool) {
    match decode_steps(decoder, kind, start_ms, target_rate, target_samples) {
        Ok((window, clean)) => (Ok(window), clean),
        Err(e) => (Err(e), false),
    }
}

fn decode_steps(
    decoder: &mut dyn Decoder,
    kind: CodecKind,
    start_ms: i64,
    target_rate: u32,
    target_samples: usize,
) -> Result<(DecodedWindow, bool), WindowError> {
    let format = decoder.format();
    let rate = format.sample_rate;
    let channels = usize::from(format.channels);
    if rate == 0 || channels == 0 {
        return Err(WindowError::Invalid(format!(
            "Decoder reported invalid PCM format: rate={rate} channels={channels}"
        )));
    }
    if start_ms > 0 {
        decoder
            .seek(start_ms as u64)
            .map_err(|e| classify(&e, start_ms))?;
    }
    let needed = source_needed(target_samples, rate, target_rate);
    let mut source: Vec<f32> = Vec::with_capacity(needed + 8192);
    let mut block = Vec::new();
    let mut scratch = Vec::new();
    let mut clean = true;
    while source.len() < needed {
        match decoder.read(&mut block) {
            Ok(0) => break,
            Ok(_) => source.extend(block_to_mono(&block, channels, kind, &mut scratch)),
            // A damaged stream ends the window with what was read (as the phone's own decoder
            // path does); with nothing read, the window has no valid PCM.
            Err(e @ (CoreError::Decode(_) | CoreError::Format(_))) => {
                if source.is_empty() {
                    return Err(classify(&e, start_ms));
                }
                clean = false;
                break;
            }
            Err(e) => return Err(classify(&e, start_ms)),
        }
    }
    if source.is_empty() {
        return Err(WindowError::Invalid(format!(
            "Decoder produced no valid PCM at {start_ms}ms"
        )));
    }
    let (waveform, valid_samples) = resample_linear(&source, rate, target_rate, target_samples);
    Ok((
        DecodedWindow {
            waveform,
            valid_samples,
        },
        clean,
    ))
}

/// A window cut from PCM already in memory (interleaved, at `rate`), along the same path: for a
/// stand-in decoder (the ffmpeg comparison) and for tests. `start_frame` is where the window's
/// audio begins.
pub fn window_from_pcm(
    interleaved: &[f32],
    rate: u32,
    channels: usize,
    start_frame: usize,
    kind: CodecKind,
    target_rate: u32,
    target_samples: usize,
) -> DecodedWindow {
    let needed = source_needed(target_samples, rate, target_rate);
    let from = (start_frame * channels).min(interleaved.len());
    let to = (from + needed * channels).min(interleaved.len());
    let mut scratch = Vec::new();
    let source = block_to_mono(&interleaved[from..to], channels, kind, &mut scratch);
    let (waveform, valid_samples) = resample_linear(&source, rate, target_rate, target_samples);
    DecodedWindow {
        waveform,
        valid_samples,
    }
}
