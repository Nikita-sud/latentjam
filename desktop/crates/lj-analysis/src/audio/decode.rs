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

use lj_core::{Decoder, Error as CoreError};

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

/// Opens `path` with the first decoder that takes it; `None` when none does.
pub fn open(path: &Path) -> lj_core::Result<Option<(Box<dyn Decoder>, CodecKind)>> {
    for &(open, not_ours, kind, refine) in DECODERS {
        match open(path) {
            Err(e) if not_ours(&e) => {}
            Ok(d) => return Ok(Some((d, refine(path, kind)))),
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
    Ok(DecodedWindow {
        waveform,
        valid_samples,
    })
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
