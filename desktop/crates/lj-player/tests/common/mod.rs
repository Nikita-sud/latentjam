// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! What the player's tests share: WAV and FLAC files written here by hand, an output that renders
//! only when the test asks (no sound device anywhere), and a clock that follows the samples.

#![allow(dead_code)]

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use lj_core::{
    AudioOutput, Decoder, DecoderFactory, Error, OutputEvent, PcmFormat, RenderCallback, Result,
};
use lj_player::{Command, PlayerConfig, PlayerCore, TrackDescriptor};

pub const RATE: u32 = 48_000;

/// A fresh folder under the system's temp folder.
pub fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "lj-player-test-{}-{}-{}",
        std::process::id(),
        name,
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    gone_after_test(&dir);
    dir
}

/// Removes `dir` when this test's thread ends, passed or failed: what the test made on the disk
/// goes with it. Programs of the test are dropped before that, so on Windows too no file of it is
/// open any more; what cannot be removed stays.
fn gone_after_test(dir: &std::path::Path) {
    struct Dirs(std::cell::RefCell<Vec<std::path::PathBuf>>);
    impl Drop for Dirs {
        fn drop(&mut self) {
            for dir in self.0.borrow().iter() {
                let _ = std::fs::remove_dir_all(dir);
            }
        }
    }
    thread_local! {
        static DIRS: Dirs = const { Dirs(std::cell::RefCell::new(Vec::new())) };
    }
    DIRS.with(|d| d.0.borrow_mut().push(dir.to_path_buf()));
}

/// 16-bit stereo samples `[left, right]` per frame.
pub type Frames = Vec<[i16; 2]>;

pub fn write_wav(path: &Path, rate: u32, frames: &[[i16; 2]]) {
    let data = (frames.len() * 4) as u32;
    let mut b = Vec::with_capacity(44 + data as usize);
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + data).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&2u16.to_le_bytes());
    b.extend_from_slice(&rate.to_le_bytes());
    b.extend_from_slice(&(rate * 4).to_le_bytes());
    b.extend_from_slice(&4u16.to_le_bytes());
    b.extend_from_slice(&16u16.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&data.to_le_bytes());
    for f in frames {
        b.extend_from_slice(&f[0].to_le_bytes());
        b.extend_from_slice(&f[1].to_le_bytes());
    }
    std::fs::write(path, b).unwrap();
}

fn crc8(data: &[u8]) -> u8 {
    let mut crc = 0u8;
    for &byte in data {
        crc ^= byte;
        for _ in 0..8 {
            crc = if crc & 0x80 != 0 {
                (crc << 1) ^ 0x07
            } else {
                crc << 1
            };
        }
    }
    crc
}

fn crc16(data: &[u8]) -> u16 {
    let mut crc = 0u16;
    for &byte in data {
        crc ^= u16::from(byte) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 {
                (crc << 1) ^ 0x8005
            } else {
                crc << 1
            };
        }
    }
    crc
}

/// FLAC's UTF-8-like coding of a frame number.
fn utf8_number(n: u32, out: &mut Vec<u8>) {
    if n < 0x80 {
        out.push(n as u8);
    } else if n < 0x800 {
        out.push(0xC0 | (n >> 6) as u8);
        out.push(0x80 | (n & 0x3F) as u8);
    } else if n < 0x1_0000 {
        out.push(0xE0 | (n >> 12) as u8);
        out.push(0x80 | ((n >> 6) & 0x3F) as u8);
        out.push(0x80 | (n & 0x3F) as u8);
    } else {
        out.push(0xF0 | (n >> 18) as u8);
        out.push(0x80 | ((n >> 12) & 0x3F) as u8);
        out.push(0x80 | ((n >> 6) & 0x3F) as u8);
        out.push(0x80 | (n & 0x3F) as u8);
    }
}

/// A FLAC file of verbatim subframes (16-bit stereo, blocks of 4096), every CRC right.
pub fn flac_bytes(rate: u32, frames: &[[i16; 2]]) -> Vec<u8> {
    const BLOCK: usize = 4096;
    let mut b = Vec::new();
    b.extend_from_slice(b"fLaC");
    // STREAMINFO, the last metadata block.
    b.push(0x80);
    b.extend_from_slice(&[0, 0, 34]);
    b.extend_from_slice(&(BLOCK as u16).to_be_bytes());
    b.extend_from_slice(&(BLOCK as u16).to_be_bytes());
    b.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
    let total = frames.len() as u64;
    // 20 bits rate, 3 bits channels-1, 5 bits bps-1, 36 bits total samples.
    let packed: u64 = (u64::from(rate) << 44) | (1u64 << 41) | (15u64 << 36) | total;
    b.extend_from_slice(&packed.to_be_bytes());
    b.extend_from_slice(&[0; 16]);
    let rate_code: u8 = match rate {
        44_100 => 0b1001,
        48_000 => 0b1010,
        96_000 => 0b1011,
        _ => 0,
    };
    for (number, block) in frames.chunks(BLOCK).enumerate() {
        let start = b.len();
        b.extend_from_slice(&[0xFF, 0xF8]);
        // Block size: 16 bits (n - 1) at the end of the header; sample rate code.
        b.push((0b0111 << 4) | rate_code);
        // Two independent channels, 16 bits per sample.
        b.push((0b0001 << 4) | (0b100 << 1));
        utf8_number(number as u32, &mut b);
        b.extend_from_slice(&((block.len() - 1) as u16).to_be_bytes());
        let crc = crc8(&b[start..]);
        b.push(crc);
        for channel in 0..2 {
            // Zero pad bit, verbatim type (000001), no wasted bits.
            b.push(0b0000_0010);
            for f in block {
                b.extend_from_slice(&f[channel].to_be_bytes());
            }
        }
        let crc = crc16(&b[start..]);
        b.extend_from_slice(&crc.to_be_bytes());
    }
    b
}

