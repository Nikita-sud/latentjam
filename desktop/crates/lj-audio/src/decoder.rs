// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

use std::fs::File;
use std::path::Path;

use lj_core::{Decoder, DecoderFactory, Error, PcmFormat, Result};
use symphonia::core::codecs::audio::{AudioDecoder, AudioDecoderOptions};
use symphonia::core::codecs::CodecParameters;
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::units::{Time, TimeBase};

/// Opens [`SymphoniaDecoder`]s.
#[derive(Default)]
pub struct SymphoniaFactory;

impl DecoderFactory for SymphoniaFactory {
    fn open(&self, path: &Path) -> Result<Box<dyn Decoder>> {
        Ok(Box::new(SymphoniaDecoder::open(path)?))
    }
}

/// The app's decoders: its own (WAV, AIFF, FLAC, Ogg FLAC, Vorbis, MPEG audio, ALAC) by the
/// file's content, and symphonia for the one format that has no own decoder yet (AAC in MP4).
pub struct AppDecoders;

impl DecoderFactory for AppDecoders {
    fn open(&self, path: &Path) -> Result<Box<dyn Decoder>> {
        if is_mp4(path) {
            // ALAC is decoded by own code; AAC still goes to symphonia.
            return match lj_codec_alac::open(path) {
                Err(e) if lj_codec_alac::is_not_our_format(&e) => SymphoniaFactory.open(path),
                other => other,
            };
        }
        match lj_codec_alac::open(path) {
            // ALAC in a CAF file.
            Err(e) if lj_codec_alac::is_not_our_format(&e) => {}
            other => return other,
        }
        match lj_codecs::open(path) {
            Err(e) if lj_codecs::is_not_our_format(&e) => {}
            other => return other,
        }
        match lj_codec_vorbis::open(path) {
            Err(e) if lj_codec_vorbis::is_not_our_format(&e) => {}
            other => return other,
        }
        // MPEG audio has no signature, so it is asked last.
        match lj_codec_mp3::open(path) {
            Err(e) if lj_codec_mp3::is_not_our_format(&e) => {
                Err(Error::Unsupported("format not supported yet".into()))
            }
            other => other,
        }
    }
}

/// True for an ISO base media file (`ftyp` box first).
fn is_mp4(path: &Path) -> bool {
    use std::io::Read;
    let mut head = [0u8; 8];
    File::open(path)
        .and_then(|mut f| f.read_exact(&mut head))
        .is_ok()
        && &head[4..8] == b"ftyp"
}

/// Decodes one file with symphonia.
pub struct SymphoniaDecoder {
    reader: Box<dyn FormatReader>,
    decoder: Box<dyn AudioDecoder>,
    track_id: u32,
    time_base: Option<TimeBase>,
    format: PcmFormat,
    duration_ms: Option<u64>,
    /// Samples decoded while opening (to learn the real format), handed out by the first read.
    pending: Vec<f32>,
}

/// After this many broken packets in a row the file counts as unplayable.
const MAX_BAD_PACKETS: u32 = 20;

fn map_err(e: SymError) -> Error {
    match e {
        SymError::IoError(e) => Error::Io(e),
        SymError::Unsupported(what) => {
            Error::Unsupported(format!("format not supported yet ({what})"))
        }
        other => Error::Decode(other.to_string()),
    }
}

