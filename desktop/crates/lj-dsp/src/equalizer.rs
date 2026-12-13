// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The app's 10-band equalizer with bass shelf, output level ("pre-amp"), look-ahead limiter,
//! restart fade, PCM16 dither and Media3-style drain: a port of lj_equalizer.cpp / .h.
//!
//! Threading is the C++'s: one render owner ([`Equalizer`], `&mut self`) and one serialized
//! settings producer, which may live on another thread through an [`EqControl`]. The tone is
//! handed over in a lock-free triple buffer of atomics (the C++'s `ConfigMailbox`), the level and
//! the settle / snap requests in atomics. The render path takes no lock and never allocates.

use std::sync::atomic::{AtomicI32, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use crate::biquad::{cpp_max, cpp_min, Biquad, BiquadDesign};
use crate::ftz::{flush64, narrow, widen};
use crate::limiter::{cpp_clamp, Limiter};

/// Number of graphic-EQ bands.
pub const BANDS: usize = 10;
/// Centre frequencies of the bands in Hz (`kFrequencies`).
pub const BAND_FREQUENCIES: [i32; BANDS] = [31, 62, 125, 250, 500, 1000, 2000, 4000, 8000, 16000];
/// Band level range in millibels (hundredths of a dB); values outside are clamped.
pub const BAND_LEVEL_RANGE: (i32, i32) = (-1500, 1500);
/// Bass boost range (0..1000 = 0..9 dB low shelf at 100 Hz); values outside are clamped.
pub const BASS_RANGE: (i32, i32) = (0, 1000);
/// Output level ("pre-amp") range in millibels; values outside are clamped (no boost above 0).
pub const PREAMP_RANGE: (i32, i32) = (-3000, 0);
/// Most channels a stream may have.
pub const MAX_CHANNELS: usize = 32;
/// Highest sample rate accepted.
pub const MAX_SAMPLE_RATE: u32 = 768_000;

const FILTERS: usize = BANDS + 1;
const INITIAL_DITHER_SEED: u64 = 0x9e37_79b9_7f4a_7c15;
const LIMITER_CEILING: f32 = 0.944_060_9; // -0.5 dBFS, as the C++'s double(0.9440609f)

/// The settings the app publishes (`lj_eq_set_settings`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EqSettings {
    /// Tone on (bands + bass). The output level applies either way.
    pub enabled: bool,
    /// Band levels in millibels, -1500..=1500, at [`BAND_FREQUENCIES`].
    pub levels: [i32; BANDS],
    /// Bass shelf strength 0..=1000 (x 0.009 dB).
    pub bass: i32,
    /// Output level in millibels, -3000..=0; 0 is unity.
    pub preamp: i32,
}

type ToneKey = [i32; BANDS + 2];

fn tone_key(enabled: bool, levels: &[i32; BANDS], bass: i32) -> ToneKey {
    let mut key = [0; BANDS + 2];
    if !enabled {
        return key;
    }
    key[0] = 1;
    for i in 0..BANDS {
        key[i + 1] = levels[i].clamp(BAND_LEVEL_RANGE.0, BAND_LEVEL_RANGE.1);
    }
    key[BANDS + 1] = bass.clamp(BASS_RANGE.0, BASS_RANGE.1);
    key
}

/// Millibels to the linear pre-amp gain; exactly 1 at 0 so a flat stream stays bit-exact.
pub fn preamp_gain(preamp: i32) -> f64 {
    let clamped = preamp.clamp(PREAMP_RANGE.0, PREAMP_RANGE.1);
    if clamped == 0 {
        1.0
    } else {
        10f64.powf(clamped as f64 / 2000.0)
    }
}

/// The tone curve (`Config`). The pre-amp is not part of it.
#[derive(Clone, Copy)]
struct Config {
    filters: [Biquad; FILTERS],
    count: usize,
    headroom: f64,
    gain: f64,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            filters: [Biquad::default(); FILTERS],
            count: 0,
            headroom: 0.0,
            gain: 1.0,
        }
    }
}