pub fn write_flac(path: &Path, rate: u32, frames: &[[i16; 2]]) {
    std::fs::write(path, flac_bytes(rate, frames)).unwrap();
}

/// `seconds` of a constant level on both channels.
pub fn level(value: i16, seconds: f64, rate: u32) -> Frames {
    vec![[value, value]; (seconds * f64::from(rate)) as usize]
}

/// A descriptor of the file at `path`.
pub fn track(path: &Path, title: &str, duration_ms: i64) -> TrackDescriptor {
    TrackDescriptor {
        title: Some(title.into()),
        duration_ms: Some(duration_ms),
        audio_uri: Some(path.to_string_lossy().into_owned()),
        ..TrackDescriptor::new(lj_core::TrackId(format!("id:{title}")))
    }
}

/// The output's side the test holds.
#[derive(Clone)]
pub struct Device {
    pub format: Arc<Mutex<PcmFormat>>,
    pub callback: Arc<Mutex<Option<RenderCallback>>>,
    pub paused: Arc<AtomicBool>,
    pub events: Arc<Mutex<VecDeque<OutputEvent>>>,
    pub opened: Arc<Mutex<Vec<PcmFormat>>>,
    /// The formats the player asked for, in order.
    pub asked: Arc<Mutex<Vec<PcmFormat>>>,
    pub fail_open: Arc<AtomicBool>,
    /// A suspended stream resumed (`set_paused(false)` while paused).
    pub resumes: Arc<AtomicU64>,
    /// A running stream suspended (`set_paused(true)` while running).
    pub suspends: Arc<AtomicU64>,
}

/// A device that runs at its own format (as a mixer that keeps its rate) and renders only when
/// the test calls [`Rig::render`].
pub struct ManualOutput(pub Device);

impl AudioOutput for ManualOutput {
    fn open(&mut self, preferred: PcmFormat) -> Result<PcmFormat> {
        self.0.asked.lock().unwrap().push(preferred);
        if self.0.fail_open.load(Ordering::SeqCst) {
            return Err(Error::Device("no device".into()));
        }
        *self.0.callback.lock().unwrap() = None;
        let f = *self.0.format.lock().unwrap();
        self.0.opened.lock().unwrap().push(f);
        Ok(f)
    }
    fn start(&mut self, render: RenderCallback) -> Result<()> {
        self.0.paused.store(false, Ordering::SeqCst);
        *self.0.callback.lock().unwrap() = Some(render);
        Ok(())
    }
    fn set_paused(&mut self, paused: bool) {
        if self.0.paused.swap(paused, Ordering::SeqCst) != paused {
            let count = if paused {
                &self.0.suspends
            } else {
                &self.0.resumes
            };
            count.fetch_add(1, Ordering::SeqCst);
        }
    }
    fn stop(&mut self) {
        *self.0.callback.lock().unwrap() = None;
    }
    fn poll_event(&mut self) -> Option<OutputEvent> {
        self.0.events.lock().unwrap().pop_front()
    }
    fn device_format(&mut self, _preferred: PcmFormat) -> Result<PcmFormat> {
        Ok(*self.0.format.lock().unwrap())
    }
}

/// A player, its device and its clock.
pub struct Rig {
    pub core: PlayerCore,
    pub device: Device,
    pub clock: Arc<AtomicI64>,
    /// Every frame rendered so far, interleaved stereo.
    pub out: Vec<f32>,
    /// Render calls this long.
    pub block: usize,
}

pub fn config(data_dir: Option<PathBuf>) -> PlayerConfig {
    PlayerConfig {
        data_dir,
        equalizer: false,
        shuffle_seed: Some(7),
        ..PlayerConfig::default()
    }
}

impl Rig {
    pub fn new(config: PlayerConfig) -> Rig {
        Rig::with_format(
            config,
            PcmFormat {
                sample_rate: RATE,
                channels: 2,
            },
        )
    }

    pub fn with_format(config: PlayerConfig, format: PcmFormat) -> Rig {
        Rig::with_factory(config, format, Arc::new(lj_audio::AppDecoders))
    }

    pub fn with_factory(
        config: PlayerConfig,
        format: PcmFormat,
        factory: Arc<dyn DecoderFactory + Sync>,
    ) -> Rig {
        Rig::with_output(config, format, factory, |device| {
            Box::new(ManualOutput(device))
        })
    }

