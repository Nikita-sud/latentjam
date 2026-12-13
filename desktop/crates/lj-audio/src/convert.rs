// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Turning decoded audio into what the device takes: channel count and sample rate.

use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Fft, FixedSync, Resampler as _};

/// Appends `input` (interleaved, `src` channels) to `out` with `dst` channels.
pub fn remix(input: &[f32], src: usize, dst: usize, out: &mut Vec<f32>) {
    if src == dst || src == 0 || dst == 0 {
        out.extend_from_slice(input);
        return;
    }
    for frame in input.chunks_exact(src) {
        if src == 1 {
            // Mono goes to every speaker.
            out.extend(std::iter::repeat_n(frame[0], dst));
        } else if dst == 1 {
            out.push(frame.iter().sum::<f32>() / src as f32);
        } else {
            // Keep the channels both layouts share (front left/right first), silence the rest.
            let shared = src.min(dst);
            out.extend_from_slice(&frame[..shared]);
            out.extend(std::iter::repeat_n(0.0, dst - shared));
        }
    }
}

/// Fixed-ratio resampler over interleaved blocks of any length. Keeps input that does not fill a
/// whole chunk until the next call.
pub struct Resampler {
    inner: Fft<f32>,
    channels: usize,
    pending: Vec<f32>,
    out_buf: Vec<f32>,
    from_rate: u64,
    to_rate: u64,
    /// Output frames still to drop: the filter's own delay, so the sound starts on time.
    skip: usize,
    /// Input frames taken and output frames given since the last reset.
    frames_in: u64,
    frames_out: u64,
}

const CHUNK_FRAMES: usize = 1024;

impl Resampler {
    pub fn new(from_rate: u32, to_rate: u32, channels: usize) -> Option<Resampler> {
        let inner = Fft::<f32>::new(
            from_rate as usize,
            to_rate as usize,
            CHUNK_FRAMES,
            channels,
            FixedSync::Input,
        )
        .ok()?;
        let out_buf = vec![0.0; inner.output_frames_max() * channels];
        let skip = inner.output_delay();
        Some(Resampler {
            inner,
            channels,
            pending: Vec::new(),
            out_buf,
            from_rate: u64::from(from_rate.max(1)),
            to_rate: u64::from(to_rate),
            skip,
            frames_in: 0,
            frames_out: 0,
        })
    }

    /// Resamples `input` and appends whatever whole chunks are ready to `out`.
    pub fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        self.frames_in += (input.len() / self.channels.max(1)) as u64;
        self.pending.extend_from_slice(input);
        self.run(out);
    }

    /// Ends the track: appends everything still inside (the last partial chunk and the filter's
    /// tail), so the output is as long as the input. `reset` must follow before more input.
    pub fn finish(&mut self, out: &mut Vec<f32>) {
        let ch = self.channels.max(1);
        let want = (self.frames_in * self.to_rate).div_ceil(self.from_rate);
        // Silence pushes the remaining sound through; the surplus is cut off below.
        let mut rounds = 0;
        while self.frames_out < want && rounds < 64 {
            let need = self.inner.input_frames_next() * ch;
            let fill = need.saturating_sub(self.pending.len()).max(ch);
            self.pending.extend(std::iter::repeat_n(0.0, fill));
            let before = out.len();
            self.run(out);
            let over = self.frames_out.saturating_sub(want) as usize;
            if over > 0 {
                out.truncate(out.len().saturating_sub(over * ch).max(before));
                self.frames_out = want;
            }
            rounds += 1;
        }
        self.pending.clear();
    }

    fn run(&mut self, out: &mut Vec<f32>) {
        let ch = self.channels;
        let mut used = 0;
        loop {
            let need = self.inner.input_frames_next();
            if self.pending.len() - used < need * ch {
                break;
            }
            let frames_out = self.out_buf.len() / ch;
            let Ok(inp) = InterleavedSlice::new(&self.pending[used..used + need * ch], ch, need)
            else {
                break;
            };
            let Ok(mut outp) = InterleavedSlice::new_mut(&mut self.out_buf[..], ch, frames_out)
            else {
                break;
            };
            match self.inner.process_into_buffer(&inp, &mut outp, None) {
                Ok((n_in, n_out)) => {
                    used += n_in * ch;
                    let drop = self.skip.min(n_out);
                    self.skip -= drop;
                    out.extend_from_slice(&self.out_buf[drop * ch..n_out * ch]);
                    self.frames_out += (n_out - drop) as u64;
                }
                Err(_) => break,
            }
        }
        self.pending.drain(..used);
    }

    /// Forgets queued input and filter state, for seeks and track changes.
    pub fn reset(&mut self) {
        self.pending.clear();
        self.inner.reset();
        self.skip = self.inner.output_delay();
        self.frames_in = 0;
        self.frames_out = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remix_layouts() {
        let mut out = Vec::new();
        remix(&[0.5, -0.5], 1, 2, &mut out);
        assert_eq!(out, vec![0.5, 0.5, -0.5, -0.5]);
        out.clear();
        remix(&[1.0, 0.0], 2, 1, &mut out);
        assert_eq!(out, vec![0.5]);
        out.clear();
        remix(&[1.0, 2.0], 2, 3, &mut out);
        assert_eq!(out, vec![1.0, 2.0, 0.0]);
    }

    #[test]
    fn resampler_keeps_rate_ratio_and_pitch() {
        // One second of 1 kHz at 44.1 kHz becomes about one second at 48 kHz, still 1 kHz.
        let input: Vec<f32> = (0..44_100)
            .map(|i| (2.0 * std::f32::consts::PI * 1000.0 * i as f32 / 44_100.0).sin())
            .collect();
        let mut r = Resampler::new(44_100, 48_000, 1).unwrap();
        let mut out = Vec::new();
        r.process(&input[..10_000], &mut out);
        r.process(&input[10_000..], &mut out);
        r.finish(&mut out);
        assert_eq!(
            out.len(),
            48_000,
            "the output is exactly as long as the input"
        );
        // No delay at the start: the sine begins at zero and rises at once.
        assert!(out[0].abs() < 0.05 && out[6] > 0.5, "start {:?}", &out[..8]);
        // Count rising zero crossings in the steady middle part.
        let mid = &out[4_800..43_200];
        let crossings = mid.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count();
        assert!(
            (795..=805).contains(&crossings),
            "{crossings} crossings in 0.8 s"
        );
    }
}
