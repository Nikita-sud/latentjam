// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! An Ogg Vorbis decoder written from the Vorbis I specification (xiph.org), with no
//! third-party code. Ogg pages come from `lj_codecs::ogg`.
//!
//! [`open`] looks at the file's content (never its name) and returns an [`lj_core::Decoder`]
//! with interleaved `f32` output, not clipped. [`VorbisReader`] is the lower-level reader that
//! also says at which exact sample position each block starts.
//!
//! Output channel order for 1..8 channels is the conventional interleave order
//! (see [`output_channel_order`]); more channels keep the stream order.

mod bits;
mod codebook;
mod floor;
mod header;
mod mdct;
mod oggin;
mod packets;
mod reader;
mod residue;
mod synth;

#[cfg(any(test, feature = "testenc"))]
#[allow(clippy::should_implement_trait)]
pub mod testenc;

use std::fs::File;
use std::io::{Read, Seek};
use std::path::Path;

use lj_codecs::ogg::{Page, PageReader};
use lj_core::{Decoder, DecoderFactory, Error, Result};

pub use header::{is_ident_packet, Ident};
pub use packets::PacketDecoder;
pub use reader::{output_channel_order, Frames, VorbisDecoder, VorbisReader};

/// Text of the error [`open`] returns for content this crate does not decode.
pub const NOT_OUR_FORMAT: &str = "lj-codec-vorbis: not an Ogg Vorbis file";

/// True when `e` is the "not this crate's format" error from [`open`].
pub fn is_not_our_format(e: &Error) -> bool {
    matches!(e, Error::Unsupported(m) if m == NOT_OUR_FORMAT)
}

/// True when one of the beginning-of-stream pages at the start of `r` opens a Vorbis stream.
pub fn sniff_reader<R: Read + Seek>(r: R) -> Result<bool> {
    let mut pages = PageReader::new(r)?;
    sniff_pages(&mut pages)
}

fn sniff_pages<R: Read + Seek>(pages: &mut PageReader<R>) -> Result<bool> {
    let mut page = Page::default();
    for _ in 0..64 {
        if !pages.next_page(&mut page)? || !page.bos() {
            break;
        }
        if page.first_packet().is_some_and(is_ident_packet) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// True when the file at `path` is Ogg with a Vorbis stream.
pub fn sniff(path: &Path) -> Result<bool> {
    sniff_reader(File::open(path)?)
}

/// Opens `path` as a decoder when its content is Ogg Vorbis. Returns
/// `Error::Unsupported(NOT_OUR_FORMAT)` otherwise (see [`is_not_our_format`]).
pub fn open(path: &Path) -> Result<Box<dyn Decoder>> {
    let mut pages = PageReader::new(File::open(path)?)?;
    if !sniff_pages(&mut pages)? {
        return Err(Error::Unsupported(NOT_OUR_FORMAT.into()));
    }
    pages.seek_to(0)?;
    Ok(Box::new(VorbisDecoder::new(VorbisReader::from_pages(
        pages,
    )?)))
}

/// [`DecoderFactory`] over [`open`].
#[derive(Debug, Default, Clone, Copy)]
pub struct VorbisFactory;

impl DecoderFactory for VorbisFactory {
    fn open(&self, path: &Path) -> Result<Box<dyn Decoder>> {
        open(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testenc::{mux, stream, Config, Rng};
    use std::io::Cursor;

    fn file() -> Vec<u8> {
        let cfg = Config {
            channels: 2,
            rate: 8000,
            exps: [6, 8],
            residue_type: 2,
            couple: true,
        };
        let mut r = Rng(5);
        let blocks: Vec<bool> = (0..300).map(|_| r.below(3) != 0).collect();
        mux(&stream(cfg, 9, &blocks), 77, 4, 0, None)
    }

    fn decoded(data: Vec<u8>) -> Option<Vec<u32>> {
        let mut pages = PageReader::new(Cursor::new(data)).ok()?;
        if !sniff_pages(&mut pages).ok()? {
            return None;
        }
        pages.seek_to(0).ok()?;
        let mut d = VorbisDecoder::new(VorbisReader::from_pages(pages).ok()?);
        let mut all = Vec::new();
        let mut block = Vec::new();
        while d.read(&mut block).ok()? > 0 {
            all.extend(block.iter().map(|x| x.to_bits()));
        }
        Some(all)
    }

    /// Junk of `n` bytes rich in pieces of the capture pattern and in MP3 sync words.
    fn junk(n: usize, seed: u64) -> Vec<u8> {
        let mut r = Rng(seed);
        (0..n)
            .map(|_| match r.below(9) {
                0 => b'O',
                1 => b'g',
                2 => b'S',
                3 => 0xFF,
                4 => 0xFB,
                _ => r.next() as u8,
            })
            .collect()
    }

    #[test]
    fn a_stream_after_a_tag_or_junk_is_still_found_and_decodes_the_same() {
        let plain = file();
        let want = decoded(plain.clone()).expect("the plain file");
        assert!(!want.is_empty());
        let mut id3 = b"ID3\x04\0\0\0\0\x02\0".to_vec();
        id3.resize(10 + 256, 0);
        // Junk long enough that the stream starts past the page search's first buffer.
        for prefix in [id3, junk(3000, 1), junk(300_000, 2), b"OggSOggOg".to_vec()] {
            let mut f = prefix.clone();
            f.extend_from_slice(&plain);
            assert_eq!(
                decoded(f).as_ref(),
                Some(&want),
                "prefix of {}",
                prefix.len()
            );
        }
    }

    #[test]
    fn content_with_no_vorbis_stream_is_not_ours() {
        let plain = file();
        let mut broken = plain.clone();
        // Every page's CRC broken: no page is valid.
        for (a, _) in crate::testenc::page_ranges(&plain) {
            broken[a + 22] ^= 1;
        }
        let mut fake = junk(200_000, 3);
        fake.extend_from_slice(b"OggS\0\x02");
        fake.extend(junk(100, 4));
        for data in [
            Vec::new(),
            junk(500_000, 5),
            b"fLaC\0\0\0\x22".to_vec(),
            broken,
            fake,
        ] {
            assert!(!sniff_reader(Cursor::new(data)).unwrap());
        }
    }
}
