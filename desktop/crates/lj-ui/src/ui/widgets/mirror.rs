// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The window read right to left (Arabic, Hebrew). iced 0.14 knows no direction, so the window
//! is built and laid out left to right as always, and the finished layout is turned over once:
//! every box moves to the other side of its parent. Drawing, clicks and drags all go by the
//! laid-out boxes, so they follow by themselves.
//!
//! What the boxes do not say is turned here too: a slider fills from its left whatever its box
//! ([`slider`]), and a list's scrollbar is always at its right edge ([`bar_at_end`]). What must
//! not turn, such as a time line, is turned a second time ([`upright`]), which puts it back.
//!
//! In a left-to-right language each of these hands its content back as it is: no widget, no
//! work, the same boxes. The wrapper keeps no state and shows its content's own in its place,
//! so scroll positions and typed text live through a change of language.

use iced::advanced::layout::{self, Layout};
use iced::advanced::overlay;
use iced::advanced::renderer::{self, Renderer as _};
use iced::advanced::widget::{tree, Operation, Tree, Widget};
use iced::advanced::{Clipboard, Shell};
use iced::mouse;
use iced::{Element, Event, Length, Point, Rectangle, Size, Vector};

use crate::i18n::rtl;

/// How the wrapper turns its content.
enum Turn<'a, Message> {
    /// Every box to the other side of its parent.
    Boxes,
    /// A vertical list's scrollbar at the left edge. The list is told it is [`BAR`]
    /// wider than it is, so its own bar lies outside, past its right edge; the bar is drawn
    /// and pressed a list's width to the left.
    Bar,
    /// A slider that grows leftwards: it hears the pointer mirrored, and this one is drawn, its
    /// value counted from the other end.
    Slider(Element<'a, Message>),
}

pub struct Mirror<'a, Message> {
    content: Element<'a, Message>,
    turn: Turn<'a, Message>,
}

fn turned<'a, Message: 'a>(
    content: Element<'a, Message>,
    turn: Turn<'a, Message>,
) -> Element<'a, Message> {
    Element::new(Mirror { content, turn })
}

/// `content` laid out from the right when the window's language is written so.
pub fn mirror<'a, Message: 'a>(content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    let content = content.into();
    if rtl() {
        turned(content, Turn::Boxes)
    } else {
        content
    }
}

/// `content` left to right in every language, inside a mirrored window: what runs along time or
/// a measured axis (the phone's `TimeDirection`).
pub fn upright<'a, Message: 'a>(content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    // Mirrored twice is as it was.
    mirror(content)
}

/// What a scrollbar takes in all: iced's own, and the window's thin one with its margins.
const BAR: f32 = 10.0;

/// A vertical list whose scrollbar is at the end of its lines: the right edge, or the left one
/// in a right-to-left language.
pub fn bar_at_end<'a, Message: 'a>(list: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    let list = list.into();
    if rtl() {
        turned(list, Turn::Bar)
    } else {
        list
    }
}

/// A horizontal slider that grows along the reading direction. `make(false)` is the slider
/// itself; `make(true)`, asked for only right to left, is how it looks: its value counted from
/// the other end of its range and the two sides of its rail swapped.
pub fn slider<'a, Message: 'a>(
    make: impl Fn(bool) -> Element<'a, Message>,
) -> Element<'a, Message> {
    if rtl() {
        turned(make(false), Turn::Slider(make(true)))
    } else {
        make(false)
    }
}

/// `node` with everything in it on the other side; the node itself stays where it is.
fn over(node: &layout::Node) -> layout::Node {
    let width = node.size().width;
    let children = node
        .children()
        .iter()
        .map(|c| {
            let b = c.bounds();
            over(c).move_to(Point::new(width - b.x - b.width, b.y))
        })
        .collect();
    layout::Node::with_children(node.size(), children)
}

fn moved(cursor: mouse::Cursor, x: impl Fn(f32) -> f32) -> mouse::Cursor {
    match cursor {
        mouse::Cursor::Available(p) => mouse::Cursor::Available(Point::new(x(p.x), p.y)),
        mouse::Cursor::Levitating(p) => mouse::Cursor::Levitating(Point::new(x(p.x), p.y)),
        mouse::Cursor::Unavailable => cursor,
    }
}

