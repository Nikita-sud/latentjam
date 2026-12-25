// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Where the keyboard goes when it is not a click that moves it.

use iced::advanced::widget::operation::{focusable, Focusable, Outcome};
use iced::advanced::widget::{operate, Id, Operation};
use iced::{Rectangle, Task};

use super::{Message, SEARCH_FIELD};

/// Takes the keyboard from the field that has it: the window's own keys work again.
pub fn leave() -> Task<Message> {
    operate(focusable::unfocus::<Message>())
}

/// Moves the keyboard to the dialog's next field (`back`: to the one before), and from its last
/// to its first. The search field of the page under the dialog is not one of them.
pub fn step(back: bool) -> Task<Message> {
    operate(Find {
        back,
        count: 0,
        at: None,
    })
}

fn is_search(id: Option<&Id>) -> bool {
    id == Some(&Id::new(SEARCH_FIELD))
}

/// Counts the fields and finds the one with the keyboard.
struct Find {
    back: bool,
    count: usize,
    at: Option<usize>,
}

impl Operation<Message> for Find {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<Message>)) {
        operate(self);
    }

    fn focusable(&mut self, id: Option<&Id>, _bounds: Rectangle, state: &mut dyn Focusable) {
        if is_search(id) {
            state.unfocus();
            return;
        }
        if state.is_focused() {
            self.at = Some(self.count);
        }
        self.count += 1;
    }

    fn finish(&self) -> Outcome<Message> {
        let Some(last) = self.count.checked_sub(1) else {
            return Outcome::None;
        };
        let to = match (self.at, self.back) {
            (None, false) => 0,
            (None, true) | (Some(0), true) => last,
            (Some(at), true) => at - 1,
            (Some(at), false) if at == last => 0,
            (Some(at), false) => at + 1,
        };
        Outcome::Chain(Box::new(Give { to, n: 0 }))
    }
}

/// Gives the keyboard to field `to` alone.
struct Give {
    to: usize,
    n: usize,
}

impl Operation<Message> for Give {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<Message>)) {
        operate(self);
    }

    fn focusable(&mut self, id: Option<&Id>, _bounds: Rectangle, state: &mut dyn Focusable) {
        if is_search(id) {
            return;
        }
        if self.n != self.to {
            state.unfocus();
        } else if !state.is_focused() {
            // A dialog's only field keeps its caret where it is.
            state.focus();
        }
        self.n += 1;
    }
}
