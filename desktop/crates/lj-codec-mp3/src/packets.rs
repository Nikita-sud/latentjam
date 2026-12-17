// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! MPEG audio frames handed over one at a time by a container (Matroska's A_MPEG/L1, L2, L3):
//! the same Layer I, II and III decoding as [`crate::Mp3Reader`], without the stream walker.

use crate::header::{FrameHeader, Layer};
use crate::layer12::Layer12;
use crate::layer3::{Layer3, Outcome};

/// Decodes whole MPEG audio frames (header included), keeping Layer III's bit reservoir and
/// overlap from frame to frame.
#[derive(Default)]
pub struct FrameDecoder {
    l3: Layer3,
    l12: Layer12,
    pcm: Vec<f64>,
}

impl FrameDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Forgets the reservoir and the overlap (after a seek).
    pub fn reset(&mut self) {
        self.l3.reset();
        self.l12.reset();
    }

    /// Decodes `frame` and replaces `out` with its samples, interleaved. Returns the frame's
    /// header and whether the audio was decoded (`false`: damaged, or the reservoir did not
    /// reach back far enough; the frame keeps its full length); `None` when the
    /// bytes do not start with a frame header (`out` is then empty).
    pub fn decode(&mut self, frame: &[u8], out: &mut Vec<f32>) -> Option<(FrameHeader, bool)> {
        out.clear();
        let h = FrameHeader::parse(frame)?;
        let outcome = match h.layer {
            Layer::III => self.l3.decode(&h, frame, &mut self.pcm),
            _ => {
                // A free-format frame's unpadded length gives its bit rate.
                let base = frame
                    .len()
                    .saturating_sub(h.padding as usize * h.slot_bytes());
                let free = h.free_format().then_some(base);
                self.l12.decode(&h, frame, free, &mut self.pcm)
            }
        };
        let n = h.samples_per_frame() * h.channels();
        self.pcm.resize(n, 0.0);
        // As the stream reader hands them out: whatever the layer decoder left (silence where
        // it could not decode).
        out.extend(self.pcm.iter().map(|&v| v as f32));
        Some((h, matches!(outcome, Outcome::Ok)))
    }
}