impl Config {
    fn new(rate: i32, enabled: bool, levels: &[i32; BANDS], bass: i32) -> Self {
        let mut config = Config::default();
        if enabled {
            let mut boost = 0.0f64;
            for i in 0..BANDS {
                if BAND_FREQUENCIES[i] as f64 >= rate as f64 * 0.45 {
                    continue;
                }
                let db = levels[i].clamp(BAND_LEVEL_RANGE.0, BAND_LEVEL_RANGE.1) as f64 / 100.0;
                boost = cpp_max(boost, db);
                if db != 0.0 {
                    config.filters[config.count].peak_db_q(
                        BAND_FREQUENCIES[i] as f64 / rate as f64,
                        db,
                        1.4,
                        BiquadDesign::Cookbook,
                    );
                    config.count += 1;
                }
            }
            let bass_db = bass.clamp(BASS_RANGE.0, BASS_RANGE.1) as f64 * 0.009;
            if bass_db > 0.0 {
                config.filters[config.count].low_shelf_db_q(
                    cpp_min(100.0, rate as f64 * 0.1) / rate as f64,
                    bass_db,
                    0.5f64.sqrt(),
                    BiquadDesign::Cookbook,
                );
                config.count += 1;
                boost = cpp_max(boost, bass_db);
            }
            config.headroom = cpp_clamp(boost, 0.0, 2.0);
        }
        config.gain = if config.headroom == 0.0 {
            1.0
        } else {
            10f64.powf(-config.headroom / 20.0)
        };
        config
    }

    fn response(&self, frequency: f64, rate: i32) -> f64 {
        let mut result = -self.headroom;
        for filter in &self.filters[..self.count] {
            result += filter.response_db(frequency / rate as f64);
        }
        result
    }
}

const SLOT_WORDS: usize = FILTERS * 5 + 3;

/// One triple-buffer slot: a `Config` as atomics (coefficients as `f64` bits).
struct ConfigSlot([AtomicU64; SLOT_WORDS]);

impl ConfigSlot {
    fn new() -> Self {
        let slot = ConfigSlot(std::array::from_fn(|_| AtomicU64::new(0)));
        slot.store(&Config::default());
        slot
    }

    fn store(&self, config: &Config) {
        for (i, filter) in config.filters.iter().enumerate() {
            for (j, c) in filter.coefficients().iter().enumerate() {
                self.0[i * 5 + j].store(c.to_bits(), Ordering::Relaxed);
            }
        }
        self.0[FILTERS * 5].store(config.count as u64, Ordering::Relaxed);
        self.0[FILTERS * 5 + 1].store(config.headroom.to_bits(), Ordering::Relaxed);
        self.0[FILTERS * 5 + 2].store(config.gain.to_bits(), Ordering::Relaxed);
    }

    fn word(&self, i: usize) -> f64 {
        f64::from_bits(self.0[i].load(Ordering::Relaxed))
    }

    fn count(&self) -> usize {
        (self.0[FILTERS * 5].load(Ordering::Relaxed) as usize).min(FILTERS)
    }

    fn gain(&self) -> f64 {
        self.word(FILTERS * 5 + 2)
    }

    fn coefficients(&self, i: usize) -> [f64; 5] {
        std::array::from_fn(|j| self.word(i * 5 + j))
    }
}

/// Fixed-size triple buffer (`ConfigMailbox`); dirty bit 4 travels with the exchanged index.
struct Mailbox {
    slots: [ConfigSlot; 3],
    middle: AtomicI32,
}

impl Mailbox {
    fn publish(&self, producer: &mut usize, config: &Config) {
        self.slots[*producer].store(config);
        *producer = (self.middle.swap(*producer as i32 | 4, Ordering::AcqRel) & 3) as usize;
    }

    fn consume(&self, consumer: &mut usize) -> bool {
        if self.middle.load(Ordering::Acquire) & 4 == 0 {
            return false;
        }
        *consumer = (self.middle.swap(*consumer as i32, Ordering::AcqRel) & 3) as usize;
        true
    }
}

struct Producer {
    index: usize,
    published_tone: ToneKey,
    tone_published: bool,
}

struct Shared {
    rate: i32,
    mailbox: Mailbox,
    producer: Mutex<Producer>,
    preamp_published: AtomicU64,
    settled_ceiling: AtomicU64,
    snapped_level: AtomicU64,
    meter_gain: AtomicU32,
    last_render: AtomicU64,
    epoch: Instant,
}

fn load_f64(a: &AtomicU64) -> f64 {
    f64::from_bits(a.load(Ordering::Acquire))
}

fn swap_zero(a: &AtomicU64) -> f64 {
    f64::from_bits(a.swap(0f64.to_bits(), Ordering::AcqRel))
}

impl Shared {
    fn now_nanos(&self) -> u64 {
        // +1 so that "never rendered" (0) cannot be confused with the first instant.
        (self.epoch.elapsed().as_nanos() as u64).saturating_add(1)
    }

    fn set_settings(&self, s: &EqSettings) {
        let mut producer = self.producer.lock().unwrap_or_else(|e| e.into_inner());
        let tone = tone_key(s.enabled, &s.levels, s.bass);
        if !producer.tone_published || tone != producer.published_tone {
            let config = Config::new(self.rate, s.enabled, &s.levels, s.bass);
            self.mailbox.publish(&mut producer.index, &config);
            producer.published_tone = tone;
            producer.tone_published = true;
        }
        self.preamp_published
            .store(preamp_gain(s.preamp).to_bits(), Ordering::Release);
    }