    /// As [`Rig::with_factory`], the test's device wrapped by `output` (an output that also
    /// chooses among devices).
    pub fn with_output(
        config: PlayerConfig,
        format: PcmFormat,
        factory: Arc<dyn DecoderFactory + Sync>,
        output: impl FnOnce(Device) -> Box<dyn AudioOutput>,
    ) -> Rig {
        let device = Device {
            format: Arc::new(Mutex::new(format)),
            callback: Arc::new(Mutex::new(None)),
            paused: Arc::new(AtomicBool::new(false)),
            events: Arc::new(Mutex::new(VecDeque::new())),
            opened: Arc::new(Mutex::new(Vec::new())),
            asked: Arc::new(Mutex::new(Vec::new())),
            fail_open: Arc::new(AtomicBool::new(false)),
            resumes: Arc::new(AtomicU64::new(0)),
            suspends: Arc::new(AtomicU64::new(0)),
        };
        let clock = Arc::new(AtomicI64::new(1_765_000_000_000));
        let c = clock.clone();
        let core = PlayerCore::with_clock(
            config,
            factory,
            output(device.clone()),
            Box::new(move || c.load(Ordering::SeqCst)),
        );
        Rig {
            core,
            device,
            clock,
            out: Vec::new(),
            block: 1024,
        }
    }

    pub fn rate(&self) -> u32 {
        self.device.format.lock().unwrap().sample_rate
    }

    pub fn send(&mut self, command: Command) {
        self.core.handle(command);
        self.core.tick();
    }

    /// One device period: the callback (when the stream runs), then the clock and a tick.
    pub fn render_block(&mut self) -> Vec<f32> {
        let mut buf = vec![0f32; self.block * 2];
        if !self.device.paused.load(Ordering::SeqCst) {
            if let Some(cb) = self.device.callback.lock().unwrap().as_mut() {
                cb(&mut buf);
            }
        }
        self.out.extend_from_slice(&buf);
        let ms = (self.block as i64 * 1000) / i64::from(self.rate());
        self.clock.fetch_add(ms, Ordering::SeqCst);
        self.core.tick();
        buf
    }

    /// About `ms` of output; returns what was rendered.
    pub fn run_ms(&mut self, ms: i64) -> Vec<f32> {
        let blocks = (ms * i64::from(self.rate()) / 1000) as usize / self.block + 1;
        let mut all = Vec::with_capacity(blocks * self.block * 2);
        for _ in 0..blocks {
            all.extend(self.render_block());
        }
        all
    }
}

/// The level heard in each window of `window` frames (left channel), rounded to 0.01.
pub fn levels(out: &[f32], window: usize) -> Vec<f32> {
    out.chunks(window * 2)
        .map(|w| {
            let sum: f32 = w.iter().step_by(2).sum();
            ((sum / (w.len() / 2).max(1) as f32) * 100.0).round() / 100.0
        })
        .collect()
}

/// The steady levels in order (runs of at least `min_run` windows), silence left out and repeats
/// of one level in a row counted once.
pub fn level_sequence(out: &[f32], window: usize, min_run: usize) -> Vec<f32> {
    let mut seq: Vec<f32> = Vec::new();
    let mut run_value = f32::NAN;
    let mut run = 0;
    for l in levels(out, window) {
        if l == run_value {
            run += 1;
        } else {
            run_value = l;
            run = 1;
        }
        if run == min_run && l.abs() > 0.005 && seq.last() != Some(&l) {
            seq.push(l);
        }
    }
    seq
}

/// The app's decoders, except that a file whose name holds "breaks" fails after its first
/// `after_frames` frames, as a decoder meeting a broken frame does.
pub struct BreakingDecoders {
    pub after_frames: usize,
}

struct Breaking {
    inner: Box<dyn Decoder>,
    left: usize,
}

impl Decoder for Breaking {
    fn format(&self) -> PcmFormat {
        self.inner.format()
    }
    fn duration_ms(&self) -> Option<u64> {
        self.inner.duration_ms()
    }
    fn channel_layout(&self) -> lj_core::ChannelLayout {
        self.inner.channel_layout()
    }
    fn read(&mut self, out: &mut Vec<f32>) -> Result<usize> {
        if self.left == 0 {
            return Err(Error::Decode("broken frame".into()));
        }
        let n = self.inner.read(out)?;
        let channels = usize::from(self.inner.format().channels.max(1));
        let n = n.min(self.left);
        out.truncate(n * channels);
        self.left -= n;
        Ok(n)
    }
    fn seek(&mut self, ms: u64) -> Result<u64> {
        self.inner.seek(ms)
    }
}

impl DecoderFactory for BreakingDecoders {
    fn open(&self, path: &Path) -> Result<Box<dyn Decoder>> {
        let inner = lj_audio::AppDecoders.open(path)?;
        if path.to_string_lossy().contains("breaks") {
            Ok(Box::new(Breaking {
                inner,
                left: self.after_frames,
            }))
        } else {
            Ok(inner)
        }
    }
}
