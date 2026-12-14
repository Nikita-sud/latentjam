// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The map probe: can iced draw the Map page's cloud of points fast enough, and how? Not part of
//! the app; it settles a design risk before the map is ported.
//!
//! 10,000 or 50,000 points in deterministic clusters (colour per point, radius 2–4 px), wheel
//! zoom 1×–6× around the pointer, drag to pan, the nearest point within 6 px under the pointer
//! (a grid index), ~20 region labels as ordinary widgets on top, in the design's Map layout:
//! sidebar 220, canvas, a 320 px column on the right, the player bar under it.
//!
//! Two ways to draw the points:
//! - `quads`: every visible point is a renderer primitive each frame (a round quad) — what a
//!   canvas of retained geometry amounts to. (iced's own `canvas` feature would bring the lyon
//!   tessellator crates into the build, which the app does not take.)
//! - `image` (default): the points are rasterised here into one RGBA image at device pixels on a
//!   worker thread and shown as an image. During a gesture the last image is moved and scaled
//!   with the view; the worker draws the new view once no event came for `MAP_PROBE_SETTLE_MS`
//!   (default 120; 0 draws every view as fast as it can).
//!
//! ```sh
//! MAP_PROBE_MODE=image MAP_PROBE_N=50000 cargo run --release -p lj-ui --example map_probe
//! ```
//!
//! Once a second it prints to stderr what it did: frames drawn, the canvas's own draw time,
//! hit tests and their cost, renders and their time; and once, the time to the first picture.

use std::sync::mpsc as std_mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{self, Quad};
use iced::advanced::widget::{tree, Tree, Widget};
use iced::advanced::{image as adv_image, Clipboard, Shell};
use iced::futures::channel::mpsc;
use iced::widget::{column, container, image, row, stack, text, Space};
use iced::{
    mouse, window, Background, Border, Color, Element, Event, Length, Point, Rectangle, Size,
    Subscription, Task, Theme,
};

/// The world the points live in: a square of this side.
const WORLD: f32 = 1000.0;
/// Grid index cell (world units).
const CELL: f32 = 10.0;
const MAX_ZOOM: f32 = 6.0;
/// Hover reach in screen pixels.
const HIT_PX: f32 = 6.0;

const BG: Color = rgb(0x0B0B0B);
const CANVAS: Color = rgb(0x131313);
const LINE: Color = rgb(0x2E2E2E);
const ON: Color = rgb(0xF2F2F2);
const DIM: Color = rgb(0x9A9A9A);

const fn rgb(c: u32) -> Color {
    Color::from_rgb(
        ((c >> 16) & 0xFF) as f32 / 255.0,
        ((c >> 8) & 0xFF) as f32 / 255.0,
        (c & 0xFF) as f32 / 255.0,
    )
}

// ---------------------------------------------------------------------------------------------
// The points

/// xorshift64*: deterministic, no crate.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn unit(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32
    }

    fn gauss(&mut self) -> f32 {
        let u = self.unit().max(1e-7);
        let v = self.unit();
        (-2.0 * u.ln()).sqrt() * (std::f32::consts::TAU * v).cos()
    }
}

pub struct Region {
    pub name: String,
    pub x: f32,
    pub y: f32,
    pub color: [u8; 3],
}

pub struct Cloud {
    pub xs: Vec<f32>,
    pub ys: Vec<f32>,
    pub rs: Vec<f32>,
    pub colors: Vec<[u8; 3]>,
    pub region: Vec<u16>,
    pub regions: Vec<Region>,
    pub grid: Grid,
}

const NAMES: [&str; 20] = [
    "Night drive",
    "Brass and rain",
    "Coastline",
    "Kino",
    "City pop",
    "Delta blues",
    "Orchard",
    "Fieldnotes",
    "Gravity wells",
    "Harbour",
    "Long titles",
    "Midnight radio",
    "Velvet",
    "Static bloom",
    "Pollen",
    "Trade winds",
    "Glass towers",
    "Lagrange",
    "Hedgerow",
    "Saltwater",
];

const PALETTE: [u32; 10] = [
    0xE8613C, 0xE39B2D, 0xD9C23A, 0x5DBB63, 0x2FB4A6, 0x3E8EDE, 0x5B6CF0, 0x8B5CF6, 0xD45AA8,
    0xD8343F,
];

