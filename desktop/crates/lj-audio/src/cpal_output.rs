// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Instant;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample, StreamConfig};
use lj_core::{AudioOutput, Error, OutputEvent, PcmFormat, RenderCallback, Result, Wake};

use crate::device_watch;
use crate::output_device::{describe, find_device, OutputDevice, OutputDeviceId, OutputSelection};
use crate::presence::Presence;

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

/// Plays through the sound device the [`OutputSelection`] names (the system's default unless the
/// user chose another) with cpal, pulling samples from the player's
/// render callback inside cpal's data callback.
///
/// The cpal stream lives on its own thread because it is not `Send` on every OS; this struct only
/// talks to that thread. What the device reports is kept in two flags for
/// [`AudioOutput::poll_event`]: after a move to another device cpal plays on, but at the format
/// the stream was opened with (the system converts a second time when the new device runs at
/// another rate), so the player compares [`AudioOutput::device_format`] and opens again when it
/// differs; after a loss the stream is dead and is opened again in any case.
///
/// The system default is opened as cpal's default device, so where the system moves its streams
/// (macOS) it plays on wherever the default goes; a chosen device is opened by its id and stays on
/// it. A chosen device that is missing at open (unplugged, or gone mid-playback, which the player
/// answers by opening again) is replaced by the system default; the choice is kept, and when the
/// system says the device list changed and the device is back, [`AudioOutput::poll_event`] asks
/// the player to open again ([`OutputEvent::Reopen`]). Playing on the system default, a change in
/// the device list (the default moved elsewhere, where the system carries the stream along) also
/// renews [`OutputSelection::playing`], so the output level follows the device that plays.
///
/// When the device that played is no longer there, [`AudioOutput::poll_event`] says so first
/// ([`OutputEvent::Unplugged`], [`crate::presence`]). On Linux the default is the sound server,
/// which is always there: headphones pulled out of it are the server's to see (WirePlumber then
/// pauses players through MPRIS), and only a chosen device is seen to go here.
pub struct CpalOutput {
    policy: RatePolicy,
    selection: OutputSelection,
    opened: Option<Chosen>,
    stream: Option<StreamThread>,
    events: Arc<Events>,
    /// The device-list generation at which [`OutputSelection::playing`] was last read.
    seen_generation: u64,
    presence: Presence,
    /// The device-list generation at which the device that plays was last looked for.
    presence_generation: u64,
}

/// The configuration [`AudioOutput::open`] chose, applied when the stream starts.
#[derive(Clone, Debug)]
struct Chosen {
    config: StreamConfig,
    sample_format: SampleFormat,
    /// The device opened: `None` for the system default.
    device: Option<OutputDeviceId>,
}

#[derive(Default)]
struct Events {
    changed: AtomicBool,
    lost: AtomicBool,
    /// Why it was lost. Written by the error callback (never by the data callback).
    why: Mutex<Option<String>>,
    /// The player's wake, called by the error callback after a flag is set (never by the data
    /// callback).
    wake: Mutex<Option<Wake>>,
}

impl Events {
    /// The stream can no longer play, and must be made again.
    fn lose(&self, e: &cpal::Error) {
        if let Ok(mut why) = self.why.lock() {
            *why = Some(e.to_string());
        }
        self.lost.store(true, Ordering::Release);
        self.wake();
    }

