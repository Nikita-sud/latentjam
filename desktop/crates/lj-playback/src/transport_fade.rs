// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `TransportFade.kt`: the short fades of pause, resume, and the listener's manual changes
//! (Next, a queue pick, a seek), and the queue of manual changes that run in a fade's silence.
//!
//! The phone's `ManualChangeFades` waits for the silence with a coroutine; here it is synchronous
//! with explicit time: the caller passes `now_ms` and calls [`ManualChangeFades::tick`] (at
//! [`ManualChangeFades::wake_at_ms`] or on every gain-loop pass).

use std::f64::consts::PI;

use crate::kt::coerce_in_f32;

/// How long the sound takes to leave when the listener pauses.
pub const TRANSPORT_FADE_OUT_MS: i64 = 160;

/// How long the sound takes to arrive when the listener resumes.
pub const TRANSPORT_FADE_IN_MS: i64 = 220;

/// Gain for a transport fade: 1 → 0 over `duration_ms` on the way out, 0 → 1 on the way in.
///
/// Equal-power curves rather than straight lines: a linear ramp sounds like a dip in the middle,
/// where the ear hears the level fall faster than the number. Past the end, and for a duration of
/// zero, the terminal value. Pure and allocation-free.
pub fn transport_fade_factor(elapsed_ms: i64, duration_ms: i64, fading_out: bool) -> f32 {
    let terminal = if fading_out { 0.0 } else { 1.0 };
    if duration_ms <= 0 || elapsed_ms >= duration_ms {
        return terminal;
    }
    let progress = (elapsed_ms.max(0) as f64 / duration_ms as f64).clamp(0.0, 1.0);
    let angle = progress * PI / 2.0;
    let curve = if fading_out { angle.cos() } else { angle.sin() };
    coerce_in_f32(curve as f32, 0.0, 1.0)
}

/// A change the listener makes by hand while the music plays: the sound leaves over
/// [`ManualChange::out_ms`], the change happens in the silence, and the sound arrives over
/// [`ManualChange::in_ms`]. Shorter than the pause fade: the listener is waiting for the next
/// sound, not for silence.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ManualChange {
    /// Next, Previous to another row, a queue row picked, a swipe on the cover.
    Track,
    /// A seek-bar tap or release, Previous restarting the track, a jump to a resume point.
    Seek,
}

impl ManualChange {
    pub const fn out_ms(self) -> i64 {
        match self {
            ManualChange::Track => 150,
            ManualChange::Seek => 60,
        }
    }

    pub const fn in_ms(self) -> i64 {
        match self {
            ManualChange::Track => 150,
            ManualChange::Seek => 100,
        }
    }
}

/// The gain envelope shared by the player's pause, resume and manual changes, owned by one thread.
/// The pause intent outlives its envelope: reaching silence must not turn a second tap into another
/// pause or restore full gain before the backend actually stops. A [`ManualChange`] holds its
/// silence ([`TransportFadeState::change_pending`]) until [`TransportFadeState::end_change`],
/// whatever the backend does in between.
#[derive(Clone, Debug, PartialEq)]
pub struct TransportFadeState {
    active: bool,
    pause_pending: bool,
    change_pending: bool,
    duration_ms: i64,
    gain: f32,
    from: f32,
    fading_out: bool,
    waiting_for_playback: bool,
    started_at_ms: i64,
}

impl Default for TransportFadeState {
    fn default() -> Self {
        TransportFadeState::new()
    }
}

impl TransportFadeState {
    pub fn new() -> TransportFadeState {
        TransportFadeState {
            active: false,
            pause_pending: false,
            change_pending: false,
            duration_ms: TRANSPORT_FADE_OUT_MS,
            gain: 1.0,
            from: 1.0,
            fading_out: false,
            waiting_for_playback: false,
            started_at_ms: 0,
        }
    }

    pub fn active(&self) -> bool {
        self.active
    }

    pub fn pause_pending(&self) -> bool {
        self.pause_pending
    }

