// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample, StreamConfig};
use lj_core::{AudioOutput, Error, PcmFormat, Result};

use crate::convert::{remix, Resampler};

/// Queue length between the player and the device callback. Long enough to ride out a busy UI,
/// short enough that pause and skip feel immediate.
const QUEUE_MS: u64 = 200;
/// A device that takes nothing for this long while unpaused counts as gone.
const STALL: Duration = Duration::from_secs(3);

/// Which sample rate the device runs at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RatePolicy {
    /// The device keeps the rate it already has and we resample. Nothing changes for other apps.
    KeepDevice,
    /// The device is opened at the file's rate when it offers it. On macOS (and with exclusive
    /// access elsewhere) this switches the device for the whole system, so it must be asked for.
    MatchSource,
}

/// Environment variable that picks the [`RatePolicy`]: `device` or `source`.
pub const RATE_ENV: &str = "LATENTJAM_OUTPUT_RATE";

impl RatePolicy {
    /// macOS and Windows: never touch the device. Linux: ALSA's default device is a sound server
    /// that converts by itself, so asking for the file's rate changes no hardware and avoids
    /// resampling twice.
    pub fn platform_default() -> RatePolicy {
        if cfg!(target_os = "linux") {
            RatePolicy::MatchSource
        } else {
            RatePolicy::KeepDevice
        }
    }

    pub fn from_env() -> RatePolicy {
        match std::env::var_os(RATE_ENV) {
            Some(v) if v == "device" => RatePolicy::KeepDevice,
            Some(v) if v == "source" => RatePolicy::MatchSource,
            _ => RatePolicy::platform_default(),
        }
    }
}

/// Plays through the system's default sound device with cpal.
///
/// The cpal stream lives on its own thread because it is not `Send` on every OS; this struct only
/// talks to that thread and shares the sample queue with the device callback.
pub struct CpalOutput {
    device: Option<DeviceThread>,
    source: Option<PcmFormat>,
    resampler: Option<Resampler>,
    remixed: Vec<f32>,
    resampled: Vec<f32>,
    paused: bool,
    policy: RatePolicy,
}

struct Shared {
    queue: Mutex<Queue>,
    paused: AtomicBool,
    error: Mutex<Option<String>>,
}

#[derive(Default)]
struct Queue {
    samples: VecDeque<f32>,
    /// Device frames taken by the callback since the last flush.
    played: u64,
    /// Device frames pushed since the last flush.
    written: u64,
}

enum Ctl {
    Play,
    Pause,
    Close,
}

struct DeviceThread {
    ctl: Sender<Ctl>,
    shared: Arc<Shared>,
    rate: u32,
    channels: u16,
    thread: Option<JoinHandle<()>>,
}

impl Default for CpalOutput {
    fn default() -> Self {
        Self::new()
    }
}

impl CpalOutput {
    pub fn new() -> CpalOutput {
        CpalOutput::with_rate_policy(RatePolicy::from_env())
    }

    pub fn with_rate_policy(policy: RatePolicy) -> CpalOutput {
        CpalOutput {
            policy,
            device: None,
            source: None,
            resampler: None,
            remixed: Vec::new(),
            resampled: Vec::new(),
            paused: false,
        }
    }

    /// Converts device frames to source frames, the unit the player counts in.
    fn to_source(&self, device_frames: u64) -> u64 {
        match (&self.device, self.source) {
            (Some(d), Some(s)) if d.rate != s.sample_rate => {
                device_frames * u64::from(s.sample_rate) / u64::from(d.rate.max(1))
            }
            _ => device_frames,
        }
    }

    fn close_device(&mut self) {
        if let Some(mut d) = self.device.take() {
            let _ = d.ctl.send(Ctl::Close);
            if let Some(t) = d.thread.take() {
                let _ = t.join();
            }
        }
    }
}

/// Picks the device configuration closest to the source: same rate and channels if offered, else
/// the device's default (and we convert).
fn choose_config(
    device: &cpal::Device,
    want: PcmFormat,
    policy: RatePolicy,
) -> Result<(StreamConfig, SampleFormat)> {
    let dev_err = |e: &dyn std::fmt::Display| Error::Device(e.to_string());
    let mut best: Option<(u32, cpal::SupportedStreamConfig)> = None;
    if policy == RatePolicy::KeepDevice {
        // Whatever the device runs at now; asking for anything else could switch it.
    } else if let Ok(ranges) = device.supported_output_configs() {
        for r in ranges {
            if r.min_sample_rate() > want.sample_rate || r.max_sample_rate() < want.sample_rate {
                continue;
            }
            let score = u32::from(r.channels() == want.channels) * 2
                + u32::from(r.sample_format() == SampleFormat::F32);
            let usable = matches!(
                r.sample_format(),
                SampleFormat::F32 | SampleFormat::I16 | SampleFormat::I32 | SampleFormat::U16
            );
            if usable && best.as_ref().is_none_or(|(s, _)| score > *s) {
                best = Some((score, r.with_sample_rate(want.sample_rate)));
            }
        }
    }
    let chosen = match best {
        Some((_, c)) => c,
        None => device.default_output_config().map_err(|e| dev_err(&e))?,
    };
    Ok((chosen.config(), chosen.sample_format()))
}

