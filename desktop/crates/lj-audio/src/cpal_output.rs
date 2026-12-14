// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample, StreamConfig};
use lj_core::{AudioOutput, Error, OutputEvent, PcmFormat, RenderCallback, Result};

/// Samples rendered at once for a device that does not take `f32` (converted afterwards). Sized
/// before the stream starts, so the callback never allocates; a bigger device buffer is filled in
/// several renders.
const SCRATCH_SAMPLES: usize = 16_384;

/// Which sample rate the device runs at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RatePolicy {
    /// The device keeps the rate it already has and we resample. Nothing changes for other apps.
    KeepDevice,
    /// The device is opened at the music's rate when it offers it. On macOS (and with exclusive
    /// access elsewhere) this switches the device for the whole system, so it must be asked for.
    MatchSource,
}

/// Environment variable that picks the [`RatePolicy`]: `device` or `source`.
pub const RATE_ENV: &str = "LATENTJAM_OUTPUT_RATE";

impl RatePolicy {
    /// macOS and Windows: never touch the device. Linux: ALSA's default device is a sound server
    /// that converts by itself, so asking for the music's rate changes no hardware and avoids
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

/// Plays through the system's default sound device with cpal, pulling samples from the player's
/// render callback inside cpal's data callback.
///
/// The cpal stream lives on its own thread because it is not `Send` on every OS; this struct only
/// talks to that thread. What the device reports is kept in two flags for
/// [`AudioOutput::poll_event`]: after a move to another device cpal plays on, but at the format
/// the stream was opened with (the system converts a second time when the new device runs at
/// another rate), so the player compares [`AudioOutput::device_format`] and opens again when it
/// differs; after a loss the stream is dead and is opened again in any case.
pub struct CpalOutput {
    policy: RatePolicy,
    opened: Option<Chosen>,
    stream: Option<StreamThread>,
    events: Arc<Events>,
}

/// The configuration [`AudioOutput::open`] chose, applied when the stream starts.
#[derive(Clone, Debug)]
struct Chosen {
    config: StreamConfig,
    sample_format: SampleFormat,
}

#[derive(Default)]
struct Events {
    changed: AtomicBool,
    lost: AtomicBool,
    /// Why it was lost. Written by the error callback (never by the data callback).
    why: Mutex<Option<String>>,
}

enum Ctl {
    Play,
    Pause,
    Stop,
}

struct StreamThread {
    ctl: Sender<Ctl>,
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
            opened: None,
            stream: None,
            events: Arc::new(Events::default()),
        }
    }

    fn stop_stream(&mut self) {
        if let Some(mut s) = self.stream.take() {
            let _ = s.ctl.send(Ctl::Stop);
            if let Some(t) = s.thread.take() {
                let _ = t.join();
            }
        }
    }
}

fn default_device() -> Result<cpal::Device> {
    cpal::default_host()
        .default_output_device()
        .ok_or_else(|| Error::Device("no output device".into()))
}

fn usable(format: SampleFormat) -> bool {
    matches!(
        format,
        SampleFormat::F32 | SampleFormat::I16 | SampleFormat::I32 | SampleFormat::U16
    )
}

/// Picks the device configuration: its own default, or with [`RatePolicy::MatchSource`] the
/// configuration closest to `want` (same rate, then same channels, then `f32`).
fn choose_config(
    device: &cpal::Device,
    want: PcmFormat,
    policy: RatePolicy,
) -> Result<(StreamConfig, SampleFormat)> {
    let dev_err = |e: &dyn std::fmt::Display| Error::Device(e.to_string());
    let mut best: Option<(u32, cpal::SupportedStreamConfig)> = None;
    if policy == RatePolicy::MatchSource {
        if let Ok(ranges) = device.supported_output_configs() {
            for r in ranges {
                if r.min_sample_rate() > want.sample_rate || r.max_sample_rate() < want.sample_rate
                {
                    continue;
                }
                let score = u32::from(r.channels() == want.channels) * 2
                    + u32::from(r.sample_format() == SampleFormat::F32);
                if usable(r.sample_format()) && best.as_ref().is_none_or(|(s, _)| score > *s) {
                    best = Some((score, r.with_sample_rate(want.sample_rate)));
                }
            }
        }
    }
    // KeepDevice: whatever the device runs at now; asking for anything else could switch it.
    let chosen = match best {
        Some((_, c)) => c,
        None => device.default_output_config().map_err(|e| dev_err(&e))?,
    };
    if !usable(chosen.sample_format()) {
        return Err(Error::Device(format!(
            "the device takes {:?} samples",
            chosen.sample_format()
        )));
    }
    Ok((chosen.config(), chosen.sample_format()))
}

fn format_of(config: &StreamConfig) -> PcmFormat {
    PcmFormat {
        sample_rate: config.sample_rate,
        channels: config.channels,
    }
}

