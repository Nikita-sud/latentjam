// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The map's canvas: the dots' picture (moved and scaled with the view until the next one
//! comes), the rings (the hovered dot, the playing track, the track "Show on the Map" asked
//! for), the region labels, and the pointer.
//!
//! The same quads, picture and text on both renderers. The canvas tells the page only what
//! changes it: its size, a pan or a zoom, a click, and the dot under the pointer when that dot
//! changes; a pointer moving over the same dot (or over nothing) sends nothing and draws nothing.

use std::time::{Duration, Instant};

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{self, Quad};
use iced::advanced::text::Renderer as _;
use iced::advanced::widget::{tree, Tree, Widget};
use iced::advanced::{image as adv_image, Clipboard, Renderer as _, Shell};
use iced::keyboard::Modifiers;
use iced::{mouse, Border, Color, Element, Event, Length, Point, Rectangle, Size, Theme};

use crate::app::map::lens;
use crate::app::map::raster::size_scale;
use crate::app::map::{mp, MapState, Mp, LABEL_PAD};
use crate::app::Message;
use crate::theme::{alpha, Pal};
use crate::ui::widgets::row;

/// A press that moves less than this is a click, not a drag.
const DRAG_SLOP: f32 = 3.0;
/// Two clicks on the same dot within this are a double click.
const DOUBLE: Duration = Duration::from_millis(400);
/// A trackpad's scroll (pixels) with Ctrl or ⌘: this much zoom per pixel, exponentially.
const PIXEL_ZOOM: f32 = 0.01;
/// The mouse wheel's zoom per line.
const LINE_ZOOM: f32 = 1.2;

pub struct Canvas<'a> {
    pub map: &'a MapState,
    pub p: Pal,
    /// The accent at rest (the picture's, not a fading one).
    pub accent: Color,
    /// The background's corner radius.
    pub radius: f32,
    /// The playing track's dot.
    pub playing: Option<usize>,
}

#[derive(Default)]
struct State {
    size: Option<Size>,
    /// Where a left press began, where the pointer was last, and whether it became a drag.
    press: Option<(Point, Point, bool)>,
    mods: Modifiers,
    last_click: Option<(Instant, u32)>,
    inside: bool,
}

impl<'a> Canvas<'a> {
    fn ring(
        &self,
        renderer: &mut iced::Renderer,
        b: Rectangle,
        dot: usize,
        gap: f32,
        w: f32,
        c: Color,
    ) {
        let m = self.map;
        let (Some(model), Some(frame)) = (m.model.as_ref(), m.frame()) else {
            return;
        };
        let Some(d) = model.dots.get(dot) else {
            return;
        };
        let (x, y) = frame.point(d.x, d.y);
        let r = lens::radius(m.lens(), d, m.selected()) * size_scale(model.dots.len()) + gap;
        renderer.fill_quad(
            Quad {
                bounds: Rectangle::new(
                    Point::new(b.x + x - r, b.y + y - r),
                    Size::new(2.0 * r, 2.0 * r),
                ),
                border: Border {
                    radius: r.into(),
                    width: w,
                    color: c,
                },
                snap: false,
                ..Quad::default()
            },
            Color::TRANSPARENT,
        );
    }
}

