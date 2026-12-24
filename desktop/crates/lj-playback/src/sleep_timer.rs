// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The sleep timer (port of `SleepTimer.kt`).
//!
//! The Kotlin runs each timer as a coroutine that waits on the player's `StateFlow` and on
//! `delay`. Here the controller is synchronous: the host hands it every new player state
//! ([`SleepTimerController::on_state`]) and the time ([`SleepTimerController::tick`]), and the
//! controller talks back through [`SleepTimerHost`]. A started timer takes its first step at once,
//! where the Kotlin coroutine takes it at its next dispatch; the countdown re-evaluates only at its
//! wake times ([`SleepTimerController::next_wake_ms`]), as `delay` resumes it. The queue is lent
//! beside the state (whose own `queue` is not read): it may hold the whole library, and the state
//! is handed over many times a second.

use crate::model::{NowPlaying, PlaybackStart, RepeatMode, StartCause, TrackDescriptor, TrackId};

/// User-visible sleep-timer state. The countdown is intentionally minute-granular.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SleepTimerState {
    #[default]
    Off,
    Countdown {
        remaining_minutes: i32,
    },
    EndOfTrack,
}

/// What the timer asks of the player.
pub trait SleepTimerHost {
    /// Pauses playback. Never starts it, so expiry cannot start an already-paused queue.
    fn pause(&mut self);

    /// Tells playback that the current track is the last: a smooth transition would otherwise
    /// start the next track under this one's end, and the pause would land seconds into it.
    fn set_finishing_current_track(&mut self, finishing: bool);
}

const MILLIS_PER_MINUTE: i64 = 60_000;
const COUNTDOWN_REFRESH_MS: i64 = 15_000;
const END_TOLERANCE_MS: i64 = 1_500;
const NO_HOLD: i64 = 0;

/// The timer that is running, where Kotlin keeps its coroutine `Job`.
#[derive(Clone, Debug)]
enum Job {
    Countdown {
        deadline_ms: i64,
        wake_ms: i64,
    },
    /// Set on a row the player rests at the end of: waits, holding nothing, for the playhead to
    /// leave that row or go back in it.
    AwaitingLeave {
        generation: i64,
        rest_track: Option<TrackId>,
        rest_position_ms: i64,
    },
    /// Holds playback to its last track until the row ends.
    AwaitingEnd {
        generation: i64,
        track_id: TrackId,
        row_ordinal: usize,
        has_played: bool,
        previous_position_ms: i64,
        previous_duration_ms: i64,
        previous_start: Option<PlaybackStart>,
    },
}

/// App-lifetime, local sleep timer. It owns no player and only calls [`SleepTimerHost::pause`].
/// Replacing or cancelling a timer is immediate and idempotent.
#[derive(Debug)]
pub struct SleepTimerController<H: SleepTimerHost> {
    host: H,
    state: SleepTimerState,
    job: Option<Job>,
    /// End-of-track timers in the order they were set.
    hold_generations: i64,
    /// Which timer holds playback to its last track, and the newest that ever did.
    held_by: i64,
    newest_hold: i64,
}

impl<H: SleepTimerHost> SleepTimerController<H> {
    pub fn new(host: H) -> SleepTimerController<H> {
        SleepTimerController {
            host,
            state: SleepTimerState::Off,
            job: None,
            hold_generations: 0,
            held_by: NO_HOLD,
            newest_hold: NO_HOLD,
        }
    }

    pub fn host(&self) -> &H {
        &self.host
    }

    pub fn host_mut(&mut self) -> &mut H {
        &mut self.host
    }

    pub fn state(&self) -> SleepTimerState {
        self.state
    }

    /// Whether playback is held to its current track, for a player made anew to be told.
    pub fn holding(&self) -> bool {
        self.held_by != NO_HOLD
    }

    /// When the countdown next wants [`tick`](Self::tick); `None` when no countdown runs.
    pub fn next_wake_ms(&self) -> Option<i64> {
        match self.job {
            Some(Job::Countdown { wake_ms, .. }) => Some(wake_ms),
            _ => None,
        }
    }

    /// Stops playback after `minutes` of wall-clock time from `now_ms`. Non-positive values cancel
    /// the timer.
    pub fn start_countdown(&mut self, minutes: i32, now_ms: i64) {
        if minutes <= 0 {
            self.cancel();
            return;
        }
        self.cancel_job();
        let deadline_ms = now_ms.wrapping_add((minutes as i64).wrapping_mul(MILLIS_PER_MINUTE));
        self.job = Some(Job::Countdown {
            deadline_ms,
            wake_ms: now_ms,
        });
        self.countdown_step(now_ms);
    }

    /// The clock reached `now_ms`. The countdown re-evaluates only once its wake time has come.
    pub fn tick(&mut self, now_ms: i64) {
        if let Some(Job::Countdown { wake_ms, .. }) = self.job {
            if now_ms >= wake_ms {
                self.countdown_step(now_ms);
            }
        }
    }