    fn settle_preamp(&self) {
        let cap = load_f64(&self.preamp_published);
        let mut prev = self.settled_ceiling.load(Ordering::Relaxed);
        while f64::from_bits(prev) == 0.0 || cap < f64::from_bits(prev) {
            match self.settled_ceiling.compare_exchange_weak(
                prev,
                cap.to_bits(),
                Ordering::Release,
                Ordering::Relaxed,
            ) {
                Ok(_) => break,
                Err(actual) => prev = actual,
            }
        }
    }

    fn snap_preamp(&self) {
        let target = load_f64(&self.preamp_published);
        self.settled_ceiling
            .store(0f64.to_bits(), Ordering::Release);
        self.snapped_level
            .store(target.to_bits(), Ordering::Release);
    }

    fn take_meter_gain(&self) -> f32 {
        let value = f32::from_bits(self.meter_gain.swap(1f32.to_bits(), Ordering::Relaxed));
        let last = self.last_render.load(Ordering::Acquire);
        if last != 0 && self.now_nanos().wrapping_sub(last) <= 500_000_000 {
            value
        } else {
            1.0
        }
    }

    fn report(&self, gain: f64) {
        let value = narrow(gain);
        let mut old = self.meter_gain.load(Ordering::Relaxed);
        while value < f32::from_bits(old) {
            match self.meter_gain.compare_exchange_weak(
                old,
                value.to_bits(),
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => break,
                Err(actual) => old = actual,
            }
        }
        self.last_render.store(self.now_nanos(), Ordering::Release);
    }
}

/// A settings handle for another thread (the C++'s serialized producer plus the any-thread
/// calls). Cheap to clone; every clone talks to the same [`Equalizer`].
#[derive(Clone)]
pub struct EqControl {
    shared: Arc<Shared>,
}

impl EqControl {
    /// `lj_eq_set_settings`: publishes a new tone (only when it changed) and output level.
    pub fn set_settings(&self, settings: &EqSettings) {
        self.shared.set_settings(settings);
    }
    /// `lj_eq_settle_preamp`: a lower published level holds at the next block, no ramp.
    pub fn settle_preamp(&self) {
        self.shared.settle_preamp();
    }
    /// `lj_eq_snap_preamp`: the published level holds at the next block (or reset), up or down.
    pub fn snap_preamp(&self) {
        self.shared.snap_preamp();
    }
    /// `lj_eq_take_meter_gain`: the limiter's minimum gain since the last call (1 when stale).
    pub fn take_meter_gain(&self) -> f32 {
        self.shared.take_meter_gain()
    }
}

/// A filter bank: one set of biquads per channel.
#[derive(Clone)]
struct Bank {
    channels: Vec<[Biquad; FILTERS]>,
    count: usize,
    gain: f64,
}

impl Bank {
    fn new(channels: usize) -> Self {
        Bank {
            channels: vec![[Biquad::default(); FILTERS]; channels],
            count: 0,
            gain: 1.0,
        }
    }

    fn configure(&mut self, slot: &ConfigSlot) {
        self.count = slot.count();
        self.gain = slot.gain();
        for i in 0..self.count {
            let source = Biquad::from_coefficients(slot.coefficients(i));
            for channel in self.channels.iter_mut() {
                channel[i].copy_from(&source);
                channel[i].reset();
            }
        }
    }

    fn copy_from(&mut self, other: &Bank) {
        self.channels.copy_from_slice(&other.channels);
        self.count = other.count;
        self.gain = other.gain;
    }

    #[inline(always)]
    fn sample(&mut self, input: f64, channel: usize) -> f64 {
        let mut output = flush64(input * self.gain);
        for filter in &mut self.channels[channel][..self.count] {
            output = filter.process(output);
        }
        output
    }
}

/// The stream as its last input frame left it, kept while a drain pushes silence through.
struct Kept {
    banks: [Bank; 2],
    transition_position: i32,
    active: usize,
    fade_position: i32,
    transitioning: bool,
    preamp: f64,
    preamp_target: f64,
    preamp_step: f64,
    preamp_remaining: i32,
    preamp_rising: bool,
}

/// Uniform [0, 1) from xorshift64*.
fn next_uniform(state: &mut u64) -> f64 {
    *state ^= *state >> 12;
    *state ^= *state << 25;
    *state ^= *state >> 27;
    let word = state.wrapping_mul(0x2545_f491_4f6c_dd1d);
    (word >> 11) as f64 * (1.0 / 9_007_199_254_740_992.0)
}