fn build_stream<T>(
    device: &cpal::Device,
    config: StreamConfig,
    shared: Arc<Shared>,
) -> std::result::Result<cpal::Stream, cpal::Error>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = usize::from(config.channels.max(1));
    let err_shared = shared.clone();
    let mut reported = 0u32;
    device.build_output_stream::<T, _, _>(
        config,
        move |data: &mut [T], _| {
            let mut n = 0;
            if !shared.paused.load(Ordering::Relaxed) {
                let mut q = shared.queue.lock().unwrap();
                n = data.len().min(q.samples.len());
                for (d, s) in data.iter_mut().zip(q.samples.drain(..n)) {
                    *d = T::from_sample(s);
                }
                q.played += (n / channels) as u64;
            }
            for d in &mut data[n..] {
                *d = T::EQUILIBRIUM;
            }
        },
        move |e: cpal::Error| {
            // cpal keeps the stream running after everything except a lost device (an underrun,
            // or the PulseAudio ALSA plugin failing a delay query), so only that one stops play.
            if e.kind() == cpal::ErrorKind::DeviceNotAvailable {
                *err_shared.error.lock().unwrap() = Some(e.to_string());
            }
            if reported < 5 {
                reported += 1;
                eprintln!("[audio] device reports: {e}");
            }
        },
        None,
    )
}

fn open_device(want: PcmFormat, policy: RatePolicy) -> Result<DeviceThread> {
    let shared = Arc::new(Shared {
        queue: Mutex::new(Queue::default()),
        paused: AtomicBool::new(false),
        error: Mutex::new(None),
    });
    let (ctl_tx, ctl_rx) = mpsc::channel::<Ctl>();
    let (ready_tx, ready_rx) = mpsc::channel::<Result<(u32, u16)>>();
    let thread_shared = shared.clone();
    let thread = std::thread::Builder::new()
        .name("audio-device".into())
        .spawn(move || {
            let opened = (|| {
                let host = cpal::default_host();
                let device = host
                    .default_output_device()
                    .ok_or_else(|| Error::Device("no output device".into()))?;
                let (config, fmt) = choose_config(&device, want, policy)?;
                let (rate, ch) = (config.sample_rate, config.channels);
                let stream = match fmt {
                    SampleFormat::I16 => build_stream::<i16>(&device, config, thread_shared),
                    SampleFormat::I32 => build_stream::<i32>(&device, config, thread_shared),
                    SampleFormat::U16 => build_stream::<u16>(&device, config, thread_shared),
                    _ => build_stream::<f32>(&device, config, thread_shared),
                }
                .map_err(|e| Error::Device(e.to_string()))?;
                stream.play().map_err(|e| Error::Device(e.to_string()))?;
                eprintln!(
                    "[audio] device {:?}: {rate} Hz, {ch} ch, {fmt:?} (source {} Hz, {} ch)",
                    device
                        .description()
                        .map(|d| d.name().to_string())
                        .unwrap_or_default(),
                    want.sample_rate,
                    want.channels
                );
                Ok((stream, rate, ch))
            })();
            let stream = match opened {
                Ok((stream, rate, ch)) => {
                    let _ = ready_tx.send(Ok((rate, ch)));
                    stream
                }
                Err(e) => {
                    let _ = ready_tx.send(Err(e));
                    return;
                }
            };
            // The stream lives exactly as long as this loop.
            while let Ok(c) = ctl_rx.recv() {
                match c {
                    Ctl::Play => {
                        let _ = stream.play();
                    }
                    Ctl::Pause => {
                        let _ = stream.pause();
                    }
                    Ctl::Close => break,
                }
            }
        })
        .map_err(|e| Error::Device(e.to_string()))?;
    let (rate, channels) = ready_rx
        .recv()
        .map_err(|_| Error::Device("audio thread ended".into()))??;
    Ok(DeviceThread {
        ctl: ctl_tx,
        shared,
        rate,
        channels,
        thread: Some(thread),
    })
}

