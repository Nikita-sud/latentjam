// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The bubble over the seek line's handle while it is dragged (PlayerSeekBar.kt:273-286, 319-379
//! `ScrubBubble`): above the line, centred on the handle and kept within the line's ends.
//!
//! It wraps a time row or the big player's clock and lays it out as it is (its layout is what
//! [`super::hole::geometry`] reads, and it reads it here too, to find the line); the bubble is an
//! overlay, so it may stand outside the row and over the picture of the line (`crate::patch`).
//! It takes no input and claims no cursor: the drag under it goes on. There is nothing to draw
//! when no bubble is given, and the bubble only changes with the drag's own messages, so it
//! asks for no frame of its own.
//!
//! Keys do not reach the row: the slider would take ↑ and ↓ from the list while the pointer
//! rests on it, and hold the line at a place no release ever ends.

use iced::advanced::layout::{self, Layout};
use iced::advanced::overlay;
use iced::advanced::renderer;
use iced::advanced::widget::{Operation, Tree, Widget};
use iced::advanced::{Clipboard, Shell};
use iced::mouse;
use iced::{Element, Event, Length, Point, Rectangle, Size, Vector};

use crate::patch::Kind;

/// Between the bubble and the top of the line's box (`BUBBLE_GAP`, PlayerSeekBar.kt:393).
pub const GAP: f32 = 8.0;

pub struct Bubble<'a, Message> {
    content: Element<'a, Message>,
    kind: Kind,
    /// The handle's place along the line (0 at the start, 1 at the end) and what floats over it.
    bubble: Option<(f32, Element<'a, Message>)>,
    /// The handle's width: its centre is `at` of the way along the line less this.
    handle: f32,
}

/// `content` (a row of `kind`) with `bubble` over its handle, at `at` of the way along the line.
pub fn bubble<'a, Message: 'a>(
    kind: Kind,
    handle: f32,
    bubble: Option<(f32, Element<'a, Message>)>,
    content: impl Into<Element<'a, Message>>,
) -> Bubble<'a, Message> {
    Bubble {
        content: content.into(),
        kind,
        bubble,
        handle,
    }
}

/// Where the bubble of `size` stands over `line` with the handle `at` of the way along it:
/// centred on the handle, kept within the line's ends, [`GAP`] above the line's box.
pub fn place(line: Rectangle, handle: f32, at: f32, size: Size) -> Point {
    let centre = line.x + at.clamp(0.0, 1.0) * (line.width - handle).max(0.0) + handle / 2.0;
    let x = (centre - size.width / 2.0)
        .min(line.x + line.width - size.width)
        .max(line.x);
    Point::new(x, line.y - GAP - size.height)
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for Bubble<'_, Message> {
    fn children(&self) -> Vec<Tree> {
        std::iter::once(&self.content)
            .chain(self.bubble.as_ref().map(|(_, b)| b))
            .map(Tree::new)
            .collect()
    }

    fn diff(&self, tree: &mut Tree) {
        let mut children = vec![&self.content];
        children.extend(self.bubble.as_ref().map(|(_, b)| b));
        tree.diff_children(&children);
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
        if matches!(event, Event::Keyboard(_)) {
            return;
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
        let line = super::hole::geometry(self.kind, layout).map(|g| match g {
            crate::patch::Geometry::Wide { line, .. }
            | crate::patch::Geometry::Narrow { line }
            | crate::patch::Geometry::Big { line, .. } => line + translation,
        });
        let (first, rest) = tree.children.split_first_mut()?;
        let inner =
            self.content
                .as_widget_mut()
                .overlay(first, layout, renderer, viewport, translation);
        let own = match (&mut self.bubble, line, rest.first_mut()) {
            (Some((at, element)), Some(line), Some(tree)) => {
                Some(overlay::Element::new(Box::new(Floating {
                    element,
                    tree,
                    line,
                    at: *at,
                    handle: self.handle,
                })))
            }
            _ => None,
        };
        match (inner, own) {
            (None, None) => None,
            (Some(one), None) | (None, Some(one)) => Some(one),
            (Some(a), Some(b)) => Some(overlay::Group::with_children(vec![a, b]).overlay()),
        }
    }
}

struct Floating<'a, 'b, Message> {
    element: &'b mut Element<'a, Message>,
    tree: &'b mut Tree,
    line: Rectangle,
    at: f32,
    handle: f32,
}

impl<Message> overlay::Overlay<Message, iced::Theme, iced::Renderer> for Floating<'_, '_, Message> {
    fn layout(&mut self, renderer: &iced::Renderer, bounds: Size) -> layout::Node {
        let node = self.element.as_widget_mut().layout(
            self.tree,
            renderer,
            &layout::Limits::new(Size::ZERO, bounds),
        );
        let at = place(self.line, self.handle, self.at, node.size());
        node.move_to(at)
    }

    fn operate(
        &mut self,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        self.element
            .as_widget_mut()
            .operate(self.tree, layout, renderer, operation);
    }

    fn draw(
        &self,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
    ) {
        self.element.as_widget().draw(
            self.tree,
            renderer,
            theme,
            style,
            layout,
            cursor,
            &Rectangle::with_size(Size::INFINITE),
        );
    }
}

impl<'a, Message: 'a> From<Bubble<'a, Message>> for Element<'a, Message> {
    fn from(b: Bubble<'a, Message>) -> Self {
        Element::new(b)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bubble_stands_over_the_handle_within_the_line() {
        let line = Rectangle::new(Point::new(100.0, 500.0), Size::new(400.0, 18.0));
        let size = Size::new(60.0, 30.0);
        // Halfway: centred on the handle, the gap above the line's box.
        let p = place(line, 4.0, 0.5, size);
        assert_eq!(
            p,
            Point::new(100.0 + 0.5 * 396.0 + 2.0 - 30.0, 500.0 - GAP - 30.0)
        );
        // At the ends it stays within the line.
        assert_eq!(place(line, 4.0, 0.0, size).x, 100.0);
        assert_eq!(place(line, 4.0, 1.0, size).x, 500.0 - 60.0);
        // Wider than the line: from its start.
        assert_eq!(place(line, 4.0, 0.7, Size::new(500.0, 30.0)).x, 100.0);
    }
}
