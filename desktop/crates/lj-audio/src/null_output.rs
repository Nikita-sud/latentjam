// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

use std::fs::File;
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use lj_core::{AudioOutput, Error, OutputEvent, PcmFormat, RenderCallback, Result};

/// Frames rendered per call, like a device period.
const BLOCK_FRAMES: usize = 1024;
/// The WAV header's sizes are brought up to date this often (in rendered blocks), so a killed
/// process still leaves a readable file without a seek after every block.
const HEADER_EVERY_BLOCKS: u32 = 16;

/// An output without a device: a thread of its own calls the render callback in fixed blocks, in
/// real time (`paced`) or as fast as it returns, and throws the samples away or writes them to a
/// WAV file. For machines without sound and for checks that must stay silent.
///
/// It plays at the format it is opened with: a device that takes any rate.
pub struct NullOutput {
    wav_path: Option<PathBuf>,
    paced: bool,
    format: Option<PcmFormat>,
    thread: Option<RenderThread>,
    /// The recording was begun by an earlier stream of this output: a later one goes on in it.
    wav_begun: bool,
}

struct RenderThread {
    paused: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl NullOutput {
    /// Paced in real time; records into `wav_path` when given.
    pub fn new(wav_path: Option<PathBuf>) -> NullOutput {
        NullOutput {
            wav_path,
            paced: true,
            format: None,
            thread: None,
            wav_begun: false,
        }
    }

    /// Renders as fast as the callback returns (for measurements and tests).
    pub fn unpaced(wav_path: Option<PathBuf>) -> NullOutput {
        let mut output = NullOutput::new(wav_path);
        output.paced = false;
        output
    }

    fn stop_thread(&mut self) {
        if let Some(mut t) = self.thread.take() {
            t.stop.store(true, Ordering::Release);
            if let Some(j) = t.join.take() {
                // A paused thread sleeps until it is woken.
                j.thread().unpark();
                let _ = j.join();
            }
        }
    }
}

impl AudioOutput for NullOutput {
    fn open(&mut self, preferred: PcmFormat) -> Result<PcmFormat> {
        self.stop_thread();
        let format = PcmFormat {
            sample_rate: preferred.sample_rate.max(1),
            channels: preferred.channels.max(1),
        };
        self.format = Some(format);
        Ok(format)
    }

    fn start(&mut self, mut render: RenderCallback) -> Result<()> {
        self.stop_thread();
        let Some(format) = self.format else {
            return Err(Error::Device("start before open".into()));
        };
        let mut wav = match &self.wav_path {
            Some(path) => Some(WavWriter::open(path.clone(), format, self.wav_begun)?),
            None => None,
        };
        self.wav_begun |= wav.is_some();
        let paused = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));
        let (thread_paused, thread_stop) = (paused.clone(), stop.clone());
        let paced = self.paced;
        let join = std::thread::Builder::new()
            .name("audio-null".into())
            .spawn(move || {
                let channels = usize::from(format.channels.max(1));
                let mut block = vec![0f32; BLOCK_FRAMES * channels];
                let block_time = Duration::from_secs_f64(
                    BLOCK_FRAMES as f64 / f64::from(format.sample_rate.max(1)),
                );
                let mut due = Instant::now();
                let mut blocks = 0u32;
                while !thread_stop.load(Ordering::Acquire) {
                    if thread_paused.load(Ordering::Acquire) {
                        // Paused costs nothing: asleep until resumed or stopped (both unpark;
                        // a wake for no reason goes round and sleeps again).
                        std::thread::park();
                        due = Instant::now();
                        continue;
                    }
                    render(&mut block);
                    if let Some(w) = wav.as_mut() {
                        let header = blocks.is_multiple_of(HEADER_EVERY_BLOCKS);
                        if let Err(e) = w.write(&block, header) {
                            eprintln!("[audio] wav recording stopped: {e}");
                            wav = None;
                        }
                    }
                    blocks = blocks.wrapping_add(1);
                    if paced {
                        due += block_time;
                        let now = Instant::now();
                        if due > now {
                            std::thread::sleep(due - now);
                        } else if now - due > Duration::from_millis(200) {
                            // Far behind (the machine was suspended): do not catch up in a burst.
                            due = now;
                        }
                    }
                }
                if let Some(mut w) = wav {
                    let _ = w.finish();
                }
            })
            .map_err(|e| Error::Device(e.to_string()))?;
        self.thread = Some(RenderThread {
            paused,
            stop,
            join: Some(join),
        });
        Ok(())
    }

    fn set_paused(&mut self, paused: bool) {
        if let Some(t) = &self.thread {
            t.paused.store(paused, Ordering::Release);
            if !paused {
                if let Some(j) = &t.join {
                    j.thread().unpark();
                }
            }
        }
    }

    fn stop(&mut self) {
        self.stop_thread();
    }

    fn poll_event(&mut self) -> Option<OutputEvent> {
        None
    }

    fn device_format(&mut self, preferred: PcmFormat) -> Result<PcmFormat> {
        Ok(self.format.unwrap_or(preferred))
    }
}