impl Cloud {
    /// `n` points in 20 clusters of different spread and weight; the same for the same `n`.
    pub fn new(n: usize) -> Cloud {
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
        let regions: Vec<Region> = NAMES
            .iter()
            .enumerate()
            .map(|(i, name)| {
                let c = PALETTE[i % PALETTE.len()];
                Region {
                    name: name.to_string(),
                    x: 90.0 + rng.unit() * (WORLD - 180.0),
                    y: 90.0 + rng.unit() * (WORLD - 180.0),
                    color: [(c >> 16) as u8, (c >> 8) as u8, c as u8],
                }
            })
            .collect();
        let spread: Vec<f32> = (0..regions.len())
            .map(|_| 18.0 + rng.unit() * 55.0)
            .collect();
        let weight: Vec<f32> = (0..regions.len()).map(|_| 0.3 + rng.unit()).collect();
        let total: f32 = weight.iter().sum();
        let mut cloud = Cloud {
            xs: Vec::with_capacity(n),
            ys: Vec::with_capacity(n),
            rs: Vec::with_capacity(n),
            colors: Vec::with_capacity(n),
            region: Vec::with_capacity(n),
            regions,
            grid: Grid::default(),
        };
        for _ in 0..n {
            let mut pick = rng.unit() * total;
            let mut k = 0;
            while k + 1 < weight.len() && pick > weight[k] {
                pick -= weight[k];
                k += 1;
            }
            let r = &cloud.regions[k];
            let x = (r.x + rng.gauss() * spread[k]).clamp(0.0, WORLD);
            let y = (r.y + rng.gauss() * spread[k]).clamp(0.0, WORLD);
            let jitter = |c: u8, j: f32| (c as f32 * (0.8 + 0.4 * j)).clamp(0.0, 255.0) as u8;
            let j = rng.unit();
            cloud.xs.push(x);
            cloud.ys.push(y);
            cloud.rs.push(2.0 + rng.unit() * 2.0);
            cloud.colors.push([
                jitter(r.color[0], j),
                jitter(r.color[1], j),
                jitter(r.color[2], j),
            ]);
            cloud.region.push(k as u16);
        }
        cloud.grid = Grid::new(&cloud.xs, &cloud.ys);
        cloud
    }

    pub fn len(&self) -> usize {
        self.xs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.xs.is_empty()
    }
}

/// A uniform grid over the world: the points of each cell, contiguous.
#[derive(Default)]
pub struct Grid {
    side: usize,
    starts: Vec<u32>,
    items: Vec<u32>,
}

impl Grid {
    pub fn new(xs: &[f32], ys: &[f32]) -> Grid {
        let side = (WORLD / CELL).ceil() as usize;
        let cell = |x: f32, y: f32| {
            let cx = ((x / CELL) as usize).min(side - 1);
            let cy = ((y / CELL) as usize).min(side - 1);
            cy * side + cx
        };
        let mut counts = vec![0u32; side * side + 1];
        for (&x, &y) in xs.iter().zip(ys) {
            counts[cell(x, y) + 1] += 1;
        }
        for i in 1..counts.len() {
            counts[i] += counts[i - 1];
        }
        let mut fill = counts.clone();
        let mut items = vec![0u32; xs.len()];
        for (i, (&x, &y)) in xs.iter().zip(ys).enumerate() {
            let c = cell(x, y);
            items[fill[c] as usize] = i as u32;
            fill[c] += 1;
        }
        Grid {
            side,
            starts: counts,
            items,
        }
    }

    /// The point nearest to (x, y) within `reach` (world units), if any.
    pub fn nearest(&self, xs: &[f32], ys: &[f32], x: f32, y: f32, reach: f32) -> Option<usize> {
        if self.side == 0 {
            return None;
        }
        let lo = |v: f32| (((v - reach) / CELL).floor().max(0.0) as usize).min(self.side - 1);
        let hi = |v: f32| (((v + reach) / CELL).floor().max(0.0) as usize).min(self.side - 1);
        let mut best: Option<(usize, f32)> = None;
        for cy in lo(y)..=hi(y) {
            for cx in lo(x)..=hi(x) {
                let c = cy * self.side + cx;
                for &i in &self.items[self.starts[c] as usize..self.starts[c + 1] as usize] {
                    let i = i as usize;
                    let d = (xs[i] - x).powi(2) + (ys[i] - y).powi(2);
                    if d <= reach * reach && best.is_none_or(|(_, b)| d < b) {
                        best = Some((i, d));
                    }
                }
            }
        }
        best.map(|(i, _)| i)
    }
}