impl<Message> Mirror<'_, Message> {
    /// The content's own layout, and the pointer where the content looks for it.
    fn inside<'l>(&self, layout: Layout<'l>, cursor: mouse::Cursor) -> (Layout<'l>, mouse::Cursor) {
        let b = layout.bounds();
        match &self.turn {
            Turn::Boxes => (layout, cursor),
            Turn::Slider(_) => (layout, moved(cursor, |x| 2.0 * b.x + b.width - x)),
            Turn::Bar => {
                let list = first(layout);
                let strip = Rectangle { width: BAR, ..b };
                let scrolls = first(list).bounds().height > b.height;
                let cursor = moved(cursor, |x| {
                    if x >= b.x + b.width {
                        // Beside the list, where its bar is not drawn.
                        x + BAR
                    } else if scrolls && cursor.is_over(strip) {
                        x + b.width
                    } else {
                        x
                    }
                });
                (list, cursor)
            }
        }
    }
}

fn first(layout: Layout<'_>) -> Layout<'_> {
    layout.children().next().unwrap_or(layout)
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for Mirror<'_, Message> {
    fn tag(&self) -> tree::Tag {
        self.content.as_widget().tag()
    }

    fn state(&self) -> tree::State {
        self.content.as_widget().state()
    }

    fn children(&self) -> Vec<Tree> {
        self.content.as_widget().children()
    }

    fn diff(&self, tree: &mut Tree) {
        self.content.as_widget().diff(tree);
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let node = self.content.as_widget_mut().layout(tree, renderer, limits);
        match &self.turn {
            Turn::Boxes => over(&node),
            Turn::Slider(_) => node,
            Turn::Bar => {
                let size = node.size();
                // Placed as the window's mirror will turn it: the list's own right edge, and
                // the room for its bar past it, end up at the right.
                let lines = node
                    .children()
                    .iter()
                    .map(|c| c.clone().translate(Vector::new(BAR, 0.0)))
                    .collect();
                let list =
                    layout::Node::with_children(Size::new(size.width + BAR, size.height), lines);
                layout::Node::with_children(size, vec![list.move_to(Point::new(-BAR, 0.0))])
            }
        }
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        let (layout, _) = self.inside(layout, mouse::Cursor::Unavailable);
        self.content
            .as_widget_mut()
            .operate(tree, layout, renderer, operation);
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
        let (inside, at) = self.inside(layout, cursor);
        self.content.as_widget_mut().update(
            tree, event, inside, at, renderer, clipboard, shell, viewport,
        );
        if let (Turn::Slider(shown), Event::Window(_)) = (&mut self.turn, event) {
            // A slider learns on a redraw whether the pointer is on it, and draws by that.
            shown.as_widget_mut().update(
                tree, event, inside, at, renderer, clipboard, shell, viewport,
            );
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        let (layout, cursor) = self.inside(layout, cursor);
        self.content
            .as_widget()
            .mouse_interaction(tree, layout, cursor, viewport, renderer)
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
        let b = layout.bounds();
        let (inside, at) = self.inside(layout, cursor);
        let content = match &self.turn {
            Turn::Slider(shown) => shown.as_widget(),
            _ => self.content.as_widget(),
        };
        let Turn::Bar = &self.turn else {
            content.draw(tree, renderer, theme, style, inside, at, viewport);
            return;
        };
        let Some(seen) = b.intersection(viewport) else {
            return;
        };
        content.draw(tree, renderer, theme, style, inside, at, &seen);
        if first(inside).bounds().height <= b.height {
            return;
        }
        // The bar alone: nothing of the list's lines reaches past its right edge.
        let strip = Rectangle {
            x: b.x + b.width,
            width: BAR,
            ..seen
        };
        renderer.with_translation(Vector::new(-b.width, 0.0), |renderer| {
            content.draw(tree, renderer, theme, style, inside, at, &strip);
        });
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, iced::Theme, iced::Renderer>> {
        let (layout, _) = self.inside(layout, mouse::Cursor::Unavailable);
        self.content
            .as_widget_mut()
            .overlay(tree, layout, renderer, viewport, translation)
    }
}
