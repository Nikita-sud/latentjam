// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Vorbis packets without Ogg, for containers that carry the three headers and the audio
//! packets themselves (Matroska): the same decoding as [`crate::VorbisReader`], one packet at
//! a time, with no timeline of its own.

use lj_core::{Error, Result};

use crate::header::{header_type, parse_ident, parse_setup, Ident, Setup};
use crate::reader::output_channel_order;
use crate::synth::{BlockDecoder, Outcome};

/// Decodes Vorbis audio packets.
pub struct PacketDecoder {
    ident: Ident,
    setup: Setup,
    dec: BlockDecoder,
    order: Vec<usize>,
}

impl PacketDecoder {
    /// From the identification and setup headers (the comment header is not needed).
    pub fn new(ident_packet: &[u8], setup_packet: &[u8]) -> Result<Self> {
        let ident = parse_ident(ident_packet)?;
        if header_type(setup_packet) != Some(5) {
            return Err(Error::Decode(
                "Vorbis: third header is not a setup header".into(),
            ));
        }
        let setup = parse_setup(setup_packet, &ident)?;
        Ok(PacketDecoder {
            dec: BlockDecoder::new(&ident),
            order: output_channel_order(ident.channels as usize),
            ident,
            setup,
        })
    }

    pub fn info(&self) -> &Ident {
        &self.ident
    }

    /// The block size of an audio packet, read from its first bits without decoding it;
    /// `None` for a packet [`decode`](Self::decode) ignores or discards. A packet's output is
    /// a quarter of the previous block plus a quarter of its own (none after a reset).
    pub fn packet_blocksize(&self, packet: &[u8]) -> Option<usize> {
        crate::synth::packet_blocksize(&self.setup, &self.ident, packet)
    }

    /// Forgets the overlap with the previous packet: the next audio packet only primes.
    pub fn reset(&mut self) {
        self.dec.reset();
    }

    /// Decodes one packet and replaces `out` with its finished frames, interleaved in the
    /// conventional channel order ([`output_channel_order`]). Returns the frame count: 0 for
    /// the first audio packet after a reset (it only primes the overlap), for header packets
    /// and for packets the specification says to discard.
    #[allow(clippy::needless_range_loop)]
    pub fn decode(&mut self, packet: &[u8], out: &mut Vec<f32>) -> usize {
        out.clear();
        let Outcome::Audio(n) = self.dec.decode(&self.setup, packet) else {
            return 0;
        };
        let pcm = &self.dec.pcm;
        out.reserve(n * self.order.len());
        for i in 0..n {
            out.extend(self.order.iter().map(|&c| pcm[c][i]));
        }
        n
    }
}
