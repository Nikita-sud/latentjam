// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

use std::path::Path;

use lj_core::{Decoder, DecoderFactory, Error, Result};

/// The app's decoders, all its own, chosen by the file's content: WAV, AIFF, FLAC and Ogg FLAC
/// (`lj-codecs`), ALAC in MP4 and CAF, AAC in MP4 and ADTS, Vorbis, Opus, MPEG audio, and
/// Matroska/WebM audio (`lj-codec-mkv`, over the same codecs).
pub struct AppDecoders;

type Open = fn(&Path) -> Result<Box<dyn Decoder>>;
type NotOurs = fn(&Error) -> bool;

/// In the order they are asked. MPEG audio has no signature, so it comes last; ADTS has a weak
/// one, so AAC comes right before it.
const DECODERS: &[(Open, NotOurs)] = &[
    (lj_codecs::open, lj_codecs::is_not_our_format),
    (lj_codec_alac::open, lj_codec_alac::is_not_our_format),
    (lj_codec_vorbis::open, lj_codec_vorbis::is_not_our_format),
    (lj_codec_opus::open, lj_codec_opus::is_not_our_format),
    // Matroska's EBML header is a strong signature; it is asked before ADTS's weak one.
    (lj_codec_mkv::open, lj_codec_mkv::is_not_our_format),
    (lj_codec_aac::open, lj_codec_aac::is_not_our_format),
    (lj_codec_mp3::open, lj_codec_mp3::is_not_our_format),
];

impl DecoderFactory for AppDecoders {
    fn open(&self, path: &Path) -> Result<Box<dyn Decoder>> {
        for (open, not_ours) in DECODERS {
            match open(path) {
                Err(e) if not_ours(&e) => {}
                other => return other,
            }
        }
        Err(Error::Unsupported("format not supported yet".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mp3_in_a_wave_file_plays() {
        let mut frame = [0u8; 417];
        frame[..4].copy_from_slice(&[0xFF, 0xFB, 0x90, 0]);
        let stream = frame.repeat(20);
        let mut f = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x55\0\x02\0".to_vec();
        f.extend(44_100u32.to_le_bytes());
        f.extend(16_000u32.to_le_bytes());
        f.extend([1, 0, 0, 0]);
        f.extend(b"data");
        f.extend((stream.len() as u32).to_le_bytes());
        f.extend(stream);
        let path = std::env::temp_dir().join(format!("lj-mp3-in-wave-{}.wav", std::process::id()));
        std::fs::write(&path, f).unwrap();
        let opened = AppDecoders.open(&path);
        std::fs::remove_file(&path).unwrap();
        let mut d = opened.expect("opens");
        let (mut frames, mut out) = (0, Vec::new());
        while let n @ 1.. = d.read(&mut out).unwrap() {
            frames += n;
        }
        assert_eq!((d.format().sample_rate, frames), (44_100, 20 * 1152));
    }
}
