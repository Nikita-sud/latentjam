// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The page's cloud: the accent fading down from the top, drawn behind the page's own content.
//!
//! A linear gradient was evaluated per pixel by the software renderer on every frame the list
//! under it scrolled (three quarters of the window's CPU while scrolling). Drawn here as solid
//! bands instead, one for each step of 1/255 of opacity, at device-pixel edges: the same pixels
//! within a step of rounding, at the cost of plain fills. Being the content's own background
//! rather than a layer under it, it also keeps the page in the window's base layer.

use iced::advanced::layout::{self, Layout};
use iced::advanced::overlay;
use iced::advanced::renderer::{self, Quad};
use iced::advanced::widget::{Operation, Tree, Widget};
use iced::advanced::{Clipboard, Shell};
use iced::mouse;
use iced::{Color, Element, Event, Length, Rectangle, Size, Vector};

/// The bands of a cloud of `color` (its alpha at the top) fading to nothing over `height`
/// logical pixels from `top`, at `scale` device pixels per logical one: (y, height, alpha) in
/// logical pixels, top to bottom, without the fully transparent ones.
pub fn bands(color: Color, top: f32, height: f32, scale: f32) -> Vec<(f32, f32, f32)> {
    let scale = scale.max(0.01);
    let rows = (height * scale).round().max(0.0) as u32;
    // A gradient's colour at a pixel is taken at its centre.
    let alpha = |row: f32| color.a * (1.0 - (row + 0.5) / rows as f32);
    let step = |row: u32| (alpha(row as f32) * 255.0).round() as u32;
    let mut out = Vec::new();
    let mut start = 0;
    while start < rows {
        let key = step(start);
        let mut end = start + 1;
        while end < rows && step(end) == key {
            end += 1;
        }
        if key > 0 {
            let mid = (start + end - 1) as f32 / 2.0;
            out.push((
                top + start as f32 / scale,
                (end - start) as f32 / scale,
                alpha(mid),
            ));
        }
        start = end;
    }
    out
}

pub struct Wash<'a, Message> {
    content: Element<'a, Message>,
    color: Color,
    height: f32,
    scale: f32,
}

/// `content` with a cloud of `color` behind its top `height` pixels.
pub fn wash<'a, Message: 'a>(
    color: Color,
    height: f32,
    scale: f32,
    content: impl Into<Element<'a, Message>>,
) -> Wash<'a, Message> {
    Wash {
        content: content.into(),
        color,
        height,
        scale,
    }
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for Wash<'_, Message> {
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
        let b = layout.bounds();
        let height = self.height.min(b.height);
        if self.color.a > 0.0 && height > 0.0 {
            for (y, h, a) in bands(self.color, b.y, height, self.scale) {
                iced::advanced::Renderer::fill_quad(
                    renderer,
                    Quad {
                        bounds: Rectangle::new(iced::Point::new(b.x, y), Size::new(b.width, h)),
                        snap: true,
                        ..Quad::default()
                    },
                    Color { a, ..self.color },
                );
            }
        }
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

impl<'a, Message: 'a> From<Wash<'a, Message>> for Element<'a, Message> {
    fn from(w: Wash<'a, Message>) -> Self {
        Element::new(w)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cloud() -> Color {
        Color::from_rgba(0.9, 0.3, 0.2, 0.26)
    }

    #[test]
    fn bands_tile_the_cloud_down_to_nothing() {
        let b = bands(cloud(), 0.0, 220.0, 1.0);
        // One band per step of opacity: 0.26 × 255 ≈ 66 steps, the last (0) left out.
        assert!((60..=68).contains(&b.len()), "{}", b.len());
        let mut y = 0.0;
        for &(top, h, _) in &b {
            assert_eq!(top, y);
            assert!(h >= 1.0 && h.fract() == 0.0);
            y += h;
        }
        assert!(y <= 220.0 && y > 210.0, "{y}");
        assert!(b.windows(2).all(|w| w[0].2 > w[1].2));
        // The top band is the colour at the first pixel's centre, within a step.
        assert!((b[0].2 - 0.26 * (1.0 - 0.5 / 220.0)).abs() < 1.0 / 255.0);
    }

    #[test]
    fn bands_follow_device_pixels() {
        // At 2× each band edge is on a device pixel: multiples of half a logical pixel.
        let b = bands(cloud(), 10.0, 220.0, 2.0);
        assert!(b
            .iter()
            .all(|&(y, h, _)| (y * 2.0).fract() == 0.0 && (h * 2.0).fract() == 0.0));
        assert_eq!(b[0].0, 10.0);
        // 1.5×: 330 rows.
        let b = bands(cloud(), 0.0, 220.0, 1.5);
        let end = b.last().map(|&(y, h, _)| (y + h) * 1.5).unwrap();
        assert!((end - end.round()).abs() < 1e-3 && end <= 330.0);
    }

    #[test]
    fn a_clear_cloud_has_no_bands() {
        assert!(bands(Color::TRANSPARENT, 0.0, 220.0, 1.0).is_empty());
        assert!(bands(cloud(), 0.0, 0.0, 1.0).is_empty());
    }
}