/// +-1 LSB triangular dither when active; exact digital silence stays 0. Advances the generator
/// per sample either way.
fn quantize(sample: f32, dither: bool, rng: &mut u64) -> i16 {
    let triangle = next_uniform(rng) + next_uniform(rng) - 1.0;
    let scaled = widen(sample) * 32768.0;
    let noise = if dither && sample != 0.0 {
        triangle
    } else {
        0.0
    };
    cpp_clamp((scaled + noise + 0.5).floor(), -32768.0, 32767.0) as i16
}

/// One equalizer stream (`lj_equalizer`). See the crate README for the behaviour.
pub struct Equalizer {
    shared: Arc<Shared>,
    rate: i32,
    channels: usize,
    transition_frames: i32,
    rise_frames: i32,
    transition_position: i32,
    active: usize,
    fade_frames: i32,
    fade_position: i32,
    transitioning: bool,
    consumer: usize,
    banks: [Bank; 2],
    limiter: Limiter,
    priming: usize,
    pending: usize,
    dither_state: u64,
    kept: Kept,
    preamp: f64,
    preamp_target: f64,
    preamp_step: f64,
    preamp_remaining: i32,
    preamp_rising: bool,
    start_level_seeded: bool,
    peak_level: f64,
    kept_limiter: Limiter,
    draining: bool,
    /// Port-only: take the idle bypass shortcut (tests turn it off to check it changes nothing).
    pub(crate) idle_fast_path: bool,
}

impl Equalizer {
    /// `lj_eq_create`: 1..=768000 Hz, 1..=32 channels; `None` otherwise. Call [`reset`] (after
    /// the first [`set_settings`]) before rendering, as the app does.
    ///
    /// [`reset`]: Equalizer::reset
    /// [`set_settings`]: Equalizer::set_settings
    pub fn new(sample_rate: u32, channels: usize) -> Option<Self> {
        if sample_rate == 0
            || sample_rate > MAX_SAMPLE_RATE
            || channels == 0
            || channels > MAX_CHANNELS
        {
            return None;
        }
        let rate = sample_rate as i32;
        let shared = Arc::new(Shared {
            rate,
            mailbox: Mailbox {
                slots: [ConfigSlot::new(), ConfigSlot::new(), ConfigSlot::new()],
                middle: AtomicI32::new(1),
            },
            producer: Mutex::new(Producer {
                index: 2,
                published_tone: [0; BANDS + 2],
                tone_published: false,
            }),
            preamp_published: AtomicU64::new(1f64.to_bits()),
            settled_ceiling: AtomicU64::new(0),
            snapped_level: AtomicU64::new(0),
            meter_gain: AtomicU32::new(1f32.to_bits()),
            last_render: AtomicU64::new(0),
            epoch: Instant::now(),
        });
        let limiter = Limiter::new(sample_rate, channels);
        let fade_frames = (rate / 200).max(1);
        Some(Equalizer {
            shared,
            rate,
            channels,
            transition_frames: (rate / 50).max(1),
            rise_frames: rate.max(1),
            transition_position: 0,
            active: 0,
            fade_frames,
            fade_position: fade_frames,
            transitioning: false,
            consumer: 0,
            banks: [Bank::new(channels), Bank::new(channels)],
            priming: limiter.latency,
            limiter,
            pending: 0,
            dither_state: INITIAL_DITHER_SEED,
            kept: Kept {
                banks: [Bank::new(channels), Bank::new(channels)],
                transition_position: 0,
                active: 0,
                fade_position: 0,
                transitioning: false,
                preamp: 1.0,
                preamp_target: 1.0,
                preamp_step: 0.0,
                preamp_remaining: 0,
                preamp_rising: false,
            },
            preamp: 1.0,
            preamp_target: 1.0,
            preamp_step: 0.0,
            preamp_remaining: 0,
            preamp_rising: false,
            start_level_seeded: false,
            peak_level: 0.0,
            kept_limiter: Limiter::new(sample_rate, channels),
            draining: false,
            idle_fast_path: true,
        })
    }

    /// Test hook: turn the idle-bypass shortcut off (results must not change).
    #[doc(hidden)]
    pub fn set_idle_fast_path(&mut self, on: bool) {
        self.idle_fast_path = on;
    }

    #[cfg(test)]
    pub(crate) fn limiter_idle(&self) -> bool {
        self.limiter.idle()
    }

    #[cfg(test)]
    pub(crate) fn limiter_state(&self) -> (f64, f64) {
        (self.limiter.current_gain, self.limiter.sum_offset())
    }

    /// A settings handle for another thread.
    pub fn control(&self) -> EqControl {
        EqControl {
            shared: Arc::clone(&self.shared),
        }
    }

    /// Sample rate in Hz.
    pub fn sample_rate(&self) -> u32 {
        self.rate as u32
    }

    /// `lj_eq_channel_count`.
    pub fn channels(&self) -> usize {
        self.channels
    }