fn build_stream<T>(
    device: &cpal::Device,
    config: StreamConfig,
    mut render: RenderCallback,
    events: Arc<Events>,
) -> std::result::Result<cpal::Stream, cpal::Error>
where
    T: SizedSample + FromSample<f32> + 'static,
{
    let channels = usize::from(config.channels.max(1));
    let mut reported = 0u32;
    let on_error = move |e: cpal::Error| {
        match e.kind() {
            cpal::ErrorKind::DeviceChanged => events.changed.store(true, Ordering::Release),
            // `StreamInvalidated`: the stream can no longer play and must be made again. Windows
            // says so when the default device changes (headphones plugged in, another output
            // chosen): a stream there stays on the device it was opened on.
            cpal::ErrorKind::DeviceNotAvailable | cpal::ErrorKind::StreamInvalidated => {
                if let Ok(mut why) = events.why.lock() {
                    *why = Some(e.to_string());
                }
                events.lost.store(true, Ordering::Release);
            }
            // cpal keeps the stream running after everything else (an underrun, or the
            // PulseAudio ALSA plugin failing a delay query).
            _ => {}
        }
        if reported < 5 {
            reported += 1;
            eprintln!("[audio] device reports: {e}");
        }
    };
    if T::FORMAT == SampleFormat::F32 {
        // The device takes the renderer's own samples: no copy.
        return device.build_output_stream::<f32, _, _>(
            config,
            move |data: &mut [f32], _| render(data),
            on_error,
            None,
        );
    }
    let mut scratch = vec![0f32; SCRATCH_SAMPLES.max(channels) / channels * channels];
    device.build_output_stream::<T, _, _>(
        config,
        move |data: &mut [T], _| {
            for chunk in data.chunks_mut(scratch.len()) {
                let samples = &mut scratch[..chunk.len()];
                render(samples);
                for (d, s) in chunk.iter_mut().zip(samples.iter()) {
                    *d = T::from_sample(*s);
                }
            }
        },
        on_error,
        None,
    )
}

impl AudioOutput for CpalOutput {
    fn open(&mut self, preferred: PcmFormat) -> Result<PcmFormat> {
        self.stop_stream();
        let device = default_device()?;
        let (config, sample_format) = choose_config(&device, preferred, self.policy)?;
        let format = format_of(&config);
        eprintln!(
            "[audio] device {:?}: {} Hz, {} ch, {sample_format:?} (music {} Hz, {} ch)",
            device
                .description()
                .map(|d| d.name().to_string())
                .unwrap_or_default(),
            format.sample_rate,
            format.channels,
            preferred.sample_rate,
            preferred.channels
        );
        self.opened = Some(Chosen {
            config,
            sample_format,
        });
        self.events.changed.store(false, Ordering::Release);
        self.events.lost.store(false, Ordering::Release);
        Ok(format)
    }

    fn start(&mut self, render: RenderCallback) -> Result<()> {
        self.stop_stream();
        let Some(chosen) = self.opened.clone() else {
            return Err(Error::Device("start before open".into()));
        };
        let events = self.events.clone();
        let (ctl_tx, ctl_rx) = mpsc::channel::<Ctl>();
        let (ready_tx, ready_rx) = mpsc::channel::<Result<()>>();
        let thread = std::thread::Builder::new()
            .name("audio-device".into())
            .spawn(move || {
                let built = (|| {
                    let device = default_device()?;
                    let Chosen {
                        config,
                        sample_format,
                    } = chosen;
                    let stream = match sample_format {
                        SampleFormat::I16 => build_stream::<i16>(&device, config, render, events),
                        SampleFormat::I32 => build_stream::<i32>(&device, config, render, events),
                        SampleFormat::U16 => build_stream::<u16>(&device, config, render, events),
                        _ => build_stream::<f32>(&device, config, render, events),
                    }
                    .map_err(|e| Error::Device(e.to_string()))?;
                    stream.play().map_err(|e| Error::Device(e.to_string()))?;
                    Ok(stream)
                })();
                let stream = match built {
                    Ok(stream) => {
                        let _ = ready_tx.send(Ok(()));
                        stream
                    }
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                        return;
                    }
                };
                // The stream (and the renderer inside its callback) lives exactly as long as
                // this loop.
                while let Ok(c) = ctl_rx.recv() {
                    match c {
                        Ctl::Play => {
                            let _ = stream.play();
                        }
                        Ctl::Pause => {
                            let _ = stream.pause();
                        }
                        Ctl::Stop => break,
                    }
                }
            })
            .map_err(|e| Error::Device(e.to_string()))?;
        ready_rx
            .recv()
            .map_err(|_| Error::Device("audio thread ended".into()))??;
        self.stream = Some(StreamThread {
            ctl: ctl_tx,
            thread: Some(thread),
        });
        Ok(())
    }

    fn set_paused(&mut self, paused: bool) {
        if let Some(s) = &self.stream {
            let _ = s.ctl.send(if paused { Ctl::Pause } else { Ctl::Play });
        }
    }

    fn stop(&mut self) {
        self.stop_stream();
    }

    fn poll_event(&mut self) -> Option<OutputEvent> {
        if self.events.lost.swap(false, Ordering::AcqRel) {
            self.events.changed.store(false, Ordering::Release);
            let why = self
                .events
                .why
                .lock()
                .ok()
                .and_then(|mut w| w.take())
                .unwrap_or_else(|| "the sound device is gone".into());
            return Some(OutputEvent::DeviceLost(why));
        }
        if self.events.changed.swap(false, Ordering::AcqRel) {
            return Some(OutputEvent::DeviceChanged);
        }
        None
    }

    fn device_format(&mut self, preferred: PcmFormat) -> Result<PcmFormat> {
        let device = default_device()?;
        let (config, _) = choose_config(&device, preferred, self.policy)?;
        Ok(format_of(&config))
    }
}

impl Drop for CpalOutput {
    fn drop(&mut self) {
        self.stop_stream();
    }
}