    pub fn change_pending(&self) -> bool {
        self.change_pending
    }

    pub fn begin_pause(&mut self, now_ms: i64) {
        self.from = self.gain_at(now_ms);
        self.duration_ms = TRANSPORT_FADE_OUT_MS;
        self.change_pending = false;
        self.fading_out = true;
        self.waiting_for_playback = false;
        self.started_at_ms = now_ms;
        self.active = true;
        self.pause_pending = true;
    }

    /// Kotlin's default `start_immediately` is `true`.
    pub fn begin_resume(&mut self, now_ms: i64, start_immediately: bool) {
        self.from = if self.active || self.pause_pending || self.change_pending {
            self.gain_at(now_ms)
        } else {
            0.0
        };
        self.duration_ms = TRANSPORT_FADE_IN_MS;
        self.change_pending = false;
        self.gain = self.from;
        self.fading_out = false;
        self.waiting_for_playback = !start_immediately;
        self.started_at_ms = now_ms;
        self.active = true;
        self.pause_pending = false;
    }

    /// The sound leaves over `out_ms` from the gain it has, then stays silent until
    /// [`TransportFadeState::end_change`].
    pub fn begin_change(&mut self, now_ms: i64, out_ms: i64) {
        self.from = self.gain_at(now_ms);
        self.duration_ms = out_ms;
        self.fading_out = true;
        self.waiting_for_playback = false;
        self.started_at_ms = now_ms;
        self.active = true;
        self.change_pending = true;
    }

    /// Play again while a change waits for its silence: the change goes on, and the sound comes
    /// back with it.
    pub fn forget_pause(&mut self) {
        self.pause_pending = false;
    }

    /// The change is made: the sound arrives from silence over `in_ms`, once playback runs.
    /// Kotlin's default `start_immediately` is `true`.
    pub fn end_change(&mut self, now_ms: i64, in_ms: i64, start_immediately: bool) {
        self.from = 0.0;
        self.gain = 0.0;
        self.duration_ms = in_ms;
        self.fading_out = false;
        self.waiting_for_playback = !start_immediately;
        self.started_at_ms = now_ms;
        self.active = true;
        self.change_pending = false;
    }

    /// Decoding or focus acquisition can take longer than the whole ramp; hold silence until then.
    pub fn on_playback_started(&mut self, now_ms: i64) {
        if !self.waiting_for_playback {
            return;
        }
        self.waiting_for_playback = false;
        self.started_at_ms = now_ms;
    }

    /// The gain at `now_ms`; it also moves the envelope on (and ends it once its time is up).
    /// Allocation-free.
    pub fn gain_at(&mut self, now_ms: i64) -> f32 {
        if !self.active || self.waiting_for_playback {
            return self.gain;
        }
        let elapsed = now_ms.wrapping_sub(self.started_at_ms).max(0);
        let duration = self.duration_ms;
        let curve = transport_fade_factor(elapsed, duration, self.fading_out);
        self.gain = if self.fading_out {
            self.from * curve
        } else {
            self.from + (1.0 - self.from) * curve
        };
        if elapsed >= duration {
            self.active = false;
        }
        self.gain
    }

    /// Called after a real pause or stop, or before an explicit replacement starts.
    pub fn reset(&mut self) {
        self.active = false;
        self.pause_pending = false;
        self.change_pending = false;
        self.waiting_for_playback = false;
        self.gain = 1.0;
    }
}

/// What [`ManualChangeFades`] asks of the player.
pub trait ManualChangeHost {
    /// The music is sounding and no pause is on its way.
    fn playing(&self) -> bool;

    /// Whether the output already sounds after the changes ran (the arrival waits for playback
    /// otherwise). Defaults to [`ManualChangeHost::playing`], as in Kotlin.
    fn sounding(&self) -> bool {
        self.playing()
    }

    /// The envelope moved, so the platform should ride it (its gain loop).
    fn on_gain(&mut self);
}