// ---------------------------------------------------------------------------------------------
// The view and the rasteriser

/// What part of the world the canvas shows: its centre and the zoom (1 = the whole world fits).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub cx: f32,
    pub cy: f32,
    pub zoom: f32,
}

impl View {
    pub const HOME: View = View {
        cx: WORLD / 2.0,
        cy: WORLD / 2.0,
        zoom: 1.0,
    };

    /// Screen pixels per world unit for a canvas of `size` (logical).
    pub fn scale(&self, size: Size) -> f32 {
        size.width.min(size.height) / WORLD * 0.96 * self.zoom
    }

    pub fn to_screen(&self, size: Size, x: f32, y: f32) -> Point {
        let s = self.scale(size);
        Point::new(
            (x - self.cx) * s + size.width / 2.0,
            (y - self.cy) * s + size.height / 2.0,
        )
    }

    pub fn to_world(&self, size: Size, p: Point) -> (f32, f32) {
        let s = self.scale(size);
        (
            (p.x - size.width / 2.0) / s + self.cx,
            (p.y - size.height / 2.0) / s + self.cy,
        )
    }

    /// Zoom by `factor` keeping the world point under `at` (canvas-local) where it is.
    pub fn zoomed(&self, size: Size, at: Point, factor: f32) -> View {
        let (wx, wy) = self.to_world(size, at);
        let zoom = (self.zoom * factor).clamp(1.0, MAX_ZOOM);
        let mut v = View { zoom, ..*self };
        let s = v.scale(size);
        v.cx = wx - (at.x - size.width / 2.0) / s;
        v.cy = wy - (at.y - size.height / 2.0) / s;
        v
    }

    pub fn panned(&self, size: Size, dx: f32, dy: f32) -> View {
        let s = self.scale(size);
        View {
            cx: self.cx - dx / s,
            cy: self.cy - dy / s,
            ..*self
        }
    }
}

/// Points drawn into an opaque RGBA buffer of `w` × `h` device pixels over the canvas colour:
/// anti-aliased discs, 90 % opaque, later points over earlier ones.
pub fn rasterise(cloud: &Cloud, view: View, logical: Size, scale: f32, w: u32, h: u32) -> Vec<u8> {
    let bg = [0x13u8, 0x13, 0x13, 0xFF];
    let mut px: Vec<u8> = bg.repeat((w * h) as usize);
    let s = view.scale(logical) * scale;
    let (hw, hh) = (logical.width * scale / 2.0, logical.height * scale / 2.0);
    for i in 0..cloud.len() {
        let x = (cloud.xs[i] - view.cx) * s + hw;
        let y = (cloud.ys[i] - view.cy) * s + hh;
        let r = cloud.rs[i] * scale;
        if x + r < 0.0 || y + r < 0.0 || x - r > w as f32 || y - r > h as f32 {
            continue;
        }
        disc(&mut px, w, h, x, y, r, cloud.colors[i], 0.9);
    }
    px
}

/// One anti-aliased disc of radius `r` centred at (x, y), blended over `px`.
#[allow(clippy::too_many_arguments)]
pub fn disc(px: &mut [u8], w: u32, h: u32, x: f32, y: f32, r: f32, c: [u8; 3], a: f32) {
    let x0 = (x - r - 1.0).floor().max(0.0) as u32;
    let y0 = (y - r - 1.0).floor().max(0.0) as u32;
    let x1 = ((x + r + 1.0).ceil() as u32).min(w);
    let y1 = ((y + r + 1.0).ceil() as u32).min(h);
    for py in y0..y1 {
        let dy = py as f32 + 0.5 - y;
        let row = (py * w) as usize * 4;
        for qx in x0..x1 {
            let dx = qx as f32 + 0.5 - x;
            let cover = (r + 0.5 - (dx * dx + dy * dy).sqrt()).clamp(0.0, 1.0) * a;
            if cover <= 0.0 {
                continue;
            }
            let o = row + qx as usize * 4;
            for k in 0..3 {
                let d = px[o + k] as f32;
                px[o + k] = (d + (c[k] as f32 - d) * cover + 0.5) as u8;
            }
        }
    }
}

