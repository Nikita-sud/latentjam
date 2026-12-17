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