/// A manual change waiting for its silence: it runs on the host when the silence comes.
pub type ManualAction<H> = Box<dyn FnOnce(&mut H)>;

/// Runs the listener's manual changes in the silence of a short fade ([`ManualChange`]). While the
/// music plays, a change waits for the sound to leave; changes that arrive meanwhile join it and
/// all run, in order, at the moment of silence (two quick Nexts still skip two tracks), followed by
/// one fade-in. Otherwise a change runs at once. Another command (a pause, a new queue) calls
/// [`ManualChangeFades::flush`] first, so what was asked before it happens before it.
///
/// Synchronous: where the phone's coroutine waited `out_ms`, this keeps the moment of silence
/// ([`ManualChangeFades::wake_at_ms`]) and runs what waits when [`ManualChangeFades::tick`] is
/// called at or after it. The arrival starts at the `now_ms` of that call.
pub struct ManualChangeFades<H> {
    queued: Vec<ManualAction<H>>,
    in_ms: i64,
    wake_at_ms: Option<i64>,
}

impl<H> Default for ManualChangeFades<H> {
    fn default() -> Self {
        ManualChangeFades {
            queued: Vec::new(),
            in_ms: 0,
            wake_at_ms: None,
        }
    }
}

impl<H: ManualChangeHost> ManualChangeFades<H> {
    pub fn new() -> ManualChangeFades<H> {
        ManualChangeFades::default()
    }

    /// A change is waiting for its silence.
    pub fn pending(&self) -> bool {
        self.wake_at_ms.is_some()
    }

    /// When the waiting changes run: the moment the sound has left. `None` when nothing waits.
    pub fn wake_at_ms(&self) -> Option<i64> {
        self.wake_at_ms
    }

    /// Asks for a change: at once when nothing waits and the music is not playing, else in the
    /// silence of a fade that starts now (or of the one already under way).
    pub fn run(
        &mut self,
        fade: &mut TransportFadeState,
        host: &mut H,
        now_ms: i64,
        change: ManualChange,
        action: impl FnOnce(&mut H) + 'static,
    ) {
        if !self.pending() && !host.playing() {
            action(host);
            return;
        }
        self.queued.push(Box::new(action));
        self.in_ms = self.in_ms.max(change.in_ms());
        if self.pending() {
            return;
        }
        fade.begin_change(now_ms, change.out_ms());
        host.on_gain();
        self.wake_at_ms = Some(now_ms.wrapping_add(change.out_ms()));
    }

    /// The timer: once the silence is reached, what waits runs and the sound comes back.
    pub fn tick(&mut self, fade: &mut TransportFadeState, host: &mut H, now_ms: i64) {
        match self.wake_at_ms {
            Some(at) if now_ms >= at => {
                self.wake_at_ms = None;
                self.drain(fade, host, now_ms, true);
            }
            _ => {}
        }
    }

    /// What is waiting runs now, without its fade-in: another command takes over the sound.
    pub fn flush(&mut self, fade: &mut TransportFadeState, host: &mut H, now_ms: i64) {
        if self.wake_at_ms.take().is_none() {
            return;
        }
        self.drain(fade, host, now_ms, false);
    }

    /// What is waiting runs now and the sound comes back over its fade-in: a command that does not
    /// take the sound over itself (a seek, a plain command) must not leave the change's silence.
    pub fn settle(&mut self, fade: &mut TransportFadeState, host: &mut H, now_ms: i64) {
        if self.wake_at_ms.take().is_none() {
            return;
        }
        self.drain(fade, host, now_ms, true);
    }

    fn drain(&mut self, fade: &mut TransportFadeState, host: &mut H, now_ms: i64, fade_in: bool) {
        for action in std::mem::take(&mut self.queued) {
            action(host);
        }
        let arrive_ms = self.in_ms;
        self.in_ms = 0;
        if fade_in && fade.change_pending() {
            fade.end_change(now_ms, arrive_ms, host.sounding());
            host.on_gain();
        }
    }
}

#[cfg(test)]
mod tests;