struct Request {
    id: u64,
    view: View,
    logical: Size,
    scale: f32,
}

#[derive(Clone, Debug)]
pub struct Picture {
    id: u64,
    handle: image::Handle,
    view: View,
    logical: Size,
    ms: f32,
}

/// The worker: takes the newest request once none came for `settle`, draws it, sends it back.
fn worker(
    cloud: Arc<Cloud>,
    settle: Duration,
    rx: std_mpsc::Receiver<Request>,
    tx: mpsc::UnboundedSender<Picture>,
) {
    while let Ok(mut req) = rx.recv() {
        loop {
            let next = if settle.is_zero() {
                rx.try_recv().map_err(|_| ())
            } else {
                rx.recv_timeout(settle).map_err(|_| ())
            };
            match next {
                Ok(r) => req = r,
                Err(()) => break,
            }
        }
        let t = Instant::now();
        let w = (req.logical.width * req.scale).round().max(1.0) as u32;
        let h = (req.logical.height * req.scale).round().max(1.0) as u32;
        let px = rasterise(&cloud, req.view, req.logical, req.scale, w, h);
        let ms = t.elapsed().as_secs_f32() * 1000.0;
        let pic = Picture {
            id: req.id,
            handle: image::Handle::from_rgba(w, h, px),
            view: req.view,
            logical: req.logical,
            ms,
        };
        if tx.unbounded_send(pic).is_err() {
            return;
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The window

#[derive(Clone, Copy, Debug, PartialEq)]
enum Mode {
    Quads,
    Image,
}

#[derive(Debug, Clone)]
enum Message {
    Size(Size),
    Wheel(Point, f32),
    Press(Point),
    Move(Point),
    Release,
    Leave,
    Picture(Picture),
    Scale(f32),
}

#[derive(Default)]
struct Stats {
    since: Option<Instant>,
    draws: u32,
    draw_us: f64,
    hits: u32,
    hit_us: f64,
    hit_max_us: f64,
    renders: u32,
    render_ms: f32,
}

struct Probe {
    mode: Mode,
    cloud: Arc<Cloud>,
    view: View,
    size: Size,
    scale: f32,
    drag: Option<Point>,
    hover: Option<usize>,
    pointer: Option<Point>,
    picture: Option<Picture>,
    requests: Option<std_mpsc::Sender<Request>>,
    next_id: u64,
    started: Instant,
    first_picture: std::cell::Cell<Option<f32>>,
    stats: std::cell::RefCell<Stats>,
    last_render_ms: f32,
}

impl Probe {
    fn boot() -> (Probe, Task<Message>) {
        let started = Instant::now();
        let n = std::env::var("MAP_PROBE_N")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(10_000);
        let mode = match std::env::var("MAP_PROBE_MODE").as_deref() {
            Ok("quads") => Mode::Quads,
            _ => Mode::Image,
        };
        let settle = Duration::from_millis(
            std::env::var("MAP_PROBE_SETTLE_MS")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(120),
        );
        let t = Instant::now();
        let cloud = Arc::new(Cloud::new(n));
        eprintln!(
            "[probe] {mode:?}, {n} points made and indexed in {:.1} ms",
            t.elapsed().as_secs_f32() * 1000.0
        );
        let (requests, task) = if mode == Mode::Image {
            let (req_tx, req_rx) = std_mpsc::channel();
            let (pic_tx, pic_rx) = mpsc::unbounded();
            let c = cloud.clone();
            std::thread::Builder::new()
                .name("map-raster".into())
                .spawn(move || worker(c, settle, req_rx, pic_tx))
                .expect("raster thread");
            (Some(req_tx), Task::run(pic_rx, Message::Picture))
        } else {
            (None, Task::none())
        };
        (
            Probe {
                mode,
                cloud,
                view: View::HOME,
                size: Size::ZERO,
                scale: 1.0,
                drag: None,
                hover: None,
                pointer: None,
                picture: None,
                requests,
                next_id: 0,
                started,
                first_picture: std::cell::Cell::new(None),
                stats: Default::default(),
                last_render_ms: 0.0,
            },
            task,
        )
    }

    fn request(&mut self) {
        if let Some(tx) = &self.requests {
            if self.size.width < 1.0 || self.size.height < 1.0 {
                return;
            }
            self.next_id += 1;
            let _ = tx.send(Request {
                id: self.next_id,
                view: self.view,
                logical: self.size,
                scale: self.scale,
            });
        }
    }

    fn hit(&mut self) {
        let Some(p) = self.pointer.filter(|_| self.drag.is_none()) else {
            self.hover = None;
            return;
        };
        let t = Instant::now();
        let (wx, wy) = self.view.to_world(self.size, p);
        let reach = HIT_PX / self.view.scale(self.size);
        self.hover = self
            .cloud
            .grid
            .nearest(&self.cloud.xs, &self.cloud.ys, wx, wy, reach);
        let us = t.elapsed().as_secs_f64() * 1e6;
        let mut s = self.stats.borrow_mut();
        s.hits += 1;
        s.hit_us += us;
        s.hit_max_us = s.hit_max_us.max(us);
    }

    fn update(&mut self, m: Message) -> Task<Message> {
        match m {
            Message::Size(s) => {
                if s != self.size {
                    self.size = s;
                    self.request();
                }
            }
            Message::Scale(s) => {
                self.scale = s;
                self.request();
            }
            Message::Wheel(at, lines) => {
                self.view = self.view.zoomed(self.size, at, 1.2f32.powf(lines));
                self.pointer = Some(at);
                self.request();
                self.hit();
            }
            Message::Press(at) => self.drag = Some(at),
            Message::Move(at) => {
                if let Some(from) = self.drag {
                    self.view = self.view.panned(self.size, at.x - from.x, at.y - from.y);
                    self.drag = Some(at);
                    self.request();
                }
                self.pointer = Some(at);
                self.hit();
            }
            Message::Release => {
                self.drag = None;
                self.hit();
            }
            Message::Leave => {
                self.pointer = None;
                self.hover = None;
            }
            Message::Picture(p) => {
                self.last_render_ms = p.ms;
                {
                    let mut s = self.stats.borrow_mut();
                    s.renders += 1;
                    s.render_ms += p.ms;
                }
                if self.picture.as_ref().is_none_or(|old| p.id > old.id) {
                    self.picture = Some(p);
                }
            }
        }
        Task::none()
    }

    fn subscription(&self) -> Subscription<Message> {
        iced::event::listen_with(|e, _, _| match e {
            Event::Window(window::Event::Rescaled(s)) => Some(Message::Scale(s)),
            _ => None,
        })
    }

    fn view(&self) -> Element<'_, Message> {
        let side = container(
            column![
                text("LatentJam").size(17).color(ON),
                text("Map probe").size(14).color(DIM),
            ]
            .spacing(8),
        )
        .padding(14)
        .width(Length::Fixed(220.0))
        .height(Length::Fill);
        let canvas = Map { probe: self };
        // Region labels: ordinary widgets placed over the canvas.
        let labels: Vec<(Point, Element<'_, Message>)> = self
            .cloud
            .regions
            .iter()
            .map(|r| {
                let at = self.view.to_screen(self.size, r.x, r.y);
                (
                    at,
                    container(text(r.name.clone()).size(12).color(ON))
                        .padding([2, 8])
                        .style(|_| container::Style {
                            background: Some(Background::Color(Color {
                                a: 0.6,
                                ..rgb(0x000000)
                            })),
                            border: Border {
                                radius: 8.0.into(),
                                ..Border::default()
                            },
                            ..Default::default()
                        })
                        .into(),
                )
            })
            .collect();
        let middle = stack![
            Element::new(canvas),
            Element::new(Place { children: labels })
        ]
        .width(Length::Fill)
        .height(Length::Fill);
        let hovered: Element<'_, Message> = match self.hover {
            Some(i) => {
                let r = &self.cloud.regions[self.cloud.region[i] as usize];
                column![
                    text(format!("Point {i}")).size(14).color(ON),
                    text(format!("{} · r {:.1}", r.name, self.cloud.rs[i]))
                        .size(13)
                        .color(DIM),
                ]
                .spacing(4)
                .into()
            }
            None => text("Scroll to zoom, drag to move.")
                .size(13)
                .color(DIM)
                .into(),
        };
        let mut legend = column![].spacing(6);
        for r in self.cloud.regions.iter().take(10) {
            legend = legend.push(
                row![
                    container(Space::new())
                        .width(10)
                        .height(10)
                        .style(move |_| container::Style {
                            background: Some(Background::Color(Color::from_rgb8(
                                r.color[0], r.color[1], r.color[2],
                            ))),
                            border: Border {
                                radius: 5.0.into(),
                                ..Border::default()
                            },
                            ..Default::default()
                        }),
                    text(r.name.clone()).size(13).color(DIM),
                ]
                .spacing(8)
                .align_y(iced::Alignment::Center),
            );
        }
        let right = container(
            column![
                text(format!(
                    "{} points · {:?} · zoom {:.2}×",
                    self.cloud.len(),
                    self.mode,
                    self.view.zoom
                ))
                .size(14)
                .color(ON),
                text(match self.first_picture.get() {
                    Some(ms) => format!(
                        "first picture {ms:.0} ms · last render {:.1} ms",
                        self.last_render_ms
                    ),
                    None => "drawing…".to_string(),
                })
                .size(12)
                .color(DIM),
                legend,
                hovered,
            ]
            .spacing(18),
        )
        .padding(18)
        .width(Length::Fixed(320.0))
        .height(Length::Fill);
        let vline = || {
            container(Space::new())
                .width(1)
                .height(Length::Fill)
                .style(|_| container::Style {
                    background: Some(Background::Color(LINE)),
                    ..Default::default()
                })
        };
        let bar = container(text("Nothing playing").size(14).color(DIM))
            .padding([0, 16])
            .center_y(Length::Fixed(88.0))
            .width(Length::Fill)
            .style(|_| container::Style {
                background: Some(Background::Color(rgb(0x1B1B1B))),
                ..Default::default()
            });
        column![
            row![side, vline(), middle, vline(), right].height(Length::Fill),
            bar
        ]
        .into()
    }
}

/// The canvas: the points (as quads or as the worker's picture), the hovered point's ring, and
/// the pointer's events.
struct Map<'a> {
    probe: &'a Probe,
}

#[derive(Default)]
struct MapState {
    size: Option<Size>,
    inside: bool,
}

impl Widget<Message, Theme, iced::Renderer> for Map<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<MapState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(MapState::default())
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
        let state = tree.state.downcast_mut::<MapState>();
        if state.size != Some(b.size()) {
            state.size = Some(b.size());
            shell.publish(Message::Size(b.size()));
        }
        let local = cursor.position_in(b);
        match event {
            Event::Mouse(mouse::Event::WheelScrolled { delta }) => {
                if let Some(at) = local {
                    let lines = match delta {
                        mouse::ScrollDelta::Lines { y, .. } => *y,
                        mouse::ScrollDelta::Pixels { y, .. } => *y / 60.0,
                    };
                    shell.publish(Message::Wheel(at, lines));
                    shell.capture_event();
                }
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                if let Some(at) = local {
                    shell.publish(Message::Press(at));
                    shell.capture_event();
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                if self.probe.drag.is_some() {
                    shell.publish(Message::Release);
                }
            }
            Event::Mouse(mouse::Event::CursorMoved { position }) => {
                if self.probe.drag.is_some() {
                    shell.publish(Message::Move(*position - (b.position() - Point::ORIGIN)));
                } else if let Some(at) = local {
                    state.inside = true;
                    shell.publish(Message::Move(at));
                } else if state.inside {
                    state.inside = false;
                    shell.publish(Message::Leave);
                }
            }
            _ => {}
        }
    }

    fn mouse_interaction(
        &self,
        _tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        if self.probe.drag.is_some() {
            mouse::Interaction::Grabbing
        } else if cursor.is_over(layout.bounds()) {
            mouse::Interaction::Grab
        } else {
            mouse::Interaction::None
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
        use iced::advanced::Renderer as _;
        let t = Instant::now();
        let b = layout.bounds();
        let p = self.probe;
        let size = b.size();
        let mut drew_points = false;
        renderer.fill_quad(
            Quad {
                bounds: b,
                ..Quad::default()
            },
            CANVAS,
        );
        match p.mode {
            Mode::Quads => {
                let s = p.view.scale(size);
                let (hw, hh) = (size.width / 2.0, size.height / 2.0);
                let c = &p.cloud;
                for i in 0..c.len() {
                    let x = (c.xs[i] - p.view.cx) * s + hw;
                    let y = (c.ys[i] - p.view.cy) * s + hh;
                    let r = c.rs[i];
                    if x + r < 0.0 || y + r < 0.0 || x - r > size.width || y - r > size.height {
                        continue;
                    }
                    let [cr, cg, cb] = c.colors[i];
                    renderer.fill_quad(
                        Quad {
                            bounds: Rectangle::new(
                                Point::new(b.x + x - r, b.y + y - r),
                                Size::new(2.0 * r, 2.0 * r),
                            ),
                            border: Border {
                                radius: r.into(),
                                ..Border::default()
                            },
                            snap: false,
                            ..Quad::default()
                        },
                        Color::from_rgba8(cr, cg, cb, 0.9),
                    );
                }
                drew_points = true;
            }
            Mode::Image => {
                if let Some(pic) = &p.picture {
                    // Where the picture's world rectangle is in the current view.
                    let (wx0, wy0) = pic.view.to_world(pic.logical, Point::ORIGIN);
                    let (wx1, wy1) = pic.view.to_world(
                        pic.logical,
                        Point::new(pic.logical.width, pic.logical.height),
                    );
                    let a = p.view.to_screen(size, wx0, wy0);
                    let z = p.view.to_screen(size, wx1, wy1);
                    let exact = pic.view == p.view && pic.logical == size;
                    let dest = if exact {
                        b
                    } else {
                        Rectangle::new(
                            Point::new(b.x + a.x, b.y + a.y),
                            Size::new(z.x - a.x, z.y - a.y),
                        )
                    };
                    renderer.with_layer(b, |renderer| {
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
                            dest,
                            b,
                        );
                    });
                    drew_points = true;
                }
            }
        }
        if let Some(i) = p.hover {
            let c = &p.cloud;
            let at = p.view.to_screen(size, c.xs[i], c.ys[i]);
            let r = c.rs[i] + 4.0;
            renderer.fill_quad(
                Quad {
                    bounds: Rectangle::new(
                        Point::new(b.x + at.x - r, b.y + at.y - r),
                        Size::new(2.0 * r, 2.0 * r),
                    ),
                    border: Border {
                        radius: r.into(),
                        width: 2.0,
                        color: ON,
                    },
                    snap: false,
                    ..Quad::default()
                },
                Color::TRANSPARENT,
            );
        }
        let us = t.elapsed().as_secs_f64() * 1e6;
        let mut s = p.stats.borrow_mut();
        s.draws += 1;
        s.draw_us += us;
        if drew_points && p.first_picture.get().is_none() {
            // Once, at the first frame with points (the window shows it on present).
            let ms = p.started.elapsed().as_secs_f32() * 1000.0;
            p.first_picture.set(Some(ms));
            eprintln!("[probe] first picture: {ms:.0} ms after start");
        }
        let now = Instant::now();
        let since = *s.since.get_or_insert(now);
        if now.duration_since(since) >= Duration::from_secs(1) {
            eprintln!(
                "[probe] {} draws, canvas {:.0} µs/draw, {} hit tests {:.1} µs avg {:.1} max, {} renders {:.1} ms avg",
                s.draws,
                s.draw_us / s.draws.max(1) as f64,
                s.hits,
                s.hit_us / s.hits.max(1) as f64,
                s.hit_max_us,
                s.renders,
                s.render_ms / s.renders.max(1) as f32,
            );
            *s = Stats {
                since: Some(now),
                ..Stats::default()
            };
        }
    }
}

