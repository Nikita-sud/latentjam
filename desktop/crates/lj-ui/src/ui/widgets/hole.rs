// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The two widgets that let a picture of the system's compositor take the seek line's place
//! (`crate::patch`).
//!
//! [`Hole`] wraps the time row: it lays it out and lets it take the mouse as ever (hover, click,
//! drag, the wheel, its hint), but paints nothing of it; it tells where its parts lie, and the
//! picture is drawn there in the same turn as the frame.
//!
//! [`Punched`] paints a background everywhere but the hole, so that a picture lying under the
//! window's drawing shows through (iced paints a container's background before its content,
//! and the hole is only known once the content is drawn: the content goes into a layer of its
//! own, drawn over the background painted after it). The one at the root also tells the picture
//! when a frame ends without a hole, so that it goes too.

use std::sync::Arc;

use iced::advanced::layout::{self, Layout};
use iced::advanced::overlay;
use iced::advanced::renderer::{self, Quad};
use iced::advanced::widget::{Operation, Tree, Widget};
use iced::advanced::{Clipboard, Shell};
use iced::mouse;
use iced::{Color, Element, Event, Length, Rectangle, Size, Vector};

use crate::patch::{Geometry, Kind, Look, Placed, Shared};

/// The deepest first child: the text inside a container or a button.
fn leaf(layout: Layout<'_>) -> Layout<'_> {
    let mut at = layout;
    while let Some(next) = at.children().next() {
        at = next;
    }
    at
}

/// Where the parts of a time row lie: the row holds the position's box, the seek line and the
/// length's box (`views::bar::time_row`); a narrow progress row is the line alone.
pub fn geometry(kind: Kind, layout: Layout<'_>) -> Option<Geometry> {
    match kind {
        Kind::Wide => {
            let mut parts = layout.children();
            let (left, line, right) = (parts.next()?, parts.next()?, parts.next()?);
            Some(Geometry::Wide {
                left: left.bounds(),
                line: line.bounds(),
                right_x: leaf(right).bounds().x,
                text_y: leaf(left).bounds().y,
            })
        }
        Kind::Narrow => Some(Geometry::Narrow {
            line: layout.bounds(),
        }),
        Kind::Big => {
            // A column: the seek line's box, then the row of the position, a gap, the length.
            let mut parts = layout.children();
            let (line, times) = (parts.next()?, parts.next()?);
            let mut clock = times.children().next()?.children();
            let (left, _, right) = (clock.next()?, clock.next()?, clock.next()?);
            Some(Geometry::Big {
                line: leaf(line).bounds(),
                left_x: leaf(left).bounds().x,
                right_x: leaf(right).bounds().x,
                text_y: leaf(left).bounds().y,
            })
        }
    }
}

pub struct Hole<'a, Message> {
    content: Element<'a, Message>,
    shared: Arc<Shared>,
    look: Look,
}

/// `content` laid out and working, drawn as a picture of its own.
pub fn hole<'a, Message: 'a>(
    shared: Arc<Shared>,
    look: Look,
    content: impl Into<Element<'a, Message>>,
) -> Hole<'a, Message> {
    Hole {
        content: content.into(),
        shared,
        look,
    }
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for Hole<'_, Message> {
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
        match geometry(self.look.kind, layout) {
            Some(geometry) if self.shared.open() && layout.bounds().y >= self.look.below => {
                self.shared.placed(Placed {
                    area: layout.bounds(),
                    geometry,
                    look: self.look.clone(),
                })
            }
            // No picture can be laid: the window draws the row itself.
            _ => self.content.as_widget().draw(
                &tree.children[0],
                renderer,
                theme,
                style,
                layout,
                cursor,
                viewport,
            ),
        }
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

impl<'a, Message: 'a> From<Hole<'a, Message>> for Element<'a, Message> {
    fn from(h: Hole<'a, Message>) -> Self {
        Element::new(h)
    }
}