    fn countdown_step(&mut self, now_ms: i64) {
        let Some(Job::Countdown { deadline_ms, .. }) = self.job else {
            return;
        };
        let remaining_ms = deadline_ms.wrapping_sub(now_ms);
        if remaining_ms > 0 {
            self.state = SleepTimerState::Countdown {
                remaining_minutes: (remaining_ms.wrapping_add(MILLIS_PER_MINUTE - 1)
                    / MILLIS_PER_MINUTE) as i32,
            };
            self.job = Some(Job::Countdown {
                deadline_ms,
                wake_ms: now_ms.wrapping_add(remaining_ms.min(COUNTDOWN_REFRESH_MS)),
            });
            return;
        }
        self.job = None;
        self.host.pause();
        self.state = SleepTimerState::Off;
    }

    /// Stops when the currently selected queue entry, in `current` (the player's state now) and
    /// `queue`, finishes or is skipped. Does nothing, and keeps any running timer, when nothing plays.
    ///
    /// The timer follows the queue *row*, not its position: removing or moving a row above the
    /// playhead, or changing the shuffle order, leaves the listener on the same entry. Only when
    /// the queue holds the same track twice does the id stop being the row's identity, and then
    /// how many of the track's rows come before the playhead is the identity left. That ambiguity
    /// is read from every state: Play next on the playing track queues it again after the timer was
    /// set, and the playhead moving on to that copy is still the end of this row.
    ///
    /// Moving the playhead inside the row (a seek back, Previous restarting the track, tapping the
    /// row again) is not an end of it; only a repeat-one wrap means the track was played out.
    ///
    /// While armed, playback is told the track is the last
    /// ([`SleepTimerHost::set_finishing_current_track`]).
    pub fn start_at_end_of_track(&mut self, current: &NowPlaying, queue: &[TrackDescriptor]) {
        if current.track.is_none() {
            return;
        }
        self.hold_generations = self.hold_generations.wrapping_add(1);
        let generation = self.hold_generations;
        self.cancel_job();
        self.state = SleepTimerState::EndOfTrack;
        // Set while the player rests at the end of a row it already played out: that row has no
        // end left to wait for. Held to it, Play could not leave it, and the move to the next track
        // would read as the listener skipping away. The track to finish is the one that plays
        // next: the timer waits, holding nothing, until the playhead has left that row or gone
        // back in it; not merely until the player stops saying it rests at the end, which Play
        // withdraws while the finished row is still current.
        let rests_at_end = !current.is_playing && is_at_end_of_row(current);
        if rests_at_end {
            self.job = Some(Job::AwaitingLeave {
                generation,
                rest_track: current.track.as_ref().map(|t| t.id.clone()),
                rest_position_ms: current.position_ms,
            });
            // StateFlow.first checks the current value at once.
            self.on_state(current, queue);
        } else {
            self.begin_awaiting_end(generation, current, queue);
        }
    }

    /// A new player state, and its queue. Kotlin's `StateFlow` skips a state equal to the last one; handing the
    /// same state twice is harmless here, as every check on a repeated state comes out the same.
    pub fn on_state(&mut self, snapshot: &NowPlaying, queue: &[TrackDescriptor]) {
        match self.job.take() {
            Some(Job::AwaitingLeave {
                generation,
                rest_track,
                rest_position_ms,
            }) => {
                let has_left = snapshot.track.as_ref().map(|t| &t.id) != rest_track.as_ref()
                    || snapshot.position_ms.wrapping_add(END_TOLERANCE_MS) < rest_position_ms;
                if has_left {
                    self.begin_awaiting_end(generation, snapshot, queue);
                } else {
                    self.job = Some(Job::AwaitingLeave {
                        generation,
                        rest_track,
                        rest_position_ms,
                    });
                }
            }
            Some(Job::AwaitingEnd {
                generation,
                track_id,
                mut row_ordinal,
                mut has_played,
                previous_position_ms,
                previous_duration_ms,
                previous_start,
            }) => {
                if snapshot.is_playing {
                    has_played = true;
                }
                // Only a duplicated id needs the row's place among the track's rows to tell them
                // apart. Everywhere else the id is the row's identity and its place is the first,
                // which is what a copy queued later is compared against.
                let ambiguous_row = queue.iter().filter(|t| t.id == track_id).nth(1).is_some();
                let ordinal = rows_of_track_before_playhead(queue, snapshot.queue_index, &track_id);
                let moved_away = snapshot.track.as_ref().map(|t| &t.id) != Some(&track_id)
                    || (ambiguous_row && ordinal != row_ordinal);
                if !ambiguous_row {
                    row_ordinal = ordinal;
                }
                // The position within reach of the known length, or the player's own word that it
                // stopped at the end of the row: held to its last track it stops there by itself,
                // also in a file whose length nobody knows or whose stated length is too long.
                let naturally_ended =
                    has_played && !snapshot.is_playing && is_at_end_of_row(snapshot);
                // Repeat-one can jump from the end back to zero without publishing a paused state
                // or changing the row. The previous sample keeps "end of track" one play. The same
                // jump is a manual seek back or a Previous restart in the last seconds, so the wrap
                // counts only when it is a repeat of the row (see `is_repeat_of_row`).
                let wrapped_to_start = snapshot.repeat_mode == RepeatMode::One
                    && snapshot.position_ms <= END_TOLERANCE_MS
                    && previous_duration_ms > 0
                    && previous_position_ms
                        >= previous_duration_ms.wrapping_sub(END_TOLERANCE_MS).max(0)
                    && snapshot.position_ms.wrapping_add(END_TOLERANCE_MS) < previous_position_ms;
                let repeated_from_end = has_played
                    && wrapped_to_start
                    && is_repeat_of_row(previous_start.as_ref(), snapshot.playback_start.as_ref());
                if moved_away || naturally_ended || repeated_from_end {
                    self.host.pause();
                    self.state = SleepTimerState::Off;
                    self.release(generation);
                } else {
                    self.job = Some(Job::AwaitingEnd {
                        generation,
                        track_id,
                        row_ordinal,
                        has_played,
                        previous_position_ms: snapshot.position_ms,
                        previous_duration_ms: snapshot.duration_ms,
                        previous_start: snapshot.playback_start.clone(),
                    });
                }
            }
            other => self.job = other,
        }
    }