/// Children at absolute positions (canvas-local), centred on their point.
struct Place<'a> {
    children: Vec<(Point, Element<'a, Message>)>,
}

impl Widget<Message, Theme, iced::Renderer> for Place<'_> {
    fn children(&self) -> Vec<Tree> {
        self.children.iter().map(|(_, e)| Tree::new(e)).collect()
    }

    fn diff(&self, tree: &mut Tree) {
        let els: Vec<&Element<'_, Message>> = self.children.iter().map(|(_, e)| e).collect();
        tree.diff_children(&els);
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let max = limits.max();
        let loose = layout::Limits::new(Size::ZERO, max);
        let nodes = self
            .children
            .iter_mut()
            .zip(&mut tree.children)
            .map(|((at, e), t)| {
                let n = e.as_widget_mut().layout(t, renderer, &loose);
                let s = n.size();
                n.move_to(Point::new(at.x - s.width / 2.0, at.y - s.height / 2.0))
            })
            .collect();
        layout::Node::with_children(max, nodes)
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        use iced::advanced::Renderer as _;
        let Some(clip) = layout.bounds().intersection(viewport) else {
            return;
        };
        // Labels near the edge are cut at the canvas, pill and text alike.
        renderer.with_layer(clip, |renderer| {
            for (((_, e), t), l) in self
                .children
                .iter()
                .zip(&tree.children)
                .zip(layout.children())
            {
                if l.bounds().intersects(&clip) {
                    e.as_widget()
                        .draw(t, renderer, theme, style, l, cursor, &clip);
                }
            }
        });
    }
}