/// `bounds` without `hole`: up to four rectangles around it.
pub fn around(bounds: Rectangle, hole: Option<Rectangle>) -> Vec<Rectangle> {
    let Some(h) = hole.and_then(|h| h.intersection(&bounds)) else {
        return vec![bounds];
    };
    let (bx1, by1) = (bounds.x + bounds.width, bounds.y + bounds.height);
    let (hx1, hy1) = (h.x + h.width, h.y + h.height);
    let parts = [
        Rectangle::new(bounds.position(), Size::new(bounds.width, h.y - bounds.y)),
        Rectangle::new(
            iced::Point::new(bounds.x, hy1),
            Size::new(bounds.width, by1 - hy1),
        ),
        Rectangle::new(
            iced::Point::new(bounds.x, h.y),
            Size::new(h.x - bounds.x, h.height),
        ),
        Rectangle::new(iced::Point::new(hx1, h.y), Size::new(bx1 - hx1, h.height)),
    ];
    parts
        .into_iter()
        .filter(|r| r.width > 0.0 && r.height > 0.0)
        .collect()
}

pub struct Punched<'a, Message> {
    content: Element<'a, Message>,
    shared: Arc<Shared>,
    background: Option<Color>,
    root: bool,
}

/// `content` over `background` (if any) everywhere but the hole; `root`: the window's root,
/// where frames begin and end.
pub fn punched<'a, Message: 'a>(
    shared: Arc<Shared>,
    background: Option<Color>,
    root: bool,
    content: impl Into<Element<'a, Message>>,
) -> Punched<'a, Message> {
    Punched {
        content: content.into(),
        shared,
        background,
        root,
    }
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for Punched<'_, Message> {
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
        if self.root {
            self.shared.frame_begins();
        }
        let bounds = layout.bounds();
        let content = |renderer: &mut iced::Renderer| {
            self.content.as_widget().draw(
                &tree.children[0],
                renderer,
                theme,
                style,
                layout,
                cursor,
                viewport,
            );
        };
        match self.background {
            Some(color) => {
                iced::advanced::Renderer::with_layer(renderer, bounds, content);
                // The layer above is drawn after this one: the background goes under it.
                for part in around(bounds, self.shared.frame_hole()) {
                    iced::advanced::Renderer::fill_quad(
                        renderer,
                        Quad {
                            bounds: part,
                            snap: true,
                            ..Quad::default()
                        },
                        color,
                    );
                }
            }
            None => content(renderer),
        }
        if self.root {
            self.shared.frame_ends();
        }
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

impl<'a, Message: 'a> From<Punched<'a, Message>> for Element<'a, Message> {
    fn from(p: Punched<'a, Message>) -> Self {
        Element::new(p)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(x: f32, y: f32, w: f32, h: f32) -> Rectangle {
        Rectangle::new(iced::Point::new(x, y), Size::new(w, h))
    }

    #[test]
    fn the_background_goes_around_the_hole_and_nowhere_in_it() {
        let b = r(0.0, 0.0, 100.0, 50.0);
        assert_eq!(around(b, None), vec![b]);
        let parts = around(b, Some(r(20.0, 10.0, 30.0, 5.0)));
        assert_eq!(parts.len(), 4);
        let area: f32 = parts.iter().map(|p| p.width * p.height).sum();
        assert_eq!(area, 100.0 * 50.0 - 30.0 * 5.0);
        // No part touches the hole's inside.
        let hole = r(20.0, 10.0, 30.0, 5.0);
        for p in &parts {
            assert!(p
                .intersection(&hole)
                .is_none_or(|i| i.width * i.height == 0.0));
        }
        // A hole elsewhere leaves the whole background.
        assert_eq!(around(b, Some(r(200.0, 0.0, 5.0, 5.0))), vec![b]);
        // A hole along an edge: three parts.
        assert_eq!(around(b, Some(r(0.0, 10.0, 30.0, 5.0))).len(), 3);
    }
}
