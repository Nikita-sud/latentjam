// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The queue's drag-to-reorder list (iced 0.14 has none). It sits inside a scrollable and lays
//! out rows of one height for the whole queue, building only the rows in view. A press that
//! moves more than 4 px lifts the row: the row follows the pointer, the others slide to open a
//! gap where it would land, and the list scrolls by itself while the pointer is near its top or
//! bottom edge. Releasing drops the row there; Esc, or letting go beside the list, puts it back.

use iced::advanced::layout::{self, Layout};
use iced::advanced::overlay;
use iced::advanced::renderer::{self, Quad};
use iced::advanced::widget::{tree, Operation, Tree, Widget};
use iced::advanced::{Clipboard, Renderer as _, Shell};
use iced::keyboard;
use iced::mouse;
use iced::{Border, Color, Element, Event, Length, Point, Rectangle, Size, Vector};

/// The pointer has to move this far before a press becomes a drag.
pub const THRESHOLD: f32 = 4.0;
/// The band at the top and bottom of the view where the list scrolls by itself.
pub const EDGE: f32 = 40.0;
/// The fastest self-scroll, per frame, with the pointer at the very edge.
pub const MAX_STEP: f32 = 14.0;

/// Where a row lifted from `from` lands when its top is at `top` (content y), in a list of
/// `count` rows of `row` px: the slot its middle is over.
pub fn target(top: f32, row: f32, count: usize) -> usize {
    if count == 0 {
        return 0;
    }
    let slot = ((top + row / 2.0) / row).floor();
    slot.clamp(0.0, (count - 1) as f32) as usize
}

/// How far row `k` slides while row `from` hovers over slot `to`.
pub fn shift(k: usize, from: usize, to: usize, row: f32) -> f32 {
    if from < to && k > from && k <= to {
        -row
    } else if to < from && k >= to && k < from {
        row
    } else {
        0.0
    }
}

/// The self-scroll step for a pointer at `y` in a view from `top` to `bottom` (content y):
/// negative up, positive down, faster closer to the edge.
pub fn autoscroll(y: f32, top: f32, bottom: f32) -> f32 {
    if bottom - top < 3.0 * EDGE {
        return 0.0;
    }
    if y < top + EDGE {
        -MAX_STEP * ((top + EDGE - y) / EDGE).clamp(0.0, 1.0)
    } else if y > bottom - EDGE {
        MAX_STEP * ((y - (bottom - EDGE)) / EDGE).clamp(0.0, 1.0)
    } else {
        0.0
    }
}

pub struct Reorder<'a, Message> {
    rows: Vec<Element<'a, Message>>,
    /// The global index of `rows[0]`.
    first: usize,
    count: usize,
    row: f32,
    /// The row being dragged, built by the app once a drag starts (it may be out of view).
    ghost: Option<Element<'a, Message>>,
    lift: Color,
    lift_border: Color,
    radius: f32,
    locked: bool,
    on_start: Box<dyn Fn(usize) -> Message + 'a>,
    on_drop: Box<dyn Fn(usize, usize) -> Message + 'a>,
    on_scroll: Box<dyn Fn(f32) -> Message + 'a>,
    on_cancel: Message,
}

#[allow(clippy::too_many_arguments)]
pub fn reorder<'a, Message: 'a>(
    rows: Vec<Element<'a, Message>>,
    first: usize,
    count: usize,
    row: f32,
    on_start: impl Fn(usize) -> Message + 'a,
    on_drop: impl Fn(usize, usize) -> Message + 'a,
    on_scroll: impl Fn(f32) -> Message + 'a,
    on_cancel: Message,
) -> Reorder<'a, Message> {
    Reorder {
        rows,
        first,
        count,
        row,
        ghost: None,
        lift: Color::TRANSPARENT,
        lift_border: Color::TRANSPARENT,
        radius: 12.0,
        locked: false,
        on_start: Box::new(on_start),
        on_drop: Box::new(on_drop),
        on_scroll: Box::new(on_scroll),
        on_cancel,
    }
}

impl<'a, Message> Reorder<'a, Message> {
    pub fn ghost(mut self, g: Option<Element<'a, Message>>) -> Self {
        self.ghost = g;
        self
    }

    /// The lifted row's surface and border.
    pub fn lift(mut self, bg: Color, border: Color, radius: f32) -> Self {
        self.lift = bg;
        self.lift_border = border;
        self.radius = radius;
        self
    }

