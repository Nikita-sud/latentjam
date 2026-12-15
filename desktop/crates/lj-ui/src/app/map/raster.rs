// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The dots as one picture. Drawing thousands of dots as renderer shapes every frame costs the
//! CPU renderer a frame's time; one picture costs any renderer next to nothing. So the dots are
//! drawn here, at device pixels, into a transparent picture that the canvas shows; while the
//! view moves the canvas moves and scales the last picture with it, and a worker thread draws
//! the new view once the movement rests (the newest view wins, older requests are dropped).
//! The picture is drawn again only when something it shows changes: the map, the lens, the
//! selected region, the colours, the canvas or the view. Nothing here runs while the map is
//! still.

use std::sync::mpsc as std_mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use iced::futures::channel::mpsc;
use iced::widget::image::Handle;
use iced::Color;

use super::labels::Rect;
use super::lens::{self, MapInk, MapLens, RAMP_STEPS};
use super::page::MapModel;
use super::view::{Plot, Viewport};

/// How much more than the canvas a zoomed picture covers on each side (a share of the canvas),
/// so a short pan shows dots at once rather than an empty edge until the next picture.
const OVERSCAN: f32 = 0.2;

/// Neutral, accent, the cool ramp, the warm ramp: straight RGBA.
pub type Palette = [[f32; 4]; 2 + 2 * RAMP_STEPS as usize];

/// `rampAlphas` over the accent and the error colour, under the neutral ink and the accent.
pub fn palette(neutral: Color, accent: Color, warm: Color) -> Palette {
    let mut p = [[0.0; 4]; 2 + 2 * RAMP_STEPS as usize];
    let c = |c: Color, a: f32| [c.r, c.g, c.b, c.a * a];
    p[0] = c(neutral, 1.0);
    p[1] = c(accent, 1.0);
    for s in 0..RAMP_STEPS {
        p[2 + s as usize] = c(accent, lens::ramp_alpha(s));
        p[2 + (RAMP_STEPS + s) as usize] = c(warm, lens::ramp_alpha(s));
    }
    p
}

fn palette_index(ink: MapInk) -> usize {
    match ink {
        MapInk::Neutral => 0,
        MapInk::Accent => 1,
        MapInk::Ramp(s) => 2 + s as usize,
        MapInk::WarmRamp(s) => 2 + (RAMP_STEPS + s) as usize,
    }
}

/// A small library still reads as a map: its dots are larger (MapTab.kt's `sizeScale`).
pub fn size_scale(dots: usize) -> f32 {
    if dots < 80 {
        1.45
    } else {
        1.0
    }
}

/// Everything a picture shows, compared to tell whether the one at hand is current.
#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    /// The page's serial.
    pub model: u64,
    pub lens: MapLens,
    pub selected: i32,
    pub palette: Palette,
    pub plot: Plot,
    pub scale: f32,
}

/// One picture to draw.
#[derive(Clone)]
pub struct Job {
    pub id: u64,
    pub model: Arc<MapModel>,
    pub look: Look,
    pub view: Viewport,
    /// Wait this long for a newer request before drawing (a wheel has no "end").
    pub settle: Duration,
}

impl std::fmt::Debug for Job {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Job({})", self.id)
    }
}

/// A drawn picture: what it shows and where (canvas pixels, for the view it was drawn for).
#[derive(Clone, Debug)]
pub struct Picture {
    pub id: u64,
    pub handle: Handle,
    pub look: Look,
    pub view: Viewport,
    pub area: Rect,
    pub ms: f32,
}

/// The part of the canvas a picture for `view` covers: the canvas, and around it when zoomed
/// in, as far as the map goes.
pub fn area(plot: &Plot, view: Viewport) -> Rect {
    let canvas = Rect::new(0.0, 0.0, plot.width, plot.height);
    if view.zoom <= 1.0 {
        return canvas;
    }
    let f = plot.frame(view);
    let map = Rect {
        left: f.pan_x,
        top: f.pan_y,
        right: f.pan_x + f.width * f.zoom,
        bottom: f.pan_y + f.height * f.zoom,
    }
    .inflate(8.0);
    let wide = canvas.inflate(OVERSCAN * plot.width.max(plot.height));
    Rect {
        left: wide.left.max(map.left.min(0.0)),
        top: wide.top.max(map.top.min(0.0)),
        right: wide.right.min(map.right.max(plot.width)),
        bottom: wide.bottom.min(map.bottom.max(plot.height)),
    }
}