impl SymphoniaDecoder {
    pub fn open(path: &Path) -> Result<SymphoniaDecoder> {
        let file = File::open(path)?;
        let mss = MediaSourceStream::new(Box::new(file), Default::default());
        let mut hint = Hint::new();
        if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            hint.with_extension(ext);
        }
        let reader = symphonia::default::get_probe()
            .probe(
                &hint,
                mss,
                FormatOptions::default(),
                MetadataOptions::default(),
            )
            .map_err(map_err)?;
        let track = reader
            .default_track(TrackType::Audio)
            .ok_or_else(|| Error::Unsupported("no audio track".into()))?;
        let Some(CodecParameters::Audio(params)) = &track.codec_params else {
            return Err(Error::Unsupported("no audio track".into()));
        };
        let decoder = symphonia::default::get_codecs()
            .make_audio_decoder(params, &AudioDecoderOptions::default())
            .map_err(|e| match e {
                // Opus lands here: the container is read, the codec is not available.
                SymError::Unsupported(_) => Error::Unsupported("format not supported yet".into()),
                other => map_err(other),
            })?;
        let track_id = track.id;
        let time_base = track.time_base;
        let rate_hint = params.sample_rate;
        let duration_ms = match (track.num_frames, rate_hint) {
            (Some(n), Some(r)) if r > 0 => Some(n * 1000 / u64::from(r)),
            _ => match (track.duration, time_base) {
                (Some(d), Some(tb)) => tb.calc_duration(d).map(|t| t.as_millis().max(0) as u64),
                _ => None,
            },
        };
        let mut me = SymphoniaDecoder {
            reader,
            decoder,
            track_id,
            time_base,
            format: PcmFormat {
                sample_rate: 0,
                channels: 0,
            },
            duration_ms,
            pending: Vec::new(),
        };
        // Containers do not always state rate and channels; the first decoded block always does.
        let mut first = Vec::new();
        match me.decode_next(&mut first)? {
            Some(fmt) => {
                me.format = fmt;
                me.pending = first;
            }
            None => return Err(Error::Decode("no audio in file".into())),
        }
        Ok(me)
    }

    /// Decodes the next non-empty block into `out`; `None` at the end of the file.
    fn decode_next(&mut self, out: &mut Vec<f32>) -> Result<Option<PcmFormat>> {
        let mut bad = 0;
        loop {
            let packet = match self.reader.next_packet() {
                Ok(Some(p)) => p,
                Ok(None) => return Ok(None),
                Err(SymError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                    return Ok(None)
                }
                Err(e) => return Err(map_err(e)),
            };
            if packet.track_id != self.track_id {
                continue;
            }
            match self.decoder.decode(&packet) {
                Ok(buf) => {
                    if buf.frames() == 0 {
                        continue;
                    }
                    let spec = buf.spec();
                    let fmt = PcmFormat {
                        sample_rate: spec.rate(),
                        channels: spec.channels().count() as u16,
                    };
                    buf.copy_to_vec_interleaved(out);
                    return Ok(Some(fmt));
                }
                // One damaged packet should cost a click, not the track.
                Err(SymError::DecodeError(msg)) => {
                    bad += 1;
                    if bad > MAX_BAD_PACKETS {
                        return Err(Error::Decode(msg.to_string()));
                    }
                }
                Err(e) => return Err(map_err(e)),
            }
        }
    }
}

impl Decoder for SymphoniaDecoder {
    fn format(&self) -> PcmFormat {
        self.format
    }

    fn duration_ms(&self) -> Option<u64> {
        self.duration_ms
    }

    fn read(&mut self, out: &mut Vec<f32>) -> Result<usize> {
        let ch = usize::from(self.format.channels.max(1));
        if !self.pending.is_empty() {
            std::mem::swap(out, &mut self.pending);
            self.pending.clear();
            return Ok(out.len() / ch);
        }
        match self.decode_next(out)? {
            Some(fmt) if fmt == self.format => Ok(out.len() / ch),
            Some(fmt) => Err(Error::Unsupported(format!(
                "format changes inside the file ({} Hz/{} ch to {} Hz/{} ch)",
                self.format.sample_rate, self.format.channels, fmt.sample_rate, fmt.channels
            ))),
            None => {
                out.clear();
                Ok(0)
            }
        }
    }

    fn seek(&mut self, ms: u64) -> Result<u64> {
        let to = SeekTo::Time {
            time: Time::from_millis_u64(ms),
            track_id: Some(self.track_id),
        };
        let seeked = self.reader.seek(SeekMode::Accurate, to).map_err(map_err)?;
        self.decoder.reset();
        self.pending.clear();
        let actual = self
            .time_base
            .and_then(|tb| tb.calc_time(seeked.actual_ts))
            .map(|t| t.as_millis().max(0) as u64)
            .unwrap_or(ms);
        Ok(actual)
    }
}
