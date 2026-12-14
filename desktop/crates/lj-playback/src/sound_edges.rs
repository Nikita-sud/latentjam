// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `SoundEdges.kt`: where a track's sound really begins and ends, measured from the PCM a
//! full-track scan already decodes, and where an overlap meets a seam's two tracks.

/// Below this level a window of a track counts as silence.
pub const SOUND_THRESHOLD_DBFS: f64 = -50.0;

/// The windows a track's sound is measured in.
pub const SOUND_WINDOW_MS: i64 = 50;

/// Kept on the sound's side of a measured edge: a scan's decoder may run a few ms off playback's.
pub const SOUND_EDGE_GUARD_MS: i64 = 100;

/// Shorter silence at an edge is part of how the track was mastered and is left alone.
pub const MIN_SOUND_TRIM_MS: i64 = 300;

/// Longer silence at an edge is not taken out: the measurement or the file is not what it seems.
pub const MAX_SOUND_TRIM_MS: i64 = 30_000;

/// A measured end may run this far past the file's declared duration (container rounding).
const SPAN_SLACK_MS: i64 = 2_000;

/// Where a track's sound really begins and ends, in ms of its decoded audio: the first and the last
/// [`SOUND_WINDOW_MS`] window above [`SOUND_THRESHOLD_DBFS`]. Everything between is the track,
/// quiet passages and a hidden bonus after a long gap included: only the silence before the first
/// sound and after the last one lies outside.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SoundSpan {
    pub start_ms: i64,
    pub end_ms: i64,
}

impl SoundSpan {
    pub fn new(start_ms: i64, end_ms: i64) -> SoundSpan {
        SoundSpan { start_ms, end_ms }
    }

    pub fn is_valid(&self) -> bool {
        self.start_ms >= 0 && self.end_ms > self.start_ms
    }
}

/// Finds a track's [`SoundSpan`] from the PCM a full-track scan already decodes (the loudness
/// meter), so no track is decoded twice for it. Feed interleaved float samples in order;
/// [`SoundSpanTracker::finish`] gives `None` for a track with no sound at all. `add` does not
/// allocate.
#[derive(Clone, Debug)]
pub struct SoundSpanTracker {
    channels: i32,
    window_frames: i64,
    /// Mean square, full scale = 1.
    threshold: f64,
    frames_in_window: i64,
    sum_in_window: f64,
    window: i64,
    first: i64,
    last: i64,
}

impl SoundSpanTracker {
    pub fn new(sample_rate: i32, channels: i32) -> SoundSpanTracker {
        SoundSpanTracker {
            channels,
            window_frames: (sample_rate as i64)
                .wrapping_mul(SOUND_WINDOW_MS)
                .wrapping_div(1000)
                .max(1),
            threshold: 10.0f64.powf(SOUND_THRESHOLD_DBFS / 10.0),
            frames_in_window: 0,
            sum_in_window: 0.0,
            window: 0,
            first: -1,
            last: -1,
        }
    }

    /// `frames` frames of `channels` interleaved samples each from the start of `samples`.
    pub fn add(&mut self, samples: &[f32], frames: usize) {
        let channels = self.channels.max(0) as usize;
        let mut index = 0;
        for _ in 0..frames {
            for _ in 0..channels {
                let sample = samples[index] as f64;
                index += 1;
                self.sum_in_window += sample * sample;
            }
            self.frames_in_window += 1;
            if self.frames_in_window == self.window_frames {
                self.close_window();
            }
        }
    }

    pub fn finish(&mut self) -> Option<SoundSpan> {
        if self.frames_in_window > 0 {
            self.close_window();
        }
        if self.first < 0 {
            return None;
        }
        Some(SoundSpan {
            start_ms: self.first.wrapping_mul(SOUND_WINDOW_MS),
            end_ms: self.last.wrapping_add(1).wrapping_mul(SOUND_WINDOW_MS),
        })
    }

    fn close_window(&mut self) {
        let count = self.frames_in_window.wrapping_mul(self.channels as i64);
        if self.sum_in_window / count as f64 > self.threshold {
            if self.first < 0 {
                self.first = self.window;
            }
            self.last = self.window;
        }
        self.window += 1;
        self.frames_in_window = 0;
        self.sum_in_window = 0.0;
    }
}

/// Where an overlap meets a seam's two tracks: it ends at `outgoing_end_ms` (the outgoing track's
/// last sound, so the next track never rises over its trailing silence) and the incoming track
/// starts at `incoming_start_ms`, its first sound. With nothing measured they are the outgoing
/// file's end and 0: the seam as it was before sound edges existed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SeamAnchors {
    pub outgoing_end_ms: i64,
    pub incoming_start_ms: i64,
}

impl SeamAnchors {
    /// The outgoing track's trailing silence the overlap leaves out.
    pub fn trail_ms(&self, outgoing_duration_ms: i64) -> i64 {
        outgoing_duration_ms
            .wrapping_sub(self.outgoing_end_ms)
            .max(0)
    }
}

/// The [`SeamAnchors`] for an outgoing track of `outgoing_duration_ms` with its measured `outgoing`
/// span and an incoming track's `incoming` span. Only a real edge of silence moves an anchor: one
/// shorter than [`MIN_SOUND_TRIM_MS`] is left, a guard of [`SOUND_EDGE_GUARD_MS`] stays on the
/// sound's side, and an edge longer than [`MAX_SOUND_TRIM_MS`] or a span that does not fit the
/// track is not trusted.
pub fn seam_anchors(
    outgoing_duration_ms: i64,
    outgoing: Option<SoundSpan>,
    incoming: Option<SoundSpan>,
) -> SeamAnchors {
    let end = outgoing
        .filter(|it| {
            it.is_valid()
                && outgoing_duration_ms > 0
                && it.end_ms <= outgoing_duration_ms.wrapping_add(SPAN_SLACK_MS)
        })
        .and_then(|span| {
            let trail =
                outgoing_duration_ms.wrapping_sub(span.end_ms.wrapping_add(SOUND_EDGE_GUARD_MS));
            if (MIN_SOUND_TRIM_MS..=MAX_SOUND_TRIM_MS).contains(&trail) {
                Some(outgoing_duration_ms - trail)
            } else {
                None
            }
        })
        .unwrap_or(outgoing_duration_ms);
    let start = incoming
        .filter(SoundSpan::is_valid)
        .and_then(|span| {
            let lead = span.start_ms.wrapping_sub(SOUND_EDGE_GUARD_MS);
            if (MIN_SOUND_TRIM_MS..=MAX_SOUND_TRIM_MS).contains(&lead) {
                Some(lead)
            } else {
                None
            }
        })
        .unwrap_or(0);
    SeamAnchors {
        outgoing_end_ms: end,
        incoming_start_ms: start,
    }
}

#[cfg(test)]
mod tests;