    /// `lj_eq_set_settings` (same as [`EqControl::set_settings`]).
    pub fn set_settings(&self, settings: &EqSettings) {
        self.shared.set_settings(settings);
    }

    /// `lj_eq_settle_preamp`.
    pub fn settle_preamp(&self) {
        self.shared.settle_preamp();
    }

    /// `lj_eq_snap_preamp`.
    pub fn snap_preamp(&self) {
        self.shared.snap_preamp();
    }

    /// `lj_eq_take_meter_gain`.
    pub fn take_meter_gain(&self) -> f32 {
        self.shared.take_meter_gain()
    }

    fn tone_bypass(&self) -> bool {
        !self.transitioning
            && self.banks[self.active].count == 0
            && self.banks[self.active].gain == 1.0
    }

    fn unity_bypass(&self) -> bool {
        self.tone_bypass() && self.preamp == 1.0 && self.preamp_remaining == 0
    }

    fn keep(&mut self) {
        self.kept.banks[0].copy_from(&self.banks[0]);
        self.kept.banks[1].copy_from(&self.banks[1]);
        self.kept.transition_position = self.transition_position;
        self.kept.active = self.active;
        self.kept.fade_position = self.fade_position;
        self.kept.transitioning = self.transitioning;
        self.kept.preamp = self.preamp;
        self.kept.preamp_target = self.preamp_target;
        self.kept.preamp_step = self.preamp_step;
        self.kept.preamp_remaining = self.preamp_remaining;
        self.kept.preamp_rising = self.preamp_rising;
        self.limiter.copy_state_to(&mut self.kept_limiter);
        self.draining = true;
    }

    fn resume(&mut self) {
        self.banks[0].copy_from(&self.kept.banks[0]);
        self.banks[1].copy_from(&self.kept.banks[1]);
        self.transition_position = self.kept.transition_position;
        self.active = self.kept.active;
        self.fade_position = self.kept.fade_position;
        self.transitioning = self.kept.transitioning;
        self.preamp = self.kept.preamp;
        self.preamp_target = self.kept.preamp_target;
        self.preamp_step = self.kept.preamp_step;
        self.preamp_remaining = self.kept.preamp_remaining;
        self.preamp_rising = self.kept.preamp_rising;
        self.kept_limiter.copy_state_to(&mut self.limiter);
        self.priming = self.limiter.latency;
        self.draining = false;
    }

    fn settle_level(&mut self, target: f64) {
        self.preamp = target;
        self.preamp_target = target;
        self.preamp_step = 0.0;
        self.preamp_remaining = 0;
        self.preamp_rising = false;
    }

    fn begin_block(&mut self) {
        if !self.transitioning && self.shared.mailbox.consume(&mut self.consumer) {
            let next = 1 - self.active;
            self.banks[next].configure(&self.shared.mailbox.slots[self.consumer]);
            self.transition_position = 0;
            self.transitioning = true;
        }
        let snapped = swap_zero(&self.shared.snapped_level);
        if snapped > 0.0 {
            self.settle_level(snapped);
        }
        let cap = swap_zero(&self.shared.settled_ceiling);
        if cap > 0.0 {
            let effective = cpp_min(cap, load_f64(&self.shared.preamp_published));
            if effective < self.preamp || (effective == self.preamp && self.preamp_remaining > 0) {
                self.settle_level(effective);
            }
        }
        let target = load_f64(&self.shared.preamp_published);
        if target != self.preamp_target {
            if target < self.preamp
                && self.limiter.frame_number <= self.limiter.latency as u64
                && !self.start_level_seeded
            {
                self.settle_level(target);
                return;
            }
            self.preamp_target = target;
            self.preamp_rising = target > self.preamp;
            self.preamp_remaining = if self.preamp_rising {
                self.rise_frames
            } else {
                self.transition_frames
            };
            self.preamp_step = if self.preamp_rising {
                (target / self.preamp).powf(1.0 / self.preamp_remaining as f64)
            } else {
                (target - self.preamp) / self.preamp_remaining as f64
            };
        }
    }