impl Drop for NullOutput {
    fn drop(&mut self) {
        self.stop_thread();
    }
}

/// 16-bit PCM WAV. A stream started again (after a device change) goes on in the recording an
/// earlier stream of the same output began, when the format is the same; otherwise it starts anew.
struct WavWriter {
    file: BufWriter<File>,
    format: PcmFormat,
    data_bytes: u32,
}

impl WavWriter {
    fn open(path: PathBuf, format: PcmFormat, append: bool) -> Result<WavWriter> {
        if append {
            if let Some(existing) = Self::existing(&path, format) {
                return Ok(existing);
            }
        }
        let mut w = WavWriter {
            file: BufWriter::new(File::create(path)?),
            format,
            data_bytes: 0,
        };
        w.header()?;
        Ok(w)
    }

    /// The file at `path` opened for appending, when it is a recording of `format` by this writer.
    fn existing(path: &std::path::Path, format: PcmFormat) -> Option<WavWriter> {
        let bytes = std::fs::read(path).ok()?;
        if bytes.len() < 44 || &bytes[0..4] != b"RIFF" || &bytes[36..40] != b"data" {
            return None;
        }
        let channels = u16::from_le_bytes([bytes[22], bytes[23]]);
        let rate = u32::from_le_bytes([bytes[24], bytes[25], bytes[26], bytes[27]]);
        if channels != format.channels || rate != format.sample_rate {
            return None;
        }
        let data_bytes = (bytes.len() - 44) as u32;
        let file = std::fs::OpenOptions::new().write(true).open(path).ok()?;
        let mut w = WavWriter {
            file: BufWriter::new(file),
            format,
            data_bytes,
        };
        w.header().ok()?;
        Some(w)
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

    fn write(&mut self, samples: &[f32], header: bool) -> std::io::Result<()> {
        for s in samples {
            let v = (s.clamp(-1.0, 1.0) * 32767.0) as i16;
            self.file.write_all(&v.to_le_bytes())?;
        }
        self.data_bytes = self.data_bytes.saturating_add((samples.len() * 2) as u32);
        if header {
            self.header()?;
            self.file.flush()?;
        }
        Ok(())
    }

    fn finish(&mut self) -> std::io::Result<()> {
        self.header()?;
        self.file.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU64;

    fn counting(counter: Arc<AtomicU64>) -> RenderCallback {
        Box::new(move |out: &mut [f32]| {
            out.fill(0.25);
            counter.fetch_add((out.len() / 2) as u64, Ordering::Relaxed);
        })
    }

    #[test]
    fn renders_in_real_time_and_pauses() {
        let mut o = NullOutput::new(None);
        let format = o
            .open(PcmFormat {
                sample_rate: 48_000,
                channels: 2,
            })
            .unwrap();
        assert_eq!(format.sample_rate, 48_000);
        let frames = Arc::new(AtomicU64::new(0));
        o.start(counting(frames.clone())).unwrap();
        std::thread::sleep(Duration::from_millis(300));
        let after = frames.load(Ordering::Relaxed);
        // About 0.3 s of audio; generous bounds for a busy test machine.
        assert!((5_000..40_000).contains(&after), "{after} frames in 0.3 s");
        o.set_paused(true);
        std::thread::sleep(Duration::from_millis(30));
        let held = frames.load(Ordering::Relaxed);
        std::thread::sleep(Duration::from_millis(60));
        assert_eq!(frames.load(Ordering::Relaxed), held);
        // Resumed, it renders again at once; stopped while paused, it ends.
        o.set_paused(false);
        let resumed = std::time::Instant::now();
        while frames.load(Ordering::Relaxed) == held {
            assert!(resumed.elapsed() < Duration::from_secs(2), "not resumed");
            std::thread::sleep(Duration::from_millis(1));
        }
        o.set_paused(true);
        std::thread::sleep(Duration::from_millis(30));
        o.stop();
    }

    #[test]
    fn records_what_it_renders_into_a_wav_file() {
        let path = std::env::temp_dir().join(format!("lj-null-{}.wav", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let mut o = NullOutput::unpaced(Some(path.clone()));
        o.open(PcmFormat {
            sample_rate: 8_000,
            channels: 2,
        })
        .unwrap();
        let frames = Arc::new(AtomicU64::new(0));
        o.start(counting(frames.clone())).unwrap();
        while frames.load(Ordering::Relaxed) < 20_000 {
            std::thread::yield_now();
        }
        o.stop();
        let rendered = frames.load(Ordering::Relaxed);
        let bytes = std::fs::read(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!((bytes.len() - 44) as u64, rendered * 4);
        let data = u32::from_le_bytes([bytes[40], bytes[41], bytes[42], bytes[43]]);
        assert_eq!(u64::from(data), rendered * 4);
        let first = i16::from_le_bytes([bytes[44], bytes[45]]);
        assert_eq!(first, (0.25f32 * 32767.0) as i16);
    }
}