    /// No row is lifted while `on`: a menu is open. The press that opened it is still held then,
    /// and a hand that moves a little must not carry the row away under the menu.
    pub fn locked(mut self, on: bool) -> Self {
        self.locked = on;
        self
    }
}

#[derive(Default, Debug)]
enum Drag {
    #[default]
    Idle,
    Pressed {
        index: usize,
        at: Point,
    },
    Dragging {
        from: usize,
        /// Pointer y minus the row's top, at the press.
        grab: f32,
        y: f32,
        viewport: (f32, f32),
    },
}

#[derive(Default)]
struct State {
    drag: Drag,
}

impl<Message: Clone> Reorder<'_, Message> {
    fn ghost_top(&self, drag: &Drag) -> Option<(usize, f32)> {
        match drag {
            Drag::Dragging { from, grab, y, .. } => {
                let max = (self.count.saturating_sub(1)) as f32 * self.row;
                Some((*from, (y - grab).clamp(0.0, max)))
            }
            _ => None,
        }
    }
}

impl<Message: Clone> Widget<Message, iced::Theme, iced::Renderer> for Reorder<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn children(&self) -> Vec<Tree> {
        self.rows
            .iter()
            .chain(self.ghost.iter())
            .map(Tree::new)
            .collect()
    }

    fn diff(&self, tree: &mut Tree) {
        let all: Vec<&Element<'_, Message>> = self.rows.iter().chain(self.ghost.iter()).collect();
        tree.diff_children(&all);
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fixed(self.count as f32 * self.row))
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let width = limits.max().width;
        let row_limits =
            layout::Limits::new(Size::new(width, self.row), Size::new(width, self.row));
        let state_from = match &tree.state.downcast_ref::<State>().drag {
            Drag::Dragging { from, .. } => Some(*from),
            _ => None,
        };
        let first = self.first;
        let row = self.row;
        let mut nodes = Vec::with_capacity(self.rows.len() + 1);
        for (i, (child, t)) in self
            .rows
            .iter_mut()
            .zip(tree.children.iter_mut())
            .enumerate()
        {
            let node = child.as_widget_mut().layout(t, renderer, &row_limits);
            nodes.push(node.move_to(Point::new(0.0, (first + i) as f32 * row)));
        }
        if let Some(g) = self.ghost.as_mut() {
            let t = &mut tree.children[self.rows.len()];
            let node = g.as_widget_mut().layout(t, renderer, &row_limits);
            let y = state_from.unwrap_or(0) as f32 * row;
            nodes.push(node.move_to(Point::new(0.0, y)));
        }
        layout::Node::with_children(Size::new(width, self.count as f32 * row), nodes)
    }

    /// The rows in view, for what walks the widgets (focus, text lookups).
    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        let n = self.rows.len();
        for ((child, t), l) in self
            .rows
            .iter_mut()
            .zip(tree.children.iter_mut().take(n))
            .zip(layout.children())
        {
            child.as_widget_mut().operate(t, l, renderer, operation);
        }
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
        let bounds = layout.bounds();
        let state = tree.state.downcast_mut::<State>();
        let pos = cursor.land().position();
        let dragging = matches!(state.drag, Drag::Dragging { .. });
        if self.locked {
            state.drag = Drag::Idle;
        }
        // A ghost with no drag here: the list was closed in mid-drag, and this is a new one.
        if (dragging && self.locked) || (!dragging && self.ghost.is_some()) {
            shell.publish(self.on_cancel.clone());
        }
        match (&mut state.drag, event) {
            _ if self.locked => {}
            (Drag::Idle, Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))) => {
                if let Some(p) = cursor.position_over(bounds) {
                    if p.y >= viewport.y && p.y <= viewport.y + viewport.height {
                        let index = ((p.y - bounds.y) / self.row) as usize;
                        if index < self.count {
                            state.drag = Drag::Pressed { index, at: p };
                        }
                    }
                }
            }
            (Drag::Pressed { index, at }, Event::Mouse(mouse::Event::CursorMoved { .. })) => {
                if let Some(p) = pos {
                    if (p.y - at.y).abs() > THRESHOLD || (p.x - at.x).abs() > THRESHOLD {
                        let from = *index;
                        let grab = at.y - bounds.y - from as f32 * self.row;
                        state.drag = Drag::Dragging {
                            from,
                            grab,
                            y: p.y - bounds.y,
                            viewport: (
                                viewport.y - bounds.y,
                                viewport.y + viewport.height - bounds.y,
                            ),
                        };
                        shell.publish((self.on_start)(from));
                        shell.capture_event();
                        shell.request_redraw();
                        return;
                    }
                }
            }
            (
                Drag::Pressed { .. },
                Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
            ) => {
                state.drag = Drag::Idle;
            }
            (
                Drag::Dragging {
                    y, viewport: vp, ..
                },
                Event::Mouse(mouse::Event::CursorMoved { .. }),
            ) => {
                if let Some(p) = pos {
                    *y = p.y - bounds.y;
                }
                *vp = (
                    viewport.y - bounds.y,
                    viewport.y + viewport.height - bounds.y,
                );
                shell.capture_event();
                shell.request_redraw();
                return;
            }
            (
                Drag::Dragging {
                    y, viewport: vp, ..
                },
                Event::Window(iced::window::Event::RedrawRequested(_)),
            ) => {
                // Content y of the pointer moves while the list scrolls under it.
                if let Some(p) = pos {
                    *y = p.y - bounds.y;
                }
                *vp = (
                    viewport.y - bounds.y,
                    viewport.y + viewport.height - bounds.y,
                );
                let step = autoscroll(*y, vp.0, vp.1);
                if step != 0.0 {
                    shell.publish((self.on_scroll)(step));
                    shell.request_redraw();
                }
            }
            (
                Drag::Dragging { .. },
                Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
            ) => {
                // Let go beside the list (left or right of it): nothing moves. Above or below it
                // is the self-scroll band's way out, so the row still lands at that end.
                let beside = pos.is_some_and(|p| p.x < bounds.x || p.x > bounds.x + bounds.width);
                if let Some((from, top)) = self.ghost_top(&state.drag).filter(|_| !beside) {
                    let to = target(top, self.row, self.count);
                    if to != from {
                        shell.publish((self.on_drop)(from, to));
                    } else {
                        shell.publish(self.on_cancel.clone());
                    }
                } else {
                    shell.publish(self.on_cancel.clone());
                }
                state.drag = Drag::Idle;
                shell.capture_event();
                shell.request_redraw();
                return;
            }
            (
                Drag::Dragging { .. },
                Event::Keyboard(keyboard::Event::KeyPressed {
                    key: keyboard::Key::Named(keyboard::key::Named::Escape),
                    ..
                }),
            ) => {
                state.drag = Drag::Idle;
                shell.publish(self.on_cancel.clone());
                shell.capture_event();
                shell.request_redraw();
                return;
            }
            (Drag::Dragging { .. }, Event::Mouse(_)) => {
                shell.capture_event();
                return;
            }
            _ => {}
        }
        if matches!(state.drag, Drag::Dragging { .. }) {
            return;
        }
        let n = self.rows.len();
        for ((child, t), l) in self
            .rows
            .iter_mut()
            .zip(tree.children.iter_mut().take(n))
            .zip(layout.children())
        {
            child
                .as_widget_mut()
                .update(t, event, l, cursor, renderer, clipboard, shell, viewport);
            if shell.is_event_captured() {
                break;
            }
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
        if matches!(
            tree.state.downcast_ref::<State>().drag,
            Drag::Dragging { .. }
        ) {
            return mouse::Interaction::Grabbing;
        }
        self.rows
            .iter()
            .zip(&tree.children)
            .zip(layout.children())
            .map(|((c, t), l)| {
                c.as_widget()
                    .mouse_interaction(t, l, cursor, viewport, renderer)
            })
            .max()
            .unwrap_or_default()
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
        let state = tree.state.downcast_ref::<State>();
        let lifted = self.ghost_top(&state.drag);
        let to = lifted.map(|(from, top)| (from, target(top, self.row, self.count)));
        let cursor = if lifted.is_some() {
            mouse::Cursor::Unavailable
        } else {
            cursor
        };
        let n = self.rows.len();
        for (i, ((child, t), l)) in self
            .rows
            .iter()
            .zip(tree.children.iter().take(n))
            .zip(layout.children())
            .enumerate()
        {
            let g = self.first + i;
            let dy = match to {
                Some((from, _)) if from == g => continue,
                Some((from, to)) => shift(g, from, to, self.row),
                None => 0.0,
            };
            if !l.bounds().intersects(viewport) && dy == 0.0 {
                continue;
            }
            renderer.with_translation(Vector::new(0.0, dy), |r| {
                child
                    .as_widget()
                    .draw(t, r, theme, style, l, cursor, viewport);
            });
        }
        if let (Some((from, top)), Some(g)) = (lifted, self.ghost.as_ref()) {
            if let Some(l) = layout.children().nth(n) {
                let dy = top - from as f32 * self.row;
                renderer.with_layer(*viewport, |r| {
                    r.with_translation(Vector::new(0.0, dy), |r| {
                        r.fill_quad(
                            Quad {
                                bounds: l.bounds(),
                                border: Border {
                                    color: self.lift_border,
                                    width: 1.0,
                                    radius: self.radius.into(),
                                },
                                snap: true,
                                ..Quad::default()
                            },
                            self.lift,
                        );
                        g.as_widget()
                            .draw(&tree.children[n], r, theme, style, l, cursor, viewport);
                    });
                });
            }
        }
    }

    /// The rows' own overlays (their tooltips); none while a row is lifted.
    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, iced::Theme, iced::Renderer>> {
        if !matches!(tree.state.downcast_ref::<State>().drag, Drag::Idle) {
            return None;
        }
        // The rows come first in the tree and the layout; the ghost, last, is left out.
        overlay::from_children(
            &mut self.rows,
            tree,
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

impl<'a, Message: Clone + 'a> From<Reorder<'a, Message>> for Element<'a, Message> {
    fn from(r: Reorder<'a, Message>) -> Self {
        Element::new(r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_is_the_slot_under_the_rows_middle() {
        assert_eq!(target(0.0, 56.0, 10), 0);
        assert_eq!(target(27.0, 56.0, 10), 0);
        assert_eq!(target(28.0, 56.0, 10), 1);
        assert_eq!(target(56.0 * 4.0 + 10.0, 56.0, 10), 4);
        // Past the ends: the first and last slot.
        assert_eq!(target(-80.0, 56.0, 10), 0);
        assert_eq!(target(10_000.0, 56.0, 10), 9);
        assert_eq!(target(0.0, 56.0, 0), 0);
    }

    #[test]
    fn rows_between_slide_to_open_the_gap() {
        // Row 2 dragged down to slot 5: rows 3, 4, 5 move up one.
        let s: Vec<f32> = (0..8).map(|k| shift(k, 2, 5, 10.0)).collect();
        assert_eq!(s, [0.0, 0.0, 0.0, -10.0, -10.0, -10.0, 0.0, 0.0]);
        // Row 5 dragged up to slot 1: rows 1..=4 move down one.
        let s: Vec<f32> = (0..8).map(|k| shift(k, 5, 1, 10.0)).collect();
        assert_eq!(s, [0.0, 10.0, 10.0, 10.0, 10.0, 0.0, 0.0, 0.0]);
        // In place: nothing moves.
        assert!((0..8).all(|k| shift(k, 3, 3, 10.0) == 0.0));
    }

    #[test]
    fn the_drop_matches_the_players_move() {
        // MoveQueueItem { from, to }: remove at `from`, insert at `to`. What the user sees in the
        // gap must be what the queue becomes.
        let queue: Vec<usize> = (0..6).collect();
        for from in 0..6 {
            for to in 0..6 {
                let mut q = queue.clone();
                let x = q.remove(from);
                q.insert(to, x);
                // Shown order: every row k at k + shift/row, the lifted row at `to`.
                let mut shown = vec![usize::MAX; 6];
                for (k, &item) in queue.iter().enumerate() {
                    let slot = if k == from {
                        to
                    } else {
                        (k as f32 + shift(k, from, to, 1.0)) as usize
                    };
                    shown[slot] = item;
                }
                assert_eq!(shown, q, "from {from} to {to}");
            }
        }
    }

    #[test]
    fn autoscroll_near_the_edges() {
        assert_eq!(autoscroll(300.0, 0.0, 600.0), 0.0);
        assert!(autoscroll(5.0, 0.0, 600.0) < -10.0);
        assert!(autoscroll(595.0, 0.0, 600.0) > 10.0);
        assert_eq!(autoscroll(-50.0, 0.0, 600.0), -MAX_STEP);
        assert_eq!(autoscroll(900.0, 0.0, 600.0), MAX_STEP);
        // A view too short for edge bands does not scroll by itself.
        assert_eq!(autoscroll(5.0, 0.0, 100.0), 0.0);
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Said {
        Start(usize),
        Drop(usize, usize),
        Scroll,
        Cancel,
    }

    const ROW: f32 = 30.0;

    /// Three empty rows.
    fn three() -> Reorder<'static, Said> {
        let rows = (0..3).map(|_| iced::widget::Space::new().into()).collect();
        let scroll = |_| Said::Scroll;
        reorder(
            rows,
            0,
            3,
            ROW,
            Said::Start,
            Said::Drop,
            scroll,
            Said::Cancel,
        )
    }

    /// What `list` says to `event` with the pointer at `y`, in the state the lists before it left.
    fn hear(tree: &mut Tree, list: Reorder<'static, Said>, event: Event, y: f32) -> Vec<Said> {
        use iced::advanced::renderer::Headless;
        let r = iced::futures::executor::block_on(<iced::Renderer as Headless>::new(
            crate::theme::REGULAR,
            iced::Pixels(14.0),
            Some("tiny-skia"),
        ))
        .expect("the software renderer");
        let room = Size::new(100.0, 3.0 * ROW);
        let mut list: Element<'_, Said> = list.into();
        tree.diff(&list);
        let node = list
            .as_widget_mut()
            .layout(tree, &r, &layout::Limits::new(Size::ZERO, room));
        let mut said = Vec::new();
        let mut shell = Shell::new(&mut said);
        list.as_widget_mut().update(
            tree,
            &event,
            Layout::new(&node),
            mouse::Cursor::Available(Point::new(50.0, y)),
            &r,
            &mut iced::advanced::clipboard::Null,
            &mut shell,
            &Rectangle::with_size(room),
        );
        said
    }

    fn press() -> Event {
        Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
    }

    fn release() -> Event {
        Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
    }

    fn moved(y: f32) -> Event {
        let position = Point::new(50.0, y);
        Event::Mouse(mouse::Event::CursorMoved { position })
    }

    #[test]
    fn a_press_that_opened_a_menu_lifts_no_row() {
        // The gesture itself: a row lifted and dropped two rows down.
        let mut tree = Tree::empty();
        assert_eq!(hear(&mut tree, three(), press(), 15.0), []);
        assert_eq!(
            hear(&mut tree, three(), moved(25.0), 25.0),
            [Said::Start(0)]
        );
        assert_eq!(hear(&mut tree, three(), moved(75.0), 75.0), []);
        assert_eq!(
            hear(&mut tree, three(), release(), 75.0),
            [Said::Drop(0, 2)]
        );

        // The same with a menu open since the press; nor once it is closed, the button still held.
        let mut tree = Tree::empty();
        assert_eq!(hear(&mut tree, three(), press(), 15.0), []);
        let open = || three().locked(true);
        assert_eq!(hear(&mut tree, open(), moved(25.0), 25.0), []);
        assert_eq!(hear(&mut tree, open(), moved(75.0), 75.0), []);
        assert_eq!(hear(&mut tree, three(), moved(15.0), 15.0), []);
        assert_eq!(hear(&mut tree, three(), release(), 15.0), []);
    }

    #[test]
    fn a_menu_opened_in_mid_drag_puts_the_row_back() {
        let mut tree = Tree::empty();
        hear(&mut tree, three(), press(), 15.0);
        assert_eq!(
            hear(&mut tree, three(), moved(25.0), 25.0),
            [Said::Start(0)]
        );
        let open = || three().locked(true);
        assert_eq!(hear(&mut tree, open(), moved(75.0), 75.0), [Said::Cancel]);
        assert_eq!(hear(&mut tree, open(), release(), 75.0), []);
    }

    #[test]
    fn a_list_opened_again_lets_go_of_the_row_lifted_in_the_one_closed() {
        let lifted = || three().ghost(Some(iced::widget::Space::new().into()));
        let frame = || {
            let now = std::time::Instant::now();
            Event::Window(iced::window::Event::RedrawRequested(now))
        };
        let mut tree = Tree::empty();
        hear(&mut tree, three(), press(), 15.0);
        assert_eq!(
            hear(&mut tree, three(), moved(25.0), 25.0),
            [Said::Start(0)]
        );
        // The list the drag is in keeps it.
        assert_eq!(hear(&mut tree, lifted(), frame(), 25.0), []);
        // Another one knows nothing of it, and says so once: the row is no ghost then.
        let mut tree = Tree::empty();
        assert_eq!(hear(&mut tree, lifted(), frame(), 25.0), [Said::Cancel]);
        assert_eq!(hear(&mut tree, three(), frame(), 25.0), []);
    }
}
