// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! What native and Ogg FLAC share once a frame is decoded: handing samples out in order,
//! silence for audio lost to damage, the tail of a seek target frame, damage counting and the
//! running MD5.

use super::frame::{interleave, FrameBuffers};
use super::StreamInfo;
use crate::md5::{update_samples, Md5};

/// Silence inserted for audio lost to damage is capped at this many seconds.
const MAX_GAP_SECONDS: u64 = 10;
/// Frames of silence per block handed out.
const GAP_BLOCK: u64 = 4096;

pub(crate) struct Timeline {
    channels: usize,
    bits: u32,
    rate: u64,
    expected_md5: [u8; 16],
    /// First sample of the next frame expected in the stream.
    pub next_sample: u64,
    pub damaged: u64,
    damage_since_good: bool,
    pub last_damage: Option<&'static str>,
    md5: Option<Md5>,
    scratch: Vec<u8>,
    pub md5_result: Option<bool>,
    /// Decoded samples waiting to be handed out, and how many were handed out already.
    stash: Vec<i32>,
    stash_pos: usize,
    /// Frames of silence to hand out before `stash`.
    gap: u64,
    pub ended: bool,
}

impl Timeline {
    pub(crate) fn new(info: &StreamInfo) -> Self {
        Timeline {
            channels: info.channels as usize,
            bits: info.bits_per_sample,
            rate: info.sample_rate as u64,
            expected_md5: info.md5,
            next_sample: 0,
            damaged: 0,
            damage_since_good: false,
            last_damage: None,
            md5: (info.md5 != [0; 16]).then(Md5::new),
            scratch: Vec::new(),
            md5_result: None,
            stash: Vec::new(),
            stash_pos: 0,
            gap: 0,
            ended: false,
        }
    }

    pub(crate) fn note_damage(&mut self, why: &'static str) {
        self.damaged += 1;
        self.damage_since_good = true;
        self.last_damage = Some(why);
        self.md5 = None;
    }

    /// Stops computing the MD5 (playback has no use for it and it costs about a third of the
    /// decoding time).
    pub(crate) fn disable_md5(&mut self) {
        self.md5 = None;
    }

    /// Clears everything pending; the MD5 can no longer be checked.
    pub(crate) fn reset_for_seek(&mut self) {
        self.stash.clear();
        self.stash_pos = 0;
        self.gap = 0;
        self.md5 = None;
        self.md5_result = None;
        self.ended = false;
        self.damage_since_good = false;
    }

    /// Hands out pending silence or stashed samples into `out` (cleared by the caller).
    pub(crate) fn take_pending(&mut self, out: &mut Vec<i32>) -> Option<usize> {
        if self.gap > 0 {
            let n = self.gap.min(GAP_BLOCK) as usize;
            out.resize(n * self.channels, 0);
            self.gap -= n as u64;
            return Some(n);
        }
        if self.stash_pos < self.stash.len() {
            out.extend_from_slice(self.stash.get(self.stash_pos..).unwrap_or(&[]));
            self.stash.clear();
            self.stash_pos = 0;
            return Some(out.len() / self.channels.max(1));
        }
        None
    }

    /// The stream ended: settle the MD5 check.
    pub(crate) fn finish(&mut self) {
        self.ended = true;
        if let Some(m) = self.md5.take() {
            self.md5_result = Some(m.finish() == self.expected_md5);
        }
    }

    /// Whether a frame that comes `lost` samples late plays behind silence of that length: only
    /// after damage, and not for ever.
    pub(crate) fn fills(&self, lost: u64) -> bool {
        self.damage_since_good && lost > 0 && lost <= MAX_GAP_SECONDS * self.rate
    }

    /// Takes a decoded frame. Writes it to `out` and returns its size, or stashes it behind
    /// silence for lost audio and returns `None` (call `take_pending` next).
    pub(crate) fn accept(
        &mut self,
        first: u64,
        block: usize,
        bufs: &FrameBuffers,
        out: &mut Vec<i32>,
    ) -> Option<usize> {
        let lost = first.saturating_sub(self.next_sample);
        let fills = self.fills(lost);
        self.damage_since_good = false;
        self.next_sample = first + block as u64;
        if fills {
            self.gap = lost;
            self.stash.clear();
            interleave(bufs, self.channels, block, &mut self.stash);
            self.stash_pos = 0;
            return None;
        }
        interleave(bufs, self.channels, block, out);
        if let Some(m) = self.md5.as_mut() {
            update_samples(m, out, self.bits, &mut self.scratch);
        }
        Some(block)
    }

    /// Takes the frame that holds a seek target: stashes it from `target` on and returns the
    /// sample landed on.
    pub(crate) fn land(
        &mut self,
        first: u64,
        block: usize,
        target: u64,
        bufs: &FrameBuffers,
    ) -> u64 {
        let skip = target.saturating_sub(first).min(block as u64) as usize;
        self.stash.clear();
        interleave(bufs, self.channels, block, &mut self.stash);
        self.stash_pos = (skip * self.channels).min(self.stash.len());
        self.next_sample = first + block as u64;
        self.damage_since_good = false;
        first + skip as u64
    }

    /// Puts the stream at its end (a seek to or past the last sample).
    pub(crate) fn park_at_end(&mut self, total: u64) {
        self.next_sample = total;
        self.ended = true;
    }
}
