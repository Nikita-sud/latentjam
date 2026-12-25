// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Turning decoded audio into what the device takes: channel count (see [`crate::downmix`]) and
//! sample rate.

use lj_core::ChannelLayout;
use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Fft, FixedSync, Resampler as _, WindowFunction};

pub use crate::downmix::Remix;

/// Appends `input` (interleaved, `src` channels in the conventional layout for their count) to
/// `out` with `dst` channels: [`Remix`] over `ChannelLayout::default_for(src)`. A caller that
/// knows the decoder's layout builds the [`Remix`] from it once instead.
pub fn remix(input: &[f32], src: usize, dst: usize, out: &mut Vec<f32>) {
    let layout = ChannelLayout::default_for(u16::try_from(src).unwrap_or(0));
    Remix::new(&layout, dst).process(input, out);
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
        let (from, to) = (from_rate as usize, to_rate as usize);
        // The filter is as long as a sub-chunk of the input. Far down in rate that is few frames
        // of the output, and the treble goes with what must go: there, one long filter.
        let inner = if from > to + to / 2 {
            let chunk = CHUNK_FRAMES * from.div_ceil(to.max(1));
            let window = WindowFunction::BlackmanHarris2;
            Fft::<f32>::new_custom(from, to, chunk, 1, channels, window, FixedSync::Input)
        } else {
            Fft::<f32>::new(from, to, CHUNK_FRAMES, channels, FixedSync::Input)
        }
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
        // Rates with no divisor in common go in blocks as long as the rate itself.
        let most = 64 + 4 * self.from_rate as usize / CHUNK_FRAMES;
        while self.frames_out < want && rounds < most {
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

    /// Rates with nothing in common: the end of the song comes out too.
    #[test]
    fn resampler_ends_whole_at_an_odd_rate() {
        for (from, to) in [(48_001u32, 44_100u32), (44_099, 48_000), (88_199, 48_000)] {
            let frames = from as usize * 7 / 2;
            let mut r = Resampler::new(from, to, 1).unwrap();
            let mut out = Vec::new();
            r.process(&vec![0.5; frames], &mut out);
            r.finish(&mut out);
            let want = (frames as u64 * u64::from(to)).div_ceil(u64::from(from)) as usize;
            assert_eq!(out.len(), want, "{from} to {to}");
            assert!(
                out[want - 200] > 0.4,
                "{from} to {to}: the sound ends early"
            );
        }
    }

    /// The treble of a file with a very high rate comes through, on time and at its level.
    #[test]
    fn resampler_keeps_the_treble_of_high_rates() {
        for (from, to, hz) in [
            (384_000u32, 48_000u32, 18_000.0f64),
            (352_800, 44_100, 18_000.0),
            (192_000, 48_000, 19_000.0),
            (176_400, 44_100, 18_000.0),
            (88_200, 44_100, 19_000.0),
            (96_000, 44_100, 19_000.0),
            (96_000, 48_000, 19_000.0),
        ] {
            let step = std::f64::consts::TAU * hz / f64::from(from);
            let input: Vec<f32> = (0..from)
                .map(|i| (0.5 * (step * f64::from(i)).sin()) as f32)
                .collect();
            let mut r = Resampler::new(from, to, 1).unwrap();
            let mut out = Vec::new();
            for part in input.chunks(5_000) {
                r.process(part, &mut out);
            }
            r.finish(&mut out);
            assert_eq!(out.len(), to as usize, "{from} to {to}");
            // Against the same sine at the new rate: its level, and where it is in time.
            let step = std::f64::consts::TAU * hz / f64::from(to);
            let middle = to as usize / 4..to as usize * 3 / 4;
            let off = middle
                .map(|i| (f64::from(out[i]) - 0.5 * (step * i as f64).sin()).abs())
                .fold(0.0, f64::max);
            assert!(off < 0.03, "{from} to {to}: {off} off at {hz} Hz");
        }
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
