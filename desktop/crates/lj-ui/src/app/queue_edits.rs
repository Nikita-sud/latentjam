// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The listener's moves and removals in the queue, shown at once. The player answers a little
//! later, one report per edit: until then its reports show the queue before the edits still on
//! their way, and these are laid over them, so a key pressed again acts on the row it is seen on.

use std::sync::Arc;

use lj_playback::queue_transitions::row_after_removing_current;
use lj_player::{PlayerState, RepeatMode, TrackDescriptor};

#[derive(Clone, Copy, Debug)]
pub enum QueueEdit {
    Move { from: usize, to: usize },
    Remove(usize),
}

impl QueueEdit {
    /// The queue of `ps` and its playing row after this edit, as the player makes it.
    fn apply(self, ps: &mut PlayerState) {
        let mut queue = ps.queue.to_vec();
        let playing = ps.queue_index;
        match self {
            QueueEdit::Move { from, to } => {
                if from >= queue.len() || to >= queue.len() {
                    return;
                }
                let track = queue.remove(from);
                queue.insert(to, track);
                let (from, to) = (from as i32, to as i32);
                if playing == from {
                    ps.queue_index = to;
                } else if from < playing && to >= playing {
                    ps.queue_index -= 1;
                } else if from > playing && to <= playing {
                    ps.queue_index += 1;
                }
            }
            QueueEdit::Remove(row) => {
                if row >= queue.len() {
                    return;
                }
                queue.remove(row);
                let (row, left) = (row as i32, queue.len() as i32);
                if left == 0 {
                    ps.queue_index = -1;
                } else if row < playing {
                    ps.queue_index -= 1;
                } else if row == playing {
                    let all = ps.repeat == RepeatMode::All;
                    ps.queue_index = row_after_removing_current(left, row, all).index;
                }
            }
        }
        ps.queue = Arc::from(queue);
    }
}

/// The edits sent to the player that its reports do not show yet.
#[derive(Default)]
pub struct QueueEdits {
    /// The player's queue without them, its version, and the starts counted then.
    base: Arc<[TrackDescriptor]>,
    version: u64,
    starts: u64,
    /// Each edit, and the queue after it.
    sent: Vec<(QueueEdit, Arc<[TrackDescriptor]>)>,
}

impl QueueEdits {
    /// `edit`, just sent to the player, shown in `ps`.
    pub fn make(&mut self, edit: QueueEdit, ps: &mut PlayerState) {
        if self.sent.is_empty() {
            self.of(ps);
        }
        edit.apply(ps);
        self.sent.push((edit, ps.queue.clone()));
    }

    fn of(&mut self, report: &PlayerState) {
        self.base = report.queue.clone();
        self.version = report.queue_version;
        self.starts = report.user_starts;
    }

    /// Lays the edits `report` does not show yet over it. A queue that is none of those they
    /// went through (another one was started, a song left it) is shown as the player has it.
    pub fn lay_over(&mut self, report: &mut PlayerState) {
        if self.sent.is_empty() {
            return;
        }
        // Each edit moves the version on by one at least; SMART may have added rows at the end.
        let most = report.queue_version.saturating_sub(self.version);
        let most = usize::try_from(most).map_or(self.sent.len(), |n| n.min(self.sent.len()));
        let begins = |with: &[TrackDescriptor]| {
            report.queue.len() >= with.len()
                && (with.iter().zip(report.queue.iter())).all(|(a, b)| a.id == b.id)
        };
        let after = |n: usize| n.checked_sub(1).map_or(&self.base, |i| &self.sent[i].1);
        let shown = (0..=most).rev().find(|&n| begins(after(n)));
        let shown = shown.filter(|_| report.user_starts == self.starts);
        self.sent.drain(..shown.unwrap_or(self.sent.len()));
        if self.sent.is_empty() {
            *self = QueueEdits::default();
            return;
        }
        self.of(report);
        for (edit, after) in &mut self.sent {
            edit.apply(report);
            *after = report.queue.clone();
        }
    }
}