    /// One frame in place (`frame`). `samples.len() == channels`.
    #[inline(always)]
    fn frame(&mut self, samples: &mut [f32]) {
        // Idle bypass: no tone, unity level, no fade, limiter at rest, and samples the slow path
        // would pass through unchanged. Same output and state as the full path, a fraction of
        // the work.
        if self.idle_fast_path
            && self.fade_position >= self.fade_frames
            && self.preamp == 1.0
            && self.preamp_remaining == 0
            && self.tone_bypass()
            && self.limiter.idle()
            && samples.iter().all(|x| {
                let a = x.abs();
                a <= 1.0 && (a >= f32::MIN_POSITIVE || a == 0.0)
            })
        {
            self.limiter.pass_idle(samples);
            if 1.0 > self.peak_level {
                self.peak_level = 1.0;
            }
            return;
        }
        let fade = if self.fade_position < self.fade_frames {
            self.fade_position += 1;
            let s = (std::f64::consts::FRAC_PI_2 * self.fade_position as f64
                / self.fade_frames as f64)
                .sin();
            s * s
        } else {
            1.0
        };
        if fade < 1.0 {
            for s in samples.iter_mut() {
                *s = narrow(widen(*s) * fade);
            }
        }
        let mix = if self.transitioning {
            (self.transition_position + 1) as f64 / self.transition_frames as f64
        } else {
            0.0
        };
        let active = self.active;
        for (c, s) in samples.iter_mut().enumerate() {
            let input = if s.is_finite() { widen(*s) } else { 0.0 };
            let old = self.banks[active].sample(input, c);
            *s = narrow(if self.transitioning {
                // Every operation as under the C++'s flush-to-zero (decay tails can be tiny).
                let new = self.banks[1 - active].sample(input, c);
                flush64(old + flush64(mix * flush64(new - old)))
            } else {
                old
            });
        }
        if self.transitioning {
            self.transition_position += 1;
            if self.transition_position >= self.transition_frames {
                self.active = 1 - self.active;
                self.transitioning = false;
            }
        }
        let ceiling = if self.tone_bypass() {
            1.0
        } else {
            LIMITER_CEILING as f64
        };
        self.limiter.process(samples, ceiling);
        if self.preamp_remaining > 0 && self.limiter.frame_number > self.limiter.latency as u64 {
            self.preamp_remaining -= 1;
            self.preamp = if self.preamp_remaining == 0 {
                self.preamp_target
            } else if self.preamp_rising {
                self.preamp * self.preamp_step
            } else {
                self.preamp + self.preamp_step
            };
        }
        let level = self.preamp;
        if level > self.peak_level {
            self.peak_level = level;
        }
        if level != 1.0 {
            for s in samples.iter_mut() {
                *s = narrow(widen(*s) * level);
            }
        }
    }

    /// `lj_eq_reset`: starts an unrelated stream (rendering stopped).
    pub fn reset(&mut self) {
        self.shared.mailbox.consume(&mut self.consumer);
        self.banks[0].configure(&self.shared.mailbox.slots[self.consumer]);
        self.active = 0;
        self.transitioning = false;
        self.transition_position = 0;
        let snapped = swap_zero(&self.shared.snapped_level);
        if snapped > 0.0 {
            self.settle_level(snapped);
            self.start_level_seeded = false;
        }
        let cap = swap_zero(&self.shared.settled_ceiling);
        if cap > 0.0 && (cap < self.preamp || (cap == self.preamp && self.preamp_remaining > 0)) {
            self.settle_level(cap);
            self.start_level_seeded = false;
        }
        let published = load_f64(&self.shared.preamp_published);
        let remaining =
            if self.preamp_rising && self.preamp_remaining > 0 && published == self.preamp_target {
                self.preamp_remaining
            } else {
                self.rise_frames
            };
        self.preamp_step = 0.0;
        self.preamp_remaining = 0;
        self.preamp_rising = false;
        self.start_level_seeded = false;
        if published > self.preamp && self.preamp > 0.0 {
            self.preamp_target = published;
            self.preamp_rising = true;
            self.preamp_remaining = remaining;
            self.preamp_step = (published / self.preamp).powf(1.0 / remaining as f64);
        } else {
            self.preamp = published;
            self.preamp_target = published;
        }
        self.limiter.reset();
        self.priming = self.limiter.latency;
        self.pending = 0;
        self.fade_position = self.fade_frames;
        self.dither_state = INITIAL_DITHER_SEED;
        self.draining = false;
        self.peak_level = 0.0;
        self.shared
            .meter_gain
            .store(1f32.to_bits(), Ordering::SeqCst);
        self.shared.last_render.store(0, Ordering::SeqCst);
    }

    /// `lj_eq_fade_in`: the next input frames rise from silence over 5 ms.
    pub fn fade_in(&mut self) {
        self.fade_position = 0;
    }

    /// `lj_eq_latency_frames`: the fixed delay (rate / 200, at least 1), bypass included.
    pub fn latency_frames(&self) -> usize {
        self.limiter.latency
    }

    /// `lj_eq_current_level`: the linear pre-amp gain in force now.
    pub fn current_level(&self) -> f64 {
        let snapped = load_f64(&self.shared.snapped_level);
        let base = if snapped > 0.0 { snapped } else { self.preamp };
        let cap = load_f64(&self.shared.settled_ceiling);
        if cap > 0.0 && cap < base {
            cap
        } else {
            base
        }
    }

