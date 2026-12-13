// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

use std::fs::File;
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use lj_core::{AudioOutput, Error, PcmFormat, Result};

/// How far ahead of the clock writes may get, like a device buffer.
const AHEAD_MS: u64 = 200;

/// An output without a device: it takes samples at real-time speed and throws them away, or writes
/// them to a WAV file. For machines without sound and for tests that must stay silent.
pub struct NullOutput {
    format: Option<PcmFormat>,
    written: u64,
    /// Played frames at `since`; the clock adds elapsed time on top while running.
    clock_base: u64,
    since: Option<Instant>,
    paused: bool,
    wav_path: Option<PathBuf>,
    wav: Option<WavWriter>,
}

impl NullOutput {
    pub fn new(wav_path: Option<PathBuf>) -> NullOutput {
        NullOutput {
            format: None,
            written: 0,
            clock_base: 0,
            since: None,
            paused: false,
            wav_path,
            wav: None,
        }
    }

    fn rate(&self) -> u64 {
        self.format
            .map(|f| u64::from(f.sample_rate))
            .unwrap_or(44_100)
    }

    fn played(&self) -> u64 {
        let running = match self.since {
            Some(s) if !self.paused => s.elapsed().as_micros() as u64 * self.rate() / 1_000_000,
            _ => 0,
        };
        (self.clock_base + running).min(self.written)
    }
}

impl AudioOutput for NullOutput {
    fn configure(&mut self, format: PcmFormat) -> Result<()> {
        if let Some(path) = &self.wav_path {
            match &self.wav {
                None => self.wav = Some(WavWriter::create(path.clone(), format)?),
                Some(w) if w.format != format => {
                    eprintln!("[audio] wav recording keeps its first format; this track differs");
                }
                Some(_) => {}
            }
        }
        self.format = Some(format);
        self.flush();
        Ok(())
    }

    fn write(&mut self, samples: &[f32]) -> Result<()> {
        let Some(fmt) = self.format else {
            return Err(Error::Device("write before configure".into()));
        };
        if let Some(w) = self.wav.as_mut() {
            w.write(samples)?;
        }
        // An empty buffer is an underrun: the clock restarts from what is queued now.
        let played = self.played();
        if played >= self.written {
            self.clock_base = self.written;
            self.since = Some(Instant::now());
        }
        self.written += (samples.len() / usize::from(fmt.channels.max(1))) as u64;
        let ahead = AHEAD_MS * self.rate() / 1000;
        while !self.paused && self.written.saturating_sub(self.played()) > ahead {
            std::thread::sleep(Duration::from_millis(5));
        }
        Ok(())
    }

    fn set_paused(&mut self, paused: bool) {
        if paused == self.paused {
            return;
        }
        if paused {
            self.clock_base = self.played();
            self.paused = true;
        } else {
            self.paused = false;
            self.since = Some(Instant::now());
        }
    }

    fn played_frames(&self) -> u64 {
        self.played()
    }

    fn written_frames(&self) -> u64 {
        self.written
    }

    fn flush(&mut self) {
        self.written = 0;
        self.clock_base = 0;
        self.since = Some(Instant::now());
    }

    fn close(&mut self) {
        if let Some(mut w) = self.wav.take() {
            let _ = w.finish();
        }
    }
}

impl Drop for NullOutput {
    fn drop(&mut self) {
        self.close();
    }
}

/// 16-bit PCM WAV, header sizes kept current after every write so a killed process still leaves
/// a readable file.
struct WavWriter {
    file: BufWriter<File>,
    format: PcmFormat,
    data_bytes: u32,
}

impl WavWriter {
    fn create(path: PathBuf, format: PcmFormat) -> Result<WavWriter> {
        let mut w = WavWriter {
            file: BufWriter::new(File::create(path)?),
            format,
            data_bytes: 0,
        };
        w.header()?;
        Ok(w)
    }

    fn header(&mut self) -> std::io::Result<()> {
        let ch = u32::from(self.format.channels);
        let rate = self.format.sample_rate;
        let f = &mut self.file;
        f.seek(SeekFrom::Start(0))?;
        f.write_all(b"RIFF")?;
        f.write_all(&(36 + self.data_bytes).to_le_bytes())?;
        f.write_all(b"WAVEfmt ")?;
        f.write_all(&16u32.to_le_bytes())?;
        f.write_all(&1u16.to_le_bytes())?;
        f.write_all(&(ch as u16).to_le_bytes())?;
        f.write_all(&rate.to_le_bytes())?;
        f.write_all(&(rate * ch * 2).to_le_bytes())?;
        f.write_all(&((ch * 2) as u16).to_le_bytes())?;
        f.write_all(&16u16.to_le_bytes())?;
        f.write_all(b"data")?;
        f.write_all(&self.data_bytes.to_le_bytes())?;
        f.seek(SeekFrom::End(0))?;
        Ok(())
    }

    fn write(&mut self, samples: &[f32]) -> std::io::Result<()> {
        for s in samples {
            let v = (s.clamp(-1.0, 1.0) * 32767.0) as i16;
            self.file.write_all(&v.to_le_bytes())?;
        }
        self.data_bytes = self.data_bytes.saturating_add((samples.len() * 2) as u32);
        self.header()?;
        self.file.flush()
    }

    fn finish(&mut self) -> std::io::Result<()> {
        self.header()?;
        self.file.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plays_in_real_time_and_pauses() {
        let mut o = NullOutput::new(None);
        o.configure(PcmFormat {
            sample_rate: 1000,
            channels: 1,
        })
        .unwrap();
        let start = Instant::now();
        // 500 ms of audio with a 200 ms buffer: writing must take about 300 ms.
        for _ in 0..10 {
            o.write(&[0.0; 50]).unwrap();
        }
        let took = start.elapsed().as_millis();
        assert!((250..600).contains(&took), "took {took} ms");
        o.set_paused(true);
        let p = o.played_frames();
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(o.played_frames(), p);
    }
}