fn main() -> iced::Result {
    iced::application(Probe::boot, Probe::update, Probe::view)
        .title(|_: &Probe| "LatentJam map probe".to_string())
        .subscription(Probe::subscription)
        .font(include_bytes!("../assets/fonts/Roboto-wdth-wght.ttf").as_slice())
        .default_font(iced::Font::with_name("Roboto"))
        .theme(|_: &Probe| {
            Theme::custom(
                "probe".to_string(),
                iced::theme::Palette {
                    background: BG,
                    text: ON,
                    primary: ON,
                    success: ON,
                    warning: ON,
                    danger: ON,
                },
            )
        })
        .window(window::Settings {
            size: Size::new(1280.0, 800.0),
            ..window::Settings::default()
        })
        .run()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cloud_is_the_same_every_time() {
        let a = Cloud::new(2_000);
        let b = Cloud::new(2_000);
        assert_eq!(a.xs, b.xs);
        assert_eq!(a.colors, b.colors);
        assert!(a.rs.iter().all(|r| (2.0..=4.0).contains(r)));
        assert!(a.xs.iter().chain(&a.ys).all(|v| (0.0..=WORLD).contains(v)));
    }

    #[test]
    fn the_grid_finds_what_a_full_scan_finds() {
        let c = Cloud::new(5_000);
        let mut rng = Rng(42);
        for _ in 0..500 {
            let (x, y) = (rng.unit() * WORLD, rng.unit() * WORLD);
            let reach = 1.0 + rng.unit() * 12.0;
            let scan = (0..c.len())
                .map(|i| (i, (c.xs[i] - x).powi(2) + (c.ys[i] - y).powi(2)))
                .filter(|&(_, d)| d <= reach * reach)
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(i, _)| i);
            assert_eq!(c.grid.nearest(&c.xs, &c.ys, x, y, reach), scan);
        }
    }

    #[test]
    fn zoom_keeps_the_point_under_the_pointer() {
        let size = Size::new(738.0, 711.0);
        let at = Point::new(200.0, 150.0);
        let before = View::HOME.to_world(size, at);
        let v = View::HOME.zoomed(size, at, 2.5);
        let after = v.to_world(size, at);
        assert!((before.0 - after.0).abs() < 1e-3 && (before.1 - after.1).abs() < 1e-3);
        assert_eq!(View::HOME.zoomed(size, at, 100.0).zoom, MAX_ZOOM);
        assert_eq!(View::HOME.zoomed(size, at, 0.1).zoom, 1.0);
    }

    #[test]
    fn a_disc_covers_its_area() {
        let (w, h) = (20u32, 20u32);
        let mut px = vec![0u8; (w * h * 4) as usize];
        disc(&mut px, w, h, 10.0, 10.0, 3.0, [255, 255, 255], 1.0);
        let lit: f32 = px.chunks(4).map(|p| p[0] as f32 / 255.0).sum();
        // π r² ≈ 28.3: the anti-aliased edge keeps the area within a pixel or two.
        assert!((lit - std::f32::consts::PI * 9.0).abs() < 2.0, "{lit}");
        // Off the edges: clipped, no panic.
        disc(&mut px, w, h, -2.0, 19.5, 4.0, [255, 0, 0], 1.0);
    }
}