    /// `lj_eq_rising_level`: the gain now when a rise is under way, else 0.
    pub fn rising_level(&self) -> f64 {
        if load_f64(&self.shared.snapped_level) > 0.0 {
            return 0.0;
        }
        if !(self.preamp_rising && self.preamp_remaining > 0) {
            return 0.0;
        }
        let cap = load_f64(&self.shared.settled_ceiling);
        if cap > 0.0 && cap <= self.preamp {
            0.0
        } else {
            self.preamp
        }
    }

    /// `lj_eq_pending_raise_level`: the gain now when a louder level waits unrendered, else 0.
    pub fn pending_raise_level(&self) -> f64 {
        if self.rising_level() > 0.0 {
            return 0.0;
        }
        let base = self.current_level();
        if load_f64(&self.shared.preamp_published) > base {
            base
        } else {
            0.0
        }
    }

    /// `lj_eq_take_peak_level`: loudest gain applied to a frame since the last call, 0 if none.
    pub fn take_peak_level(&mut self) -> f64 {
        std::mem::replace(&mut self.peak_level, 0.0)
    }

    /// `lj_eq_level_ahead`: the loudest gain any of the next `frames` frames can carry.
    pub fn level_ahead(&self, frames: i32) -> f64 {
        let snapped = load_f64(&self.shared.snapped_level);
        let target = load_f64(&self.shared.preamp_published);
        let mut base = if snapped > 0.0 { snapped } else { self.preamp };
        let mut ramping = snapped <= 0.0 && self.preamp_remaining > 0;
        let cap = load_f64(&self.shared.settled_ceiling);
        if cap > 0.0 && cpp_min(cap, target) < base {
            base = cpp_min(cap, target);
            ramping = false;
        }
        if target <= base {
            let fresh = self.limiter.frame_number <= self.limiter.latency as u64
                && !self.start_level_seeded;
            return if target < base && target != self.preamp_target && fresh {
                target
            } else {
                base
            };
        }
        if frames <= 0 || base.is_nan() || base <= 0.0 {
            return base;
        }
        if ramping && self.preamp_rising && target == self.preamp_target {
            return if frames >= self.preamp_remaining {
                target
            } else {
                cpp_min(target, base * self.preamp_step.powf(frames as f64))
            };
        }
        if frames >= self.rise_frames {
            target
        } else {
            cpp_min(
                target,
                base * (target / base).powf(frames as f64 / self.rise_frames as f64),
            )
        }
    }

    /// `lj_eq_start_level`: the level a new core starts from (ignored outside (0, 1]).
    pub fn start_level(&mut self, level: f64) {
        if level.is_nan() || level <= 0.0 || level > 1.0 {
            return;
        }
        self.shared.snapped_level.store(0, Ordering::Relaxed);
        self.shared.settled_ceiling.store(0, Ordering::Relaxed);
        self.preamp = level;
        self.preamp_target = level;
        self.preamp_step = 0.0;
        self.preamp_remaining = 0;
        self.preamp_rising = false;
        self.start_level_seeded = true;
    }

    /// `lj_eq_process_f32`: interleaved float in place, with the fixed delay. Processes
    /// `len / channels` whole frames (a trailing partial frame is left untouched).
    pub fn process_f32(&mut self, interleaved: &mut [f32]) {
        let ch = self.channels;
        if interleaved.len() < ch {
            return;
        }
        self.begin_block();
        let mut minimum = 1.0f64;
        for frame in interleaved.chunks_exact_mut(ch) {
            self.frame(frame);
            minimum = cpp_min(minimum, self.limiter.current_gain);
        }
        self.shared.report(minimum);
    }

    /// `lj_eq_process_planar`: one slice per channel, in place. Needs at least `channels`
    /// slices; processes as many frames as the shortest of the first `channels` holds.
    pub fn process_planar(&mut self, planes: &mut [&mut [f32]]) {
        let ch = self.channels;
        if planes.len() < ch {
            return;
        }
        let frames = planes[..ch].iter().map(|p| p.len()).min().unwrap_or(0);
        if frames == 0 {
            return;
        }
        self.begin_block();
        let mut frame = [0.0f32; MAX_CHANNELS];
        let mut minimum = 1.0f64;
        for i in 0..frames {
            for c in 0..ch {
                frame[c] = planes[c][i];
            }
            self.frame(&mut frame[..ch]);
            minimum = cpp_min(minimum, self.limiter.current_gain);
            for c in 0..ch {
                planes[c][i] = frame[c];
            }
        }
        self.shared.report(minimum);
    }