/// The dots of `model` for `look` and `view` over `area`, straight RGBA at `look.scale`
/// device pixels per canvas pixel; also the picture's size.
pub fn rasterise(model: &MapModel, look: &Look, view: Viewport, area: Rect) -> (u32, u32, Vec<u8>) {
    let s = look.scale.max(0.25);
    let w = (area.width() * s).round().max(1.0) as u32;
    let h = (area.height() * s).round().max(1.0) as u32;
    let mut px = vec![0u8; (w as usize) * (h as usize) * 4];
    let frame = look.plot.frame(view);
    let scale = size_scale(model.dots.len());
    let max_plays = model.listening.max_plays;
    let selected = look.selected;
    let pad = 3.0 * 1.45 * scale + 1.0;
    let candidates = model.geometry.index.visible_in(
        [area.left, area.top, area.right, area.bottom],
        frame.width,
        frame.height,
        frame.zoom,
        frame.pan_x,
        frame.pan_y,
        pad,
    );
    // Neutral dots first, the coloured ones over them: an accent under a grey crowd reads as
    // grey. Each pass keeps the map's own order.
    for coloured in [false, true] {
        for &i in candidates.iter() {
            let dot = &model.dots[i as usize];
            let ink = lens::ink(look.lens, dot, selected, max_plays);
            if (ink != MapInk::Neutral) != coloured {
                continue;
            }
            let (x, y) = frame.point(dot.x, dot.y);
            let r = lens::radius(look.lens, dot, selected) * scale * s;
            disc(
                &mut px,
                w,
                h,
                (x - area.left) * s,
                (y - area.top) * s,
                r,
                look.palette[palette_index(ink)],
            );
        }
    }
    unpremultiply(&mut px);
    (w, h, px)
}

/// One anti-aliased disc, composited over premultiplied `px`.
fn disc(px: &mut [u8], w: u32, h: u32, x: f32, y: f32, r: f32, c: [f32; 4]) {
    if !(x.is_finite() && y.is_finite()) || x + r < 0.0 || y + r < 0.0 {
        return;
    }
    let x0 = (x - r - 1.0).floor().max(0.0) as u32;
    let y0 = (y - r - 1.0).floor().max(0.0) as u32;
    let x1 = ((x + r + 1.0).ceil().max(0.0) as u32).min(w);
    let y1 = ((y + r + 1.0).ceil().max(0.0) as u32).min(h);
    let (cr, cg, cb) = (c[0] * 255.0, c[1] * 255.0, c[2] * 255.0);
    for py in y0..y1 {
        let dy = py as f32 + 0.5 - y;
        let row = (py as usize) * (w as usize) * 4;
        for qx in x0..x1 {
            let dx = qx as f32 + 0.5 - x;
            let cover = (r + 0.5 - (dx * dx + dy * dy).sqrt()).clamp(0.0, 1.0) * c[3];
            if cover <= 0.0 {
                continue;
            }
            let o = row + qx as usize * 4;
            let keep = 1.0 - cover;
            px[o] = (cr * cover + px[o] as f32 * keep + 0.5) as u8;
            px[o + 1] = (cg * cover + px[o + 1] as f32 * keep + 0.5) as u8;
            px[o + 2] = (cb * cover + px[o + 2] as f32 * keep + 0.5) as u8;
            px[o + 3] = (255.0 * cover + px[o + 3] as f32 * keep + 0.5) as u8;
        }
    }
}

/// Premultiplied to straight alpha, which both renderers take.
fn unpremultiply(px: &mut [u8]) {
    for p in px.as_chunks_mut::<4>().0 {
        let a = p[3];
        if a != 0 && a != 255 {
            let f = 255.0 / a as f32;
            p[0] = (p[0] as f32 * f).min(255.0) as u8;
            p[1] = (p[1] as f32 * f).min(255.0) as u8;
            p[2] = (p[2] as f32 * f).min(255.0) as u8;
        }
    }
}

/// Draws `job` now (on the calling thread).
pub fn draw(job: &Job) -> Picture {
    let t = Instant::now();
    let area = area(&job.look.plot, job.view);
    let (w, h, px) = rasterise(&job.model, &job.look, job.view, area);
    let handle = Handle::from_rgba(w, h, px);
    Picture {
        id: job.id,
        handle,
        look: job.look.clone(),
        view: job.view,
        area,
        ms: t.elapsed().as_secs_f32() * 1000.0,
    }
}

/// The worker's end of the window: send jobs, receive pictures.
pub struct Worker {
    jobs: std_mpsc::Sender<Job>,
}

impl std::fmt::Debug for Worker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Worker")
    }
}

impl Worker {
    /// Starts the thread; its pictures come out of the receiver. The thread ends when the
    /// worker is dropped or the receiver is.
    pub fn start() -> (Worker, mpsc::UnboundedReceiver<Picture>) {
        let (jobs, rx) = std_mpsc::channel::<Job>();
        let (tx, pictures) = mpsc::unbounded();
        let spawned = std::thread::Builder::new()
            .name("map-picture".into())
            .spawn(move || run(rx, tx));
        if let Err(e) = spawned {
            eprintln!("[map] cannot start the picture thread: {e}");
        }
        (Worker { jobs }, pictures)
    }

    /// Asks for a picture; false when the thread is gone.
    pub fn send(&self, job: Job) -> bool {
        self.jobs.send(job).is_ok()
    }
}

fn run(rx: std_mpsc::Receiver<Job>, tx: mpsc::UnboundedSender<Picture>) {
    crate::prio::lower_this_thread();
    while let Ok(mut job) = rx.recv() {
        // The newest request wins; a settling one waits for the movement to rest.
        loop {
            let next = if job.settle.is_zero() {
                rx.try_recv().ok()
            } else {
                rx.recv_timeout(job.settle).ok()
            };
            match next {
                Some(newer) => job = newer,
                None => break,
            }
        }
        let picture = draw(&job);
        drop(job);
        if tx.unbounded_send(picture).is_err() {
            return;
        }
    }
}