/// Hands device-format samples to the callback's queue, waiting while it is full.
fn push(dev: &DeviceThread, data: &[f32]) -> Result<()> {
    let dst_ch = usize::from(dev.channels.max(1));
    let cap = (QUEUE_MS * u64::from(dev.rate) / 1000) as usize * dst_ch;
    let mut rest = data;
    let mut last_progress = Instant::now();
    let mut last_played = u64::MAX;
    while !rest.is_empty() {
        if let Some(e) = dev.shared.error.lock().unwrap().take() {
            return Err(Error::Device(e));
        }
        {
            let mut q = dev.shared.queue.lock().unwrap();
            let room = cap.saturating_sub(q.samples.len());
            // Whole frames only, so the callback never splits one.
            let take = (room / dst_ch * dst_ch).min(rest.len());
            if take > 0 {
                q.samples.extend(&rest[..take]);
                q.written += (take / dst_ch) as u64;
                rest = &rest[take..];
            }
            if q.played != last_played {
                last_played = q.played;
                last_progress = Instant::now();
            }
        }
        if rest.is_empty() {
            break;
        }
        if last_progress.elapsed() > STALL {
            return Err(Error::Device("sound device stopped taking audio".into()));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}

impl AudioOutput for CpalOutput {
    fn configure(&mut self, format: PcmFormat) -> Result<()> {
        if self.source == Some(format) && self.device.is_some() {
            self.flush();
            return Ok(());
        }
        // A device that keeps its own rate serves every file; only the conversion changes.
        let keep = self.policy == RatePolicy::KeepDevice && self.device.is_some();
        if !keep {
            self.close_device();
            self.device = Some(open_device(format, self.policy)?);
        }
        let Some(dev) = self.device.as_ref() else {
            return Err(Error::Device("no output device".into()));
        };
        self.resampler = if dev.rate != format.sample_rate {
            Some(
                Resampler::new(format.sample_rate, dev.rate, usize::from(dev.channels))
                    .ok_or_else(|| Error::Device("cannot build resampler".into()))?,
            )
        } else {
            None
        };
        dev.shared.paused.store(self.paused, Ordering::Relaxed);
        self.source = Some(format);
        self.flush();
        Ok(())
    }

    fn write(&mut self, samples: &[f32]) -> Result<()> {
        let (Some(dev), Some(src)) = (&self.device, self.source) else {
            return Err(Error::Device("write before configure".into()));
        };
        let dst_ch = usize::from(dev.channels.max(1));
        self.remixed.clear();
        remix(
            samples,
            usize::from(src.channels),
            dst_ch,
            &mut self.remixed,
        );
        let data = match self.resampler.as_mut() {
            Some(r) => {
                self.resampled.clear();
                r.process(&self.remixed, &mut self.resampled);
                &self.resampled
            }
            None => &self.remixed,
        };
        push(dev, data)
    }

    fn end_of_track(&mut self) -> Result<()> {
        let (Some(dev), Some(r)) = (&self.device, self.resampler.as_mut()) else {
            return Ok(());
        };
        // What the resampler still holds belongs to this track; without it the end is clipped.
        self.resampled.clear();
        r.finish(&mut self.resampled);
        push(dev, &self.resampled)
    }

    fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
        if let Some(d) = &self.device {
            // The flag silences the callback at once; pausing the stream also saves the CPU.
            d.shared.paused.store(paused, Ordering::Relaxed);
            let _ = d.ctl.send(if paused { Ctl::Pause } else { Ctl::Play });
        }
    }

    fn played_frames(&self) -> u64 {
        let p = self
            .device
            .as_ref()
            .map(|d| d.shared.queue.lock().unwrap().played)
            .unwrap_or(0);
        self.to_source(p)
    }

    fn written_frames(&self) -> u64 {
        let w = self
            .device
            .as_ref()
            .map(|d| d.shared.queue.lock().unwrap().written)
            .unwrap_or(0);
        self.to_source(w)
    }

    fn flush(&mut self) {
        if let Some(d) = &self.device {
            let mut q = d.shared.queue.lock().unwrap();
            q.samples.clear();
            q.played = 0;
            q.written = 0;
        }
        if let Some(r) = self.resampler.as_mut() {
            r.reset();
        }
    }

    fn close(&mut self) {
        self.close_device();
        self.source = None;
    }
}

impl Drop for CpalOutput {
    fn drop(&mut self) {
        self.close_device();
    }
}
