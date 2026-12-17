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