    fn wake(&self) {
        if let Ok(wake) = self.wake.lock() {
            if let Some(wake) = wake.as_ref() {
                wake();
            }
        }
    }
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
        CpalOutput::with_selection(policy, OutputSelection::default())
    }

    /// Plays where `selection` says; the caller keeps a clone to change it.
    pub fn with_selection(policy: RatePolicy, selection: OutputSelection) -> CpalOutput {
        CpalOutput {
            policy,
            selection,
            opened: None,
            stream: None,
            events: Arc::new(Events::default()),
            seen_generation: 0,
            presence: Presence::default(),
            presence_generation: 0,
        }
    }

    /// The device that plays now, for the settings, the output level and [`Presence`].
    fn plays_on(&mut self, device: Option<OutputDevice>) {
        #[cfg(target_os = "macos")]
        if let Some((_, uid)) = device.as_ref().and_then(|d| d.id.as_str().split_once(':')) {
            crate::coreaudio_ffi::watch_format(uid);
        }
        self.presence.plays_on(device.clone(), Instant::now());
        self.selection.set_playing(device);
    }

    /// Whether the system default would be opened at another format than the stream was.
    fn runs_otherwise(&self) -> bool {
        let Some(opened) = self.opened.as_ref().map(|c| format_of(&c.config)) else {
            return false;
        };
        let now = default_device().and_then(|d| choose_config(&d, opened, self.policy));
        now.is_ok_and(|(config, _)| format_of(&config) != opened)
    }

    /// Whether the device that played was pulled out. One atomic read unless the stream was lost
    /// or the system said the device list changed.
    fn pulled_out(&mut self) -> bool {
        let generation = device_watch::generation();
        let lost = self.events.lost.load(Ordering::Acquire);
        if !lost && generation == self.presence_generation {
            return false;
        }
        self.presence_generation = generation;
        self.presence.pulled_out(Instant::now(), |id| {
            find_device(id)
                .and_then(|d| describe(&d, false))
                .map(|d| d.kind)
        })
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

/// The device `id` names, or the system default for `None`.
fn device_for(id: Option<&OutputDeviceId>) -> Result<cpal::Device> {
    match id {
        Some(id) => find_device(id)
            .ok_or_else(|| Error::Device(format!("the sound device {id} is not there"))),
        None => default_device(),
    }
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

/// What an error cpal reports of a running stream means for it.
#[derive(Debug, PartialEq, Eq)]
enum News {
    /// It plays on another device now.
    Moved,
    /// It plays no more and must be made again.
    Lost,
    PlaysOn,
}

/// `ends_on_errors`: the system's stream ends with any error it reports (cpal's WASAPI thread),
/// say when the Windows Audio service is restarted. Elsewhere it plays on after an underrun or the
/// PulseAudio ALSA plugin failing a delay query.
fn news(kind: cpal::ErrorKind, ends_on_errors: bool) -> News {
    use cpal::ErrorKind as K;
    match kind {
        K::DeviceChanged => News::Moved,
        // `StreamInvalidated`: Windows says so when the default device changes (headphones plugged
        // in, another output chosen): a stream there stays on the device it was opened on.
        K::DeviceNotAvailable | K::StreamInvalidated => News::Lost,
        K::Xrun | K::RealtimeDenied => News::PlaysOn,
        _ if ends_on_errors => News::Lost,
        _ => News::PlaysOn,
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
        match news(e.kind(), cfg!(windows)) {
            News::Moved => {
                events.changed.store(true, Ordering::Release);
                events.wake();
            }
            News::Lost => events.lose(&e),
            News::PlaysOn => {}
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
        let generation = device_watch::generation();
        let (device, chosen) = {
            let mut s = self.selection.lock();
            s.changed = false;
            let found = s
                .routing
                .on_open(generation, |id| find_device(id).map(|d| (d, id.clone())));
            if s.routing.fell_back() {
                if let Some(id) = s.routing.choice().device() {
                    eprintln!("[audio] the chosen device {id} is not there: the default plays");
                }
            }
            match found {
                Some((device, id)) => (device, Some(id)),
                None => (default_device()?, None),
            }
        };
        let (config, sample_format) = choose_config(&device, preferred, self.policy)?;
        let format = format_of(&config);
        self.plays_on(describe(&device, chosen.is_none()));
        self.seen_generation = generation;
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
            device: chosen,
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
        let trouble = self.events.clone();
        let (ctl_tx, ctl_rx) = mpsc::channel::<Ctl>();
        let (ready_tx, ready_rx) = mpsc::channel::<Result<()>>();
        let thread = std::thread::Builder::new()
            .name("audio-device".into())
            .spawn(move || {
                let built = (|| {
                    let Chosen {
                        config,
                        sample_format,
                        device,
                    } = chosen;
                    let device = device_for(device.as_ref())?;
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
                            // A device that will not start again is as good as gone: the
                            // player opens one anew.
                            if let Err(e) = stream.play() {
                                trouble.lose(&e);
                            }
                        }
                        Ctl::Pause => {
                            // Some ALSA devices cannot pause: they play the silence.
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
        if self.opened.is_some() && self.pulled_out() {
            // The player opens again for this: a stream lost by the same pull is part of it.
            self.events.lost.store(false, Ordering::Release);
            self.events.changed.store(false, Ordering::Release);
            return Some(OutputEvent::Unplugged);
        }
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
        // Nothing open: the next open reads the choice anyway.
        self.opened.as_ref()?;
        let mut s = self.selection.lock();
        if s.changed {
            s.changed = false;
            return Some(OutputEvent::Reopen);
        }
        // One atomic read unless the system said the device list changed while the default
        // stands in for a missing chosen device.
        let generation = device_watch::generation();
        if s.routing
            .should_return(generation, |id| find_device(id).is_some())
        {
            eprintln!("[audio] the chosen device is back: opening it again");
            return Some(OutputEvent::Reopen);
        }
        // On the system default the stream may have been carried to another device without a
        // reopen (macOS): after a change in the device list, say which device plays now.
        let on_default = self.opened.as_ref().is_some_and(|c| c.device.is_none());
        if on_default && generation != self.seen_generation {
            self.seen_generation = generation;
            drop(s);
            let now = default_device().ok().and_then(|d| describe(&d, true));
            if now.is_some() && now != self.selection.playing() {
                self.plays_on(now);
            }
            // The same device may run at another rate now, or with other channels: the player
            // compares and opens again. (Elsewhere the stream itself says so, and it ends.)
            if cfg!(target_os = "macos") && self.runs_otherwise() {
                return Some(OutputEvent::DeviceChanged);
            }
        }
        None
    }

    fn set_wake(&mut self, wake: Wake) {
        // A change in the device list may be a chosen device coming back, or the default moving.
        device_watch::wake_on_change(&wake);
        if let Ok(mut slot) = self.events.wake.lock() {
            *slot = Some(wake);
        }
    }

    fn device_format(&mut self, preferred: PcmFormat) -> Result<PcmFormat> {
        let open = self.opened.as_ref().and_then(|c| c.device.as_ref());
        let device = device_for(open).or_else(|_| default_device())?;
        let (config, _) = choose_config(&device, preferred, self.policy)?;
        Ok(format_of(&config))
    }
}

impl Drop for CpalOutput {
    fn drop(&mut self) {
        self.stop_stream();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::output_device::{OutputChoice, OutputDeviceId};

    const MUSIC: PcmFormat = PcmFormat {
        sample_rate: 44_100,
        channels: 2,
    };

    #[test]
    fn a_stream_the_system_ended_is_made_again() {
        use cpal::ErrorKind as K;
        for windows in [false, true] {
            assert_eq!(news(K::DeviceChanged, windows), News::Moved);
            assert_eq!(news(K::DeviceNotAvailable, windows), News::Lost);
            assert_eq!(news(K::StreamInvalidated, windows), News::Lost);
            assert_eq!(news(K::Xrun, windows), News::PlaysOn);
        }
        for kind in [K::HostUnavailable, K::DeviceBusy, K::BackendError] {
            assert_eq!(news(kind, true), News::Lost);
            assert_eq!(news(kind, false), News::PlaysOn);
        }
    }

    /// A headset after a call: the same device, at its own rate again. Skipped on a machine
    /// without any output device.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_default_device_that_runs_at_another_rate_is_opened_again() {
        let mut out = CpalOutput::with_selection(
            RatePolicy::KeepDevice,
            OutputSelection::new(OutputChoice::SystemDefault),
        );
        if out.open(MUSIC).is_err() {
            return;
        }
        crate::refresh_output_devices().ok();
        assert_eq!(out.poll_event(), None, "as it was opened");
        // As if it had been opened during the call.
        let opened = out.opened.as_mut().expect("open");
        opened.config.sample_rate = 1_234;
        crate::refresh_output_devices().ok();
        assert_eq!(out.poll_event(), Some(OutputEvent::DeviceChanged));
    }

    /// Opens (never starts: no stream, no sound) with a chosen device that cannot exist. Skipped
    /// on a machine without any output device.
    #[test]
    fn a_missing_chosen_device_falls_back_to_the_default_and_is_kept() {
        if cpal::default_host().default_output_device().is_none() {
            return;
        }
        let gone = OutputDeviceId::parse(if cfg!(target_os = "macos") {
            "coreaudio:no-such-device-uid"
        } else if cfg!(windows) {
            "wasapi:{0.0.0.00000000}.{00000000-0000-0000-0000-000000000000}"
        } else {
            "alsa:plughw:CARD=NoSuchCard,DEV=0"
        })
        .unwrap();
        let selection = OutputSelection::new(OutputChoice::Device(gone.clone()));
        let mut out = CpalOutput::with_selection(RatePolicy::KeepDevice, selection.clone());
        if out.open(MUSIC).is_err() {
            return; // a default device that cannot be opened: nothing to see here
        }
        assert!(selection.fell_back());
        assert_eq!(selection.choice(), OutputChoice::Device(gone));
        assert!(selection.playing().is_some_and(|d| d.is_default));
        assert!(out.device_format(MUSIC).is_ok());
        // The list changes, but the device is still not there: nothing to do.
        crate::refresh_output_devices().ok();
        assert_eq!(out.poll_event(), None);
        // The user picks the system default: the output asks to be opened again, once.
        selection.set_choice(OutputChoice::SystemDefault);
        assert_eq!(out.poll_event(), Some(OutputEvent::Reopen));
        assert_eq!(out.poll_event(), None);
        out.open(MUSIC).unwrap();
        assert!(!selection.fell_back());
        out.stop();
    }

    /// No device is opened: the list's change alone wakes the player, which then asks.
    #[test]
    fn a_change_in_the_device_list_wakes_the_player() {
        use std::sync::atomic::AtomicUsize;
        let mut out =
            CpalOutput::with_selection(RatePolicy::KeepDevice, OutputSelection::default());
        let calls = Arc::new(AtomicUsize::new(0));
        let counted = calls.clone();
        out.set_wake(Arc::new(move || {
            counted.fetch_add(1, Ordering::SeqCst);
        }));
        crate::device_watch::bump();
        assert!(calls.load(Ordering::SeqCst) >= 1);
        // A flag the device's error callback sets wakes it too.
        let before = calls.load(Ordering::SeqCst);
        out.events.wake();
        assert!(calls.load(Ordering::SeqCst) > before);
    }

    #[test]
    fn nothing_is_asked_before_the_first_open() {
        let selection = OutputSelection::default();
        let mut out = CpalOutput::with_selection(RatePolicy::KeepDevice, selection.clone());
        selection.set_choice(OutputChoice::Device(
            OutputDeviceId::parse("alsa:plughw:CARD=X,DEV=0").unwrap(),
        ));
        assert_eq!(out.poll_event(), None);
        assert_eq!(selection.playing(), None);
    }
}