    /// Cancels any timer.
    pub fn cancel(&mut self) {
        self.cancel_job();
        self.state = SleepTimerState::Off;
    }

    /// The end-of-track wait proper, from `initial`; checks `initial` at once, as `first` does.
    fn begin_awaiting_end(
        &mut self,
        generation: i64,
        initial: &NowPlaying,
        queue: &[TrackDescriptor],
    ) {
        let Some(track_id) = initial.track.as_ref().map(|t| t.id.clone()) else {
            self.state = SleepTimerState::Off;
            self.release(generation);
            return;
        };
        self.hold(generation);
        self.job = Some(Job::AwaitingEnd {
            generation,
            row_ordinal: rows_of_track_before_playhead(queue, initial.queue_index, &track_id),
            track_id,
            has_played: initial.is_playing,
            previous_position_ms: initial.position_ms,
            previous_duration_ms: initial.duration_ms,
            previous_start: initial.playback_start.clone(),
        });
        self.on_state(initial, queue);
    }

    /// Stops the running timer; an end-of-track timer lets go of its hold (Kotlin's `finally`).
    fn cancel_job(&mut self) {
        match self.job.take() {
            Some(Job::AwaitingLeave { generation, .. })
            | Some(Job::AwaitingEnd { generation, .. }) => self.release(generation),
            Some(Job::Countdown { .. }) | None => {}
        }
    }

    /// Holds playback to its last track for the end-of-track timer `generation`. A hold only ever
    /// moves forward to a newer timer, and only the timer holding it lets it go (in Kotlin a
    /// replaced timer's steps can land after its successor's).
    fn hold(&mut self, generation: i64) {
        if generation <= self.newest_hold {
            return;
        }
        self.newest_hold = generation;
        self.held_by = generation;
        self.host.set_finishing_current_track(true);
    }

    fn release(&mut self, generation: i64) {
        if self.held_by != generation {
            return;
        }
        self.held_by = NO_HOLD;
        self.host.set_finishing_current_track(false);
    }
}

/// The position within reach of the known length, or the player's own word that it stopped at the
/// end of the row. After a restart only the position is left to tell, and a file whose audio ends a
/// second short of its stated length rests there. A track paused by hand in its last second and a
/// half is taken for played out too; the timer then lets the next track finish, the lesser harm
/// beside a Play that is swallowed.
fn is_at_end_of_row(state: &NowPlaying) -> bool {
    state.paused_at_item_end
        || (state.duration_ms > 0
            && state.position_ms >= state.duration_ms.wrapping_sub(END_TOLERANCE_MS).max(0))
}

/// Whether `current` is the row playing out again rather than the same instance being moved.
///
/// Repeat-one begins a new playback instance booked as [`StartCause::Repeat`]; a seek back or a
/// Previous restart books nothing, and tapping the row again books [`StartCause::UserPick`]. An
/// instance that already repeated once keeps that cause, so the sequence has to have grown as
/// well. A state that publishes no start at all leaves the position wrap as the only signal.
fn is_repeat_of_row(previous: Option<&PlaybackStart>, current: Option<&PlaybackStart>) -> bool {
    match current {
        None => true,
        Some(current) if current.cause != Some(StartCause::Repeat) => false,
        Some(current) => Some(current.sequence) != previous.map(|p| p.sequence),
    }
}

/// How many rows of `track_id` come before the playhead, the row `index`: which of the track's rows
/// is playing.
fn rows_of_track_before_playhead(
    queue: &[TrackDescriptor],
    index: i32,
    track_id: &TrackId,
) -> usize {
    let end = (index as i64).clamp(0, queue.len() as i64) as usize;
    queue[..end].iter().filter(|t| t.id == *track_id).count()
}

#[cfg(test)]
mod tests;
