// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! An Opus decoder: a port of the libopus 1.3.1 reference decoder (RFC 6716 with the RFC 8251
//! updates; float build, decoder only: SILK, CELT, hybrid, packet loss concealment, in-band
//! FEC, multistream) to Rust, plus Ogg Opus reading (RFC 7845) written for this crate. No C.
//! The libopus notice is in `COPYING.libopus`.
//!
//! [`open`] looks at the file's content (never its name) and returns an [`lj_core::Decoder`]
//! with interleaved `f32` output at 48 kHz (always: the app resamples at the output), not
//! clipped. [`OpusReader`] is the lower-level reader with exact sample positions;
//! [`decoder::OpusDecoder`] and [`multistream::MultistreamDecoder`] decode raw Opus packets at
//! 48/24/16/12/8 kHz.
//!
//! Output channel order for mapping families 0 and 1 is the conventional interleave order
//! (see [`output_channel_order`]); family 255 keeps the stream order.
// The one exception is in `lj_codecs::widest!`: the call of a function compiled for AVX2.
#![deny(unsafe_code)]

pub mod celt;
pub mod decoder;
pub mod multistream;
pub mod ogg;
pub mod packet;
pub mod range;
pub mod silk;

use std::fs::File;
use std::io::{Read, Seek};
use std::path::Path;

use lj_codecs::ogg::{Page, PageReader};
use lj_core::{Decoder, DecoderFactory, Error, Result};

pub use ogg::head::{is_head_packet, output_channel_order, parse_head, OpusHead};
pub use ogg::reader::{decoder_for_head, Frames, OpusFileDecoder, OpusReader, PREROLL, RATE};

/// Text of the error [`open`] returns for content this crate does not decode.
pub const NOT_OUR_FORMAT: &str = "lj-codec-opus: not an Ogg Opus file";

/// True when `e` is the "not this crate's format" error from [`open`].
pub fn is_not_our_format(e: &Error) -> bool {
    matches!(e, Error::Unsupported(m) if m == NOT_OUR_FORMAT)
}

/// True when one of the beginning-of-stream pages at the start of `r` opens an Opus stream.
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
        if page.first_packet().is_some_and(is_head_packet) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// True when the file at `path` is Ogg with an Opus stream.
pub fn sniff(path: &Path) -> Result<bool> {
    sniff_reader(File::open(path)?)
}

/// Opens `path` as a decoder when its content is Ogg Opus. Returns
/// `Error::Unsupported(NOT_OUR_FORMAT)` otherwise (see [`is_not_our_format`]).
pub fn open(path: &Path) -> Result<Box<dyn Decoder>> {
    let mut pages = PageReader::new(File::open(path)?)?;
    if !sniff_pages(&mut pages)? {
        return Err(Error::Unsupported(NOT_OUR_FORMAT.into()));
    }
    pages.seek_to(0)?;
    Ok(Box::new(OpusFileDecoder::new(OpusReader::from_pages(
        pages,
    )?)))
}

/// [`DecoderFactory`] over [`open`].
#[derive(Debug, Default, Clone, Copy)]
pub struct OpusFactory;

impl DecoderFactory for OpusFactory {
    fn open(&self, path: &Path) -> Result<Box<dyn Decoder>> {
        open(path)
    }
}
