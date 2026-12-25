// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Tells when a hand scrolls a list: a wheel or trackpad step over it, its scrollbar pressed and
//! let go, or a finger that moves on it. The list's own scroll report cannot tell these from the
//! window's own scrolling. A click on a row is no scroll and says nothing.

use iced::advanced::layout::{self, Layout};
use iced::advanced::overlay;
use iced::advanced::renderer;
use iced::advanced::widget::{tree, Operation, Tree, Widget};
use iced::advanced::{Clipboard, Shell};
use iced::{mouse, touch};
use iced::{Element, Event, Length, Point, Rectangle, Size, Vector};

use super::row::{pointer, TAP};

pub struct Hand<'a, Message> {
    content: Element<'a, Message>,
    /// The scrollbar's strip at the end of the lines (`mirror::bar_at_end`).
    bar: f32,
    on_hand: Box<dyn Fn(bool) -> Message + 'a>,
}

/// `content` (a scrollable list) telling `on_hand(true)` when its scrollbar (`bar` pixels at the
/// end of its lines) is pressed, and `on_hand(false)` when it is let go or the wheel scrolls
/// over it.
pub fn hand<'a, Message: 'a>(
    bar: f32,
    on_hand: impl Fn(bool) -> Message + 'a,
    content: impl Into<Element<'a, Message>>,
) -> Hand<'a, Message> {
    Hand {
        content: content.into(),
        bar,
        on_hand: Box::new(on_hand),
    }
}

#[derive(Default)]
struct State {
    pressed: bool,
    /// A finger on the list, where it went down in the window, and whether it scrolls.
    finger: Option<(touch::Finger, Point, bool)>,
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for Hand<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let b = layout.bounds();
        let state = tree.state.downcast_mut::<State>();
        let strip = Rectangle {
            x: if crate::i18n::rtl() {
                b.x
            } else {
                b.x + b.width - self.bar
            },
            width: self.bar,
            ..b
        };
        match event {
            Event::Mouse(mouse::Event::WheelScrolled { .. }) if cursor.is_over(b) => {
                shell.publish((self.on_hand)(false));
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                if cursor.is_over(strip) {
                    state.pressed = true;
                    shell.publish((self.on_hand)(true));
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) if state.pressed => {
                state.pressed = false;
                shell.publish((self.on_hand)(false));
            }
            Event::Touch(touch::Event::FingerPressed { id, .. }) if cursor.is_over(b) => {
                if let Some((.., true)) = state.finger.take() {
                    // Another finger takes over from the one that held the list.
                    shell.publish((self.on_hand)(false));
                }
                let scrolls = cursor.is_over(strip);
                state.finger = Some((*id, pointer(), scrolls));
                if scrolls {
                    shell.publish((self.on_hand)(true));
                }
            }
            Event::Touch(touch::Event::FingerMoved { id, .. }) => {
                if let Some((finger, from, scrolls @ false)) = &mut state.finger {
                    if finger == id && from.distance(pointer()) > TAP {
                        *scrolls = true;
                        shell.publish((self.on_hand)(true));
                    }
                }
            }
            Event::Touch(
                touch::Event::FingerLifted { id, .. } | touch::Event::FingerLost { id, .. },
            ) if state.finger.is_some_and(|(finger, ..)| finger == *id) => {
                if let Some((.., true)) = state.finger.take() {
                    shell.publish((self.on_hand)(false));
                }
            }
            _ => {}
        }
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, iced::Theme, iced::Renderer>> {
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

impl<'a, Message: 'a> From<Hand<'a, Message>> for Element<'a, Message> {
    fn from(h: Hand<'a, Message>) -> Self {
        Element::new(h)
    }
}