impl Widget<Message, Theme, iced::Renderer> for Canvas<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        layout::Node::new(limits.max())
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _renderer: &iced::Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        let b = layout.bounds();
        let st = tree.state.downcast_mut::<State>();
        if st.size != Some(b.size()) {
            st.size = Some(b.size());
            shell.publish(mp(Mp::Canvas(b.size())));
        }
        let local = cursor.position_in(b);
        let map = self.map;
        let hover = |at: Option<Point>| at.and_then(|a| map.dot_at(a));
        match event {
            Event::Keyboard(iced::keyboard::Event::ModifiersChanged(m)) => st.mods = *m,
            Event::Mouse(mouse::Event::WheelScrolled { delta }) => {
                let Some(at) = local else {
                    return;
                };
                let zoom_key = st.mods.control() || st.mods.command();
                match *delta {
                    mouse::ScrollDelta::Lines { y, .. } => {
                        shell.publish(mp(Mp::Zoom(at, LINE_ZOOM.powf(y))));
                    }
                    mouse::ScrollDelta::Pixels { x, y } if zoom_key => {
                        let _ = x;
                        shell.publish(mp(Mp::Zoom(at, (y * PIXEL_ZOOM).exp())));
                    }
                    // Two fingers on a trackpad move the map with them.
                    mouse::ScrollDelta::Pixels { x, y } => shell.publish(mp(Mp::Pan(x, y))),
                }
                shell.capture_event();
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                if let Some(at) = local {
                    st.press = Some((at, at, false));
                    shell.capture_event();
                }
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right)) => {
                if let Some(at) = local {
                    if let Some(dot) = map.dot_at(at) {
                        // In the window: the page may be scrolled.
                        shell.publish(mp(Mp::Context(dot, row::pointer())));
                        shell.capture_event();
                    }
                }
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                // The cursor's place, not the event's: only the former goes with a scrolled page.
                let Some(at) = cursor.land().position() else {
                    return;
                };
                let at = at - (b.position() - Point::ORIGIN);
                if let Some((start, last, moved)) = st.press {
                    let moved = moved || start.distance(at) > DRAG_SLOP;
                    if moved {
                        shell.publish(mp(Mp::Pan(at.x - last.x, at.y - last.y)));
                        if map.hover.is_some() {
                            shell.publish(mp(Mp::Hover(None)));
                        }
                    }
                    st.press = Some((start, if moved { at } else { last }, moved));
                    return;
                }
                if local.is_some() {
                    st.inside = true;
                    let h = hover(local);
                    if h != map.hover {
                        shell.publish(mp(Mp::Hover(h)));
                    }
                } else if st.inside {
                    st.inside = false;
                    if map.hover.is_some() {
                        shell.publish(mp(Mp::Hover(None)));
                    }
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                let Some((start, _, moved)) = st.press.take() else {
                    return;
                };
                if moved {
                    shell.publish(mp(Mp::Settle));
                    let h = hover(local);
                    if h != map.hover {
                        shell.publish(mp(Mp::Hover(h)));
                    }
                    return;
                }
                if let Some(region) = map.label_at(start) {
                    shell.publish(mp(Mp::Label(region)));
                    st.last_click = None;
                } else if let Some(dot) = map.dot_at(start) {
                    let now = Instant::now();
                    let double = st
                        .last_click
                        .is_some_and(|(t, d)| d == dot && now.duration_since(t) <= DOUBLE);
                    if double {
                        st.last_click = None;
                        shell.publish(mp(Mp::Double(dot)));
                    } else {
                        st.last_click = Some((now, dot));
                        shell.publish(mp(Mp::Click(dot)));
                    }
                }
            }
            Event::Mouse(mouse::Event::CursorLeft) => {
                st.inside = false;
                if map.hover.is_some() && st.press.is_none() {
                    shell.publish(mp(Mp::Hover(None)));
                }
            }
            _ => {}
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        let st = tree.state.downcast_ref::<State>();
        if st.press.is_some_and(|(_, _, moved)| moved) {
            mouse::Interaction::Grabbing
        } else if !cursor.is_over(layout.bounds()) {
            mouse::Interaction::None
        } else if self.map.hover.is_some() {
            mouse::Interaction::Pointer
        } else {
            mouse::Interaction::Grab
        }
    }

    fn draw(
        &self,
        _tree: &Tree,
        renderer: &mut iced::Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _viewport: &Rectangle,
    ) {
        let b = layout.bounds();
        let p = self.p;
        let m = self.map;
        #[cfg(test)]
        m.drawn_at.set(b.position());
        renderer.fill_quad(
            Quad {
                bounds: b,
                border: Border {
                    radius: self.radius.into(),
                    ..Border::default()
                },
                ..Quad::default()
            },
            p.low,
        );
        let Some(plot) = m.plot() else {
            return;
        };
        renderer.with_layer(b, |renderer| {
            if let Some(pic) = &m.picture {
                // Where the picture's area is in the view shown now.
                let then = pic.look.plot;
                let (ax, ay) = then.to_map(pic.view, pic.area.left, pic.area.top);
                let (zx, zy) = then.to_map(pic.view, pic.area.right, pic.area.bottom);
                let (x0, y0) = plot.to_screen(m.view, ax, ay);
                let (x1, y1) = plot.to_screen(m.view, zx, zy);
                let exact = pic.view == m.view && then == plot;
                adv_image::Renderer::draw_image(
                    renderer,
                    adv_image::Image {
                        handle: pic.handle.clone(),
                        filter_method: if exact {
                            adv_image::FilterMethod::Nearest
                        } else {
                            adv_image::FilterMethod::Linear
                        },
                        rotation: iced::Radians(0.0),
                        border_radius: Default::default(),
                        opacity: 1.0,
                        snap: exact,
                    },
                    Rectangle::new(Point::new(b.x + x0, b.y + y0), Size::new(x1 - x0, y1 - y0)),
                    b,
                );
            }
            // A layer's quads are drawn before its images, so what goes over the dots picture
            // (the rings, the labels' pills) is a layer of its own above it: the phone's order,
            // dots, then the rings, then the labels.
            renderer.with_layer(b, |renderer| self.draw_over_dots(renderer, b));
        });
    }
}

