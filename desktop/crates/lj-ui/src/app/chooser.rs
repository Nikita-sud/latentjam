// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The system's dialogs for choosing a file or folder: every one the window opens goes through
//! [`ask`], so that a Linux system with no program to show them says so, whichever was asked for.

use std::future::Future;

use iced::Task;

use super::{App, Message};
use crate::strings as s;

/// Shows `dialog` (one of `lj_platform`'s choosers) and delivers its answer. `None` is an answer
/// like any other (the asker may wait for it); on Linux it is then looked at whether there was a
/// dialog to cancel at all ([`Message::NoFileChooser`]).
pub(super) fn ask<T: Send + 'static>(
    dialog: impl Future<Output = Option<T>> + Send + 'static,
    to: impl Fn(Option<T>) -> Message + Send + 'static,
) -> Task<Message> {
    let missing: Option<fn() -> bool> =
        cfg!(target_os = "linux").then_some(lj_platform::no_file_chooser);
    ask_and_check(dialog, to, missing)
}

/// [`ask`], with the look for a program that shows dialogs given: it may wait for the session bus,
/// so it has a thread of its own.
fn ask_and_check<T: Send + 'static>(
    dialog: impl Future<Output = Option<T>> + Send + 'static,
    to: impl Fn(Option<T>) -> Message + Send + 'static,
    missing: Option<fn() -> bool>,
) -> Task<Message> {
    Task::perform(dialog, |answer| answer).then(move |answer| {
        let missing = missing.filter(|_| answer.is_none());
        let answer = Task::done(to(answer));
        match missing {
            None => answer,
            Some(missing) => answer.chain(super::extra::run_blocking(missing, |none| {
                if none {
                    Message::NoFileChooser
                } else {
                    Message::Nothing
                }
            })),
        }
    })
}

impl App {
    /// Nothing on this system shows a file dialog: said where the listener looks, which is the
    /// tag editor when the cover was asked for there (a snackbar would lie under it).
    pub(super) fn no_file_chooser(&mut self) -> Task<Message> {
        let words = s::file_chooser_missing().to_string();
        match self.dialog_error() {
            Some(error) => {
                *error = Some(words);
                Task::none()
            }
            None => self.tell(words),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::futures::StreamExt as _;

    /// What the window is sent when a dialog answers `answer` on a system where the look for a
    /// chooser says `missing`: the answer (`Refresh` for one, `Back` for none), then the rest.
    fn sent(answer: Option<u8>, missing: Option<fn() -> bool>) -> Vec<Message> {
        let to = |a: Option<u8>| a.map_or(Message::Back, |_| Message::Refresh);
        let task = ask_and_check(async move { answer }, to, missing);
        let stream = iced_runtime::task::into_stream(task).expect("a task");
        iced::futures::executor::block_on(
            stream
                .filter_map(|action| async move {
                    match action {
                        iced_runtime::Action::Output(m) => Some(m),
                        _ => None,
                    }
                })
                .collect(),
        )
    }

    #[test]
    fn a_dialog_nothing_can_show_is_told_after_its_answer_and_a_cancelled_one_is_not() {
        let never = || -> bool { panic!("nothing to look for") };
        assert!(matches!(sent(Some(1), Some(never))[..], [Message::Refresh]));
        assert!(matches!(sent(None, None)[..], [Message::Back]));
        let cancelled = sent(None, Some(|| false));
        assert!(matches!(cancelled[..], [Message::Back, Message::Nothing]));
        let absent = sent(None, Some(|| true));
        assert!(matches!(
            absent[..],
            [Message::Back, Message::NoFileChooser]
        ));
    }
}