    /// `lj_eq_render_s16`: PCM16 in, PCM16 out (dithered unless the stream is unity bypass).
    /// Trims the priming delay; returns the frames written. `output` must hold as many samples
    /// as `input`, else nothing is processed and 0 is returned.
    pub fn render_s16(&mut self, input: &[i16], output: &mut [i16]) -> usize {
        self.render_s16_with(input, output.len(), |eq, frame, written| {
            let dither = !eq.unity_bypass();
            for (c, s) in frame.iter().enumerate() {
                output[written * eq.channels + c] = quantize(*s, dither, &mut eq.dither_state);
            }
        })
    }

    /// `lj_eq_render_s16_to_f32`: PCM16 in, float out. Same contract as [`render_s16`].
    ///
    /// [`render_s16`]: Equalizer::render_s16
    pub fn render_s16_to_f32(&mut self, input: &[i16], output: &mut [f32]) -> usize {
        self.render_s16_with(input, output.len(), |eq, frame, written| {
            output[written * eq.channels..(written + 1) * eq.channels].copy_from_slice(frame);
        })
    }

    fn render_s16_with(
        &mut self,
        input: &[i16],
        capacity: usize,
        mut emit: impl FnMut(&mut Self, &[f32], usize),
    ) -> usize {
        let ch = self.channels;
        let count = input.len() / ch;
        if count == 0 || capacity < count * ch {
            return 0;
        }
        self.begin_block();
        let mut frame = [0.0f32; MAX_CHANNELS];
        let mut minimum = 1.0f64;
        let mut written = 0;
        self.draining = false;
        for samples in input.chunks_exact(ch) {
            for (f, s) in frame.iter_mut().zip(samples) {
                *f = *s as f32 / 32768.0;
            }
            self.frame(&mut frame[..ch]);
            minimum = cpp_min(minimum, self.limiter.current_gain);
            self.pending += 1;
            if self.priming > 0 {
                self.priming -= 1;
            } else {
                emit(self, &frame[..ch], written);
                written += 1;
                self.pending -= 1;
            }
        }
        self.shared.report(minimum);
        written
    }

    /// `lj_eq_pending_frames`: input frames still inside the delay line.
    pub fn pending_frames(&self) -> usize {
        self.pending
    }

    /// `lj_eq_drain_s16`: pushes the pending frames out (up to `output.len() / channels`), then
    /// puts the stream back as its last input frame left it.
    pub fn drain_s16(&mut self, output: &mut [i16]) -> usize {
        self.drain_with(output.len(), |eq, frame, written| {
            let dither = !eq.unity_bypass();
            for (c, s) in frame.iter().enumerate() {
                output[written * eq.channels + c] = quantize(*s, dither, &mut eq.dither_state);
            }
        })
    }

    /// `lj_eq_drain_f32`: as [`drain_s16`], float out.
    ///
    /// [`drain_s16`]: Equalizer::drain_s16
    pub fn drain_f32(&mut self, output: &mut [f32]) -> usize {
        self.drain_with(output.len(), |eq, frame, written| {
            output[written * eq.channels..(written + 1) * eq.channels].copy_from_slice(frame);
        })
    }

    fn drain_with(
        &mut self,
        output_len: usize,
        mut emit: impl FnMut(&mut Self, &[f32], usize),
    ) -> usize {
        let ch = self.channels;
        let capacity = output_len / ch;
        if capacity == 0 {
            return 0;
        }
        let mut frame = [0.0f32; MAX_CHANNELS];
        let mut minimum = 1.0f64;
        let mut written = 0;
        if self.pending > 0 && !self.draining {
            self.keep();
        }
        while self.pending > 0 && written < capacity {
            frame[..ch].fill(0.0);
            self.frame(&mut frame[..ch]);
            minimum = cpp_min(minimum, self.limiter.current_gain);
            if self.priming > 0 {
                self.priming -= 1;
            } else {
                emit(self, &frame[..ch], written);
                written += 1;
                self.pending -= 1;
            }
        }
        if self.draining && self.pending == 0 {
            self.resume();
        }
        if written > 0 {
            self.shared.report(minimum);
        }
        written
    }
}

/// `lj_eq_frequency_response`: the tone curve in dB at each frequency (Hz) into `out_db`, for
/// the UI; returns the static headroom in dB. Writes `min(frequencies, out_db)` points.
pub fn frequency_response(
    sample_rate: i32,
    enabled: bool,
    levels: &[i32; BANDS],
    bass: i32,
    frequencies: &[f32],
    out_db: &mut [f32],
) -> f32 {
    if sample_rate <= 0 {
        return 0.0;
    }
    let config = Config::new(sample_rate, enabled, levels, bass);
    for (out, f) in out_db.iter_mut().zip(frequencies) {
        *out = config.response(*f as f64, sample_rate) as f32;
    }
    config.headroom as f32
}