impl Canvas<'_> {
    /// The rings and the region labels, over the dots.
    fn draw_over_dots(&self, renderer: &mut iced::Renderer, b: Rectangle) {
        let p = self.p;
        let m = self.map;
        if let Some(i) = self.playing {
            self.ring(renderer, b, i, 3.5, 1.5, alpha(p.on, 0.85));
        }
        if let Some(i) = m.focus_dot() {
            self.ring(renderer, b, i, 5.0, 2.0, self.accent);
        }
        if let Some(i) = m.hover {
            self.ring(renderer, b, i as usize, 4.0, 2.0, p.on);
        }
        let Some(labels) = m.labels() else {
            return;
        };
        let selected_fill = alpha(self.accent, if p.dark { 0.22 } else { 0.10 });
        // The phone's surfaceContainerHigh pill; one step up from the canvas in both themes.
        let pill = alpha(p.highest, 0.96);
        for l in m.placements().iter() {
            let Some(text) = labels.text.get(&l.label_id) else {
                continue;
            };
            let on = m.label_selected(l);
            let bounds = Rectangle::new(
                Point::new(b.x + l.bounds.left, b.y + l.bounds.top),
                Size::new(l.bounds.width(), l.bounds.height()),
            );
            renderer.fill_quad(
                Quad {
                    bounds,
                    border: Border {
                        radius: 8.0.into(),
                        width: if on { 1.5 } else { 0.0 },
                        color: alpha(self.accent, 0.72),
                    },
                    snap: true,
                    ..Quad::default()
                },
                if on {
                    crate::theme::styles::mix(pill, selected_fill, 1.0)
                } else {
                    pill
                },
            );
            renderer.fill_paragraph(
                text,
                Point::new(bounds.x + LABEL_PAD.0 / 2.0, bounds.y + LABEL_PAD.1 / 2.0),
                // The accent at rest can be a pale grey: the name stays in the text colour,
                // the ring and the tint mark the choice.
                p.on,
                b,
            );
        }
    }
}

impl<'a> From<Canvas<'a>> for Element<'a, Message> {
    fn from(c: Canvas<'a>) -> Self {
        Element::new(c)
    }
}
