// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The seek line and clock (the player bar's, the big player's) drawn by the processor and handed to the system's
//! compositor, so that steady playing gives the GPU no work (macOS).
//!
//! Apple's graphics driver keeps a block of some 300 MB for about a second after any work it is
//! given. While music plays the only thing on screen that moves is the seek line and the clock,
//! twice a second, which kept the block for as long as music played. So on macOS that part of the
//! bar is a picture in a layer of its own (`lj_platform::set_window_patch`): the window keeps the
//! place and the mouse (the [`Hole`](crate::ui::widgets::hole::Hole) widget) but paints nothing
//! there, and the player's thread redraws the picture itself for every steady report, with no
//! message to the window and no frame. Anything else (another track, pause, a seek, the pointer,
//! a resize) goes through the window as before, and the picture is drawn again from what the
//! window then shows.
//!
//! `LATENTJAM_PATCH=under|over|off` picks the way (macOS only; elsewhere it is always off):
//! - `under` (the default): the picture lies under the window's drawing, which leaves a hole for
//!   it; menus, hints and dialogs the window draws over the place cover it by themselves.
//! - `over`: the picture lies over the window; it is taken away while a menu, dialog or note is
//!   open, and the window draws the bar itself then.
//! - `off`: the window draws everything, as before.

pub mod picture;

use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use iced::{Color, Rectangle};

use crate::strings as s;
use crate::theme::Type;
use picture::{Blend, Label, Line, Painter, Picture, Spec};

/// How the seek line and the clock reach the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// The window draws them (every system but macOS; `LATENTJAM_PATCH=off`).
    Off,
    /// A picture under the window's drawing, seen through a hole in it.
    Under,
    /// A picture over the window's drawing.
    Over,
}

impl Mode {
    /// The mode for this system and these settings: `LATENTJAM_PATCH`, and `ICED_BACKEND` (the
    /// software renderer hands macOS opaque pictures, so a hole in them shows nothing).
    pub fn pick(macos: bool, patch: Option<&str>, backend: Option<&str>) -> Mode {
        if !macos {
            return Mode::Off;
        }
        let software = backend.is_some_and(|b| b.contains("tiny"));
        match patch.map(str::trim) {
            Some("off") => Mode::Off,
            Some("over") => Mode::Over,
            _ if software => Mode::Over,
            _ => Mode::Under,
        }
    }

    /// The mode of this run, read once.
    pub fn get() -> Mode {
        static MODE: OnceLock<Mode> = OnceLock::new();
        *MODE.get_or_init(|| {
            let patch = std::env::var("LATENTJAM_PATCH").ok();
            let backend = std::env::var("ICED_BACKEND").ok();
            Mode::pick(
                cfg!(target_os = "macos"),
                patch.as_deref(),
                backend.as_deref(),
            )
        })
    }
}

/// Which bar shape the hole is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Position, seek line, length (or time left).
    Wide,
    /// The narrow bar's thin progress line.
    Narrow,
    /// The big player: the seek line, and under it the position and the length.
    Big,
}

/// What the picture shows, as the window last built it (everything but the position).
#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    pub kind: Kind,
    pub scale: f32,
    /// The bar's surface, the played rail and the handle, the rest of the rail, the clock.
    pub fill: Color,
    pub on: Color,
    pub on22: Color,
    pub dim: Color,
    pub caption: Type,
    /// The track's length as the bar counts it (the player's word, else the tags').
    pub duration_ms: i64,
    /// Where the seek line is held while it is dragged.
    pub seeking: Option<f32>,
    /// The right label shows the time left.
    pub remaining: bool,
    /// The slider's handle is drawn.
    pub handle: bool,
    /// The picture is only laid when its place starts at or under this height of the window
    /// (above it the surface is not one colour: the big player's cloud).
    pub below: f32,
    /// The position the window knows (used until the player reports one).
    pub position_ms: i64,
}

/// Where the parts of the time row lie, in window points, as the layout placed them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Geometry {
    Wide {
        /// The 44 px box the position is right-aligned in, and its text's top.
        left: Rectangle,
        /// The slider.
        line: Rectangle,
        /// The left edge of the length's text, and its top.
        right_x: f32,
        text_y: f32,
    },
    Narrow {
        line: Rectangle,
    },
    Big {
        /// The slider.
        line: Rectangle,
        /// The left edges of the position's text and of the length's, and their top.
        left_x: f32,
        right_x: f32,
        text_y: f32,
    },
}

/// The hole as the last frame placed it.
#[derive(Clone, Debug, PartialEq)]
pub struct Placed {
    pub area: Rectangle,
    pub geometry: Geometry,
    pub look: Look,
}

/// The picture for `placed` at `position_ms`.
pub fn spec(placed: &Placed, position_ms: i64, blend: Blend) -> Spec {
    let look = &placed.look;
    let area = picture::snapped(placed.area, look.scale);
    let dur = look.duration_ms;
    match placed.geometry {
        Geometry::Wide {
            left,
            line,
            right_x,
            text_y,
        } => {
            // As `views::bar::time_row` and `views::bar::seek` work them out.
            let pos = look.seeking.map(|v| v as i64).unwrap_or(position_ms);
            let right = if look.remaining && dur > 0 {
                format!("\u{2212}{}", s::time(dur - pos))
            } else {
                s::time(dur)
            };
            let max = dur.max(1) as f32;
            let value = look.seeking.unwrap_or(position_ms as f32).clamp(0.0, max);
            let label = |text: String, x: f32, right: bool| Label {
                text,
                x,
                right,
                y: text_y,
                color: look.dim,
                size: look.caption.size,
                line_height: look.caption.line,
            };
            Spec {
                scale: look.scale,
                area,
                fill: look.fill,
                line: Line::Slider {
                    rect: line,
                    value,
                    max,
                    on: look.on,
                    off: look.on22,
                    rail: crate::views::SEEK_RAIL,
                    handle: if look.handle {
                        crate::views::SEEK_HANDLE
                    } else {
                        0.0
                    },
                    handle_color: look.on,
                },
                labels: vec![
                    label(s::time(pos), left.x + left.width, true),
                    label(right, right_x, false),
                ],
                blend,
            }
        }
        Geometry::Big {
            line,
            left_x,
            right_x,
            text_y,
        } => {
            // As `views::big::view` works them out.
            let pos = look.seeking.map(|v| v as i64).unwrap_or(position_ms);
            let right = if look.remaining && dur > 0 {
                format!("\u{2212}{}", s::time(dur - pos))
            } else {
                s::time(dur)
            };
            let max = dur.max(1) as f32;
            let value = look.seeking.unwrap_or(position_ms as f32).clamp(0.0, max);
            let label = |text: String, x: f32| Label {
                text,
                x,
                right: false,
                y: text_y,
                color: look.dim,
                size: look.caption.size,
                line_height: look.caption.line,
            };
            Spec {
                scale: look.scale,
                area,
                fill: look.fill,
                line: Line::Slider {
                    rect: line,
                    value,
                    max,
                    on: look.on,
                    off: look.on22,
                    rail: crate::views::SEEK_RAIL,
                    handle: if look.handle {
                        crate::views::SEEK_HANDLE
                    } else {
                        0.0
                    },
                    handle_color: look.on,
                },
                labels: vec![label(s::time(pos), left_x), label(right, right_x)],
                blend,
            }
        }
        Geometry::Narrow { line } => {
            let done = (position_ms as f32 / dur.max(1) as f32).clamp(0.0, 1.0);
            Spec {
                scale: look.scale,
                area,
                fill: look.fill,
                line: Line::Split {
                    rect: line,
                    done: (done * 1000.0).round() as u16,
                    on: look.on,
                    off: look.on22,
                },
                labels: Vec::new(),
                blend,
            }
        }
    }
}

/// The positions around `position_ms` between which the line being sung stays the same, for
/// lines starting at `times` (in any order): from the newest start reached to the next one.
pub fn quiet(times: impl Iterator<Item = i64>, position_ms: i64) -> (i64, i64) {
    times.fold((i64::MIN, i64::MAX), |(from, until), t| {
        if t <= position_ms {
            (from.max(t), until)
        } else {
            (from, until.min(t))
        }
    })
}

/// What happens to one report of the player.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    /// Nothing: the window is not seen, or a calm window waits.
    Drop,
    /// Only the picture is drawn again, on the player's thread.
    Patch,
    /// The window gets it (and draws a frame).
    Update,
}

struct Inner {
    placed: Option<Placed>,
    /// The last picture handed over, to skip drawing the same one again.
    last: Option<Spec>,
}

/// The picture's state, shared by the window and the player's thread.
pub struct Shared {
    mode: Mode,
    /// The window's raw id once known (0 before).
    raw: AtomicU64,
    /// The picture is on screen and steady reports may go to it alone.
    live: AtomicBool,
    /// The newest position the player reported (`i64::MIN`: none yet).
    latest: AtomicI64,
    /// The positions between which nothing in the window but the picture follows the music:
    /// all of them without lyrics that know their times, else the line being sung.
    quiet_from: AtomicI64,
    quiet_until: AtomicI64,
    /// Pictures are numbered as they are drawn; the main thread lays none older than the one on
    /// screen (a picture of the player's thread can arrive after the window moved the hole).
    drawn: AtomicU64,
    shown: Arc<AtomicU64>,
    /// The hole the frame now being drawn holds (main thread).
    frame_hole: Mutex<Option<Rectangle>>,
    inner: Mutex<Inner>,
    painter: Mutex<Option<Painter>>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shared {
    pub fn new(mode: Mode) -> Arc<Shared> {
        Arc::new(Shared {
            mode,
            raw: AtomicU64::new(0),
            live: AtomicBool::new(false),
            latest: AtomicI64::new(i64::MIN),
            quiet_from: AtomicI64::new(i64::MIN),
            quiet_until: AtomicI64::new(i64::MAX),
            drawn: AtomicU64::new(0),
            shown: Arc::new(AtomicU64::new(0)),
            frame_hole: Mutex::new(None),
            inner: Mutex::new(Inner {
                placed: None,
                last: None,
            }),
            painter: Mutex::new(None),
        })
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// The window can be given a picture: a mode is on and the window's id is known.
    pub fn open(&self) -> bool {
        self.mode != Mode::Off && self.raw.load(Ordering::Relaxed) != 0
    }

    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub fn set_window(&self, raw: u64) {
        self.raw.store(raw, Ordering::Relaxed);
    }

    /// Whether a steady report at `position_ms` may go to the picture alone: the picture is on
    /// screen, and the window shows nothing else that this position changes.
    pub fn live_at(&self, position_ms: i64) -> bool {
        self.live.load(Ordering::Relaxed)
            && position_ms >= self.quiet_from.load(Ordering::Relaxed)
            && position_ms < self.quiet_until.load(Ordering::Relaxed)
    }

    /// The window shows the same from `from` up to `until` (the picture aside).
    pub fn set_quiet(&self, from: i64, until: i64) {
        self.quiet_from.store(from, Ordering::Relaxed);
        self.quiet_until.store(until, Ordering::Relaxed);
    }

    /// Notes the player's newest position (any report, on the player's thread).
    pub fn note_position(&self, ms: i64) {
        if self.mode != Mode::Off {
            self.latest.store(ms, Ordering::Relaxed);
        }
    }

    /// The newest position the player reported, when it reported any.
    pub fn latest(&self) -> Option<i64> {
        Some(self.latest.load(Ordering::Relaxed)).filter(|&v| v != i64::MIN)
    }

    /// The start of a frame (main thread): no hole yet.
    pub fn frame_begins(&self) {
        *lock(&self.frame_hole) = None;
    }

    /// The hole of the frame being drawn, when one was drawn so far.
    pub fn frame_hole(&self) -> Option<Rectangle> {
        *lock(&self.frame_hole)
    }

    /// The hole was drawn at `placed` in this frame (main thread): the picture follows at once,
    /// in the same turn as the frame.
    pub fn placed(&self, placed: Placed) {
        if !self.open() {
            return;
        }
        let area = picture::snapped(placed.area, placed.look.scale);
        *lock(&self.frame_hole) = Some(area);
        {
            let mut inner = lock(&self.inner);
            if inner.placed.as_ref() != Some(&placed) {
                inner.placed = Some(placed);
            }
        }
        self.repaint(self.latest());
        self.live.store(true, Ordering::Relaxed);
    }

    /// The frame ended without a hole (main thread): the picture goes.
    pub fn frame_ends(&self) {
        if lock(&self.frame_hole).is_some() {
            return;
        }
        self.live.store(false, Ordering::Relaxed);
        let had = {
            let mut inner = lock(&self.inner);
            inner.last = None;
            inner.placed.take().is_some()
        };
        if had {
            let n = self.drawn.fetch_add(1, Ordering::Relaxed) + 1;
            self.shown.fetch_max(n, Ordering::Relaxed);
            sink::clear(self.raw.load(Ordering::Relaxed));
        }
    }

    /// A steady report on the player's thread: the picture moves to `position_ms`.
    pub fn steady(&self, position_ms: i64) {
        self.repaint(Some(position_ms));
    }

    /// Draws the picture for the place last drawn at `position` (else the window's own) and hands
    /// it over, unless it is the one on screen.
    fn repaint(&self, position: Option<i64>) {
        let raw = self.raw.load(Ordering::Relaxed);
        if raw == 0 {
            return;
        }
        let (spec, n) = {
            let mut inner = lock(&self.inner);
            let Some(placed) = &inner.placed else {
                return;
            };
            let pos = position.unwrap_or(placed.look.position_ms);
            let spec = spec(placed, pos, Blend::Linear);
            if inner.last.as_ref() == Some(&spec) {
                return;
            }
            inner.last = Some(spec.clone());
            (spec, self.drawn.fetch_add(1, Ordering::Relaxed) + 1)
        };
        let pic = {
            let mut painter = lock(&self.painter);
            picture::draw(&spec, painter.get_or_insert_with(Painter::new))
        };
        let Some(pic) = pic else {
            return;
        };
        let shown = self.shown.clone();
        let under = self.mode == Mode::Under;
        sink::set(raw, pic, under, move || {
            // On the main thread: only a picture newer than the one on screen.
            shown.fetch_max(n, Ordering::Relaxed) < n
        });
    }
}

/// Where pictures go: the system's layers on macOS, nowhere elsewhere.
mod sink {
    use super::Picture;

    /// The layer slot of the bar's picture.
    #[cfg(target_os = "macos")]
    const SLOT: u32 = 0;

    #[cfg(target_os = "macos")]
    pub fn set(raw: u64, pic: Picture, under: bool, still: impl FnOnce() -> bool + Send + 'static) {
        lj_platform::set_window_patch_if(
            raw,
            SLOT,
            lj_platform::WindowPatch {
                x: pic.x,
                y: pic.y,
                width: pic.width,
                height: pic.height,
                pixel_width: pic.pixel_width,
                pixel_height: pic.pixel_height,
                rgba: pic.rgba,
                under,
            },
            still,
        );
    }

    #[cfg(target_os = "macos")]
    pub fn clear(raw: u64) {
        if raw != 0 {
            lj_platform::clear_window_patch(raw, SLOT);
        }
    }

    #[cfg(not(target_os = "macos"))]
    pub fn set(_: u64, _: Picture, _: bool, _: impl FnOnce() -> bool + Send + 'static) {}

    #[cfg(not(target_os = "macos"))]
    pub fn clear(_: u64) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::CAPTION;

    fn look(kind: Kind) -> Look {
        Look {
            kind,
            scale: 2.0,
            fill: Color::from_rgb(0.2, 0.1, 0.1),
            on: Color::WHITE,
            on22: Color {
                a: 0.22,
                ..Color::WHITE
            },
            dim: Color {
                a: 0.65,
                ..Color::WHITE
            },
            caption: CAPTION,
            duration_ms: 200_000,
            seeking: None,
            remaining: false,
            handle: true,
            below: 0.0,
            position_ms: 0,
        }
    }

    fn wide() -> Placed {
        Placed {
            area: Rectangle::new(iced::Point::new(100.0, 61.0), iced::Size::new(408.0, 18.0)),
            geometry: Geometry::Wide {
                left: Rectangle::new(iced::Point::new(100.0, 61.0), iced::Size::new(44.0, 16.0)),
                line: Rectangle::new(iced::Point::new(154.0, 61.0), iced::Size::new(300.0, 18.0)),
                right_x: 464.0,
                text_y: 62.0,
            },
            look: look(Kind::Wide),
        }
    }

    #[test]
    fn only_macos_draws_pictures_and_under_is_its_default() {
        assert_eq!(Mode::pick(false, Some("under"), None), Mode::Off);
        assert_eq!(Mode::pick(true, None, None), Mode::Under);
        assert_eq!(Mode::pick(true, Some("over"), None), Mode::Over);
        assert_eq!(Mode::pick(true, Some("off"), None), Mode::Off);
        assert_eq!(Mode::pick(true, Some("nonsense"), None), Mode::Under);
        // The software renderer's frames are opaque: no hole can show through them.
        assert_eq!(Mode::pick(true, None, Some("tiny-skia")), Mode::Over);
        assert_eq!(Mode::pick(true, Some("off"), Some("tiny-skia")), Mode::Off);
    }

    #[test]
    fn the_clock_reads_as_the_bar_writes_it() {
        let p = wide();
        let s = spec(&p, 83_400, Blend::Linear);
        assert_eq!(s.labels[0].text, "1:23");
        assert!(s.labels[0].right);
        assert_eq!(s.labels[0].x, 144.0);
        assert_eq!(s.labels[1].text, "3:20");
        assert_eq!(s.labels[1].x, 464.0);
        let mut p = wide();
        p.look.remaining = true;
        assert_eq!(
            spec(&p, 83_400, Blend::Linear).labels[1].text,
            "\u{2212}1:56"
        );
        // A drag shows where the line is held, not where the music is.
        p.look.seeking = Some(10_000.0);
        let s = spec(&p, 83_400, Blend::Linear);
        assert_eq!(s.labels[0].text, "0:10");
        assert!(matches!(s.line, Line::Slider { value, .. } if value == 10_000.0));
    }

    #[test]
    fn the_line_value_is_held_inside_the_track() {
        let s = spec(&wide(), 999_999, Blend::Linear);
        assert!(matches!(s.line, Line::Slider { value, max, .. } if value == max));
        let s = spec(&wide(), -5, Blend::Linear);
        assert!(matches!(s.line, Line::Slider { value, .. } if value == 0.0));
        let mut p = wide();
        p.look.handle = false;
        assert!(matches!(
            spec(&p, 0, Blend::Linear).line,
            Line::Slider { handle, .. } if handle == 0.0
        ));
    }

    #[test]
    fn the_narrow_line_counts_thousandths() {
        let p = Placed {
            area: Rectangle::new(iced::Point::new(0.0, 500.0), iced::Size::new(400.0, 3.0)),
            geometry: Geometry::Narrow {
                line: Rectangle::new(iced::Point::new(0.0, 500.0), iced::Size::new(400.0, 3.0)),
            },
            look: look(Kind::Narrow),
        };
        let s = spec(&p, 50_000, Blend::Linear);
        assert!(matches!(s.line, Line::Split { done: 250, .. }));
        assert!(s.labels.is_empty());
    }

    #[test]
    fn the_same_picture_is_not_drawn_twice_and_a_gone_hole_takes_it_away() {
        let shared = Shared::new(Mode::Under);
        shared.set_window(7);
        shared.frame_begins();
        shared.placed(wide());
        assert!(shared.live_at(0));
        let first = shared.drawn.load(Ordering::Relaxed);
        assert_eq!(first, 1);
        // The same report again: nothing new.
        shared.steady(0);
        assert_eq!(shared.drawn.load(Ordering::Relaxed), 1);
        shared.steady(1_000);
        assert_eq!(shared.drawn.load(Ordering::Relaxed), 2);
        // Within the same second the picture is the same, the line a little further on.
        shared.steady(1_400);
        assert_eq!(shared.drawn.load(Ordering::Relaxed), 3);
        shared.frame_ends();
        assert!(shared.live_at(0));
        // A frame without the hole.
        shared.frame_begins();
        shared.frame_ends();
        assert!(!shared.live_at(0));
        shared.steady(2_000);
        assert_eq!(
            shared.drawn.load(Ordering::Relaxed),
            4,
            "only the clearing counted"
        );
    }

    #[test]
    fn with_timed_lyrics_the_window_is_told_when_the_sung_line_changes() {
        let shared = Shared::new(Mode::Under);
        shared.set_window(7);
        shared.frame_begins();
        shared.placed(wide());
        shared.set_quiet(10_000, 14_000);
        assert!(!shared.live_at(9_999));
        assert!(shared.live_at(10_000));
        assert!(shared.live_at(13_999));
        assert!(!shared.live_at(14_000));
        shared.set_quiet(i64::MIN, i64::MAX);
        assert!(shared.live_at(14_000));
    }

    #[test]
    fn the_sung_line_lasts_from_its_start_to_the_next_start() {
        let times = [30_000, 10_000, 20_000];
        assert_eq!(quiet(times.into_iter(), 5_000), (i64::MIN, 10_000));
        assert_eq!(quiet(times.into_iter(), 10_000), (10_000, 20_000));
        assert_eq!(quiet(times.into_iter(), 29_999), (20_000, 30_000));
        assert_eq!(quiet(times.into_iter(), 30_000), (30_000, i64::MAX));
        // Words without times: nothing in the window follows the music.
        assert_eq!(quiet(std::iter::empty(), 7), (i64::MIN, i64::MAX));
    }

    #[test]
    fn the_big_player_has_its_clock_under_the_line() {
        let p = Placed {
            area: Rectangle::new(iced::Point::new(60.0, 600.0), iced::Size::new(400.0, 52.0)),
            geometry: Geometry::Big {
                line: Rectangle::new(iced::Point::new(60.0, 605.0), iced::Size::new(400.0, 26.0)),
                left_x: 60.0,
                right_x: 436.0,
                text_y: 636.0,
            },
            look: look(Kind::Big),
        };
        let s = spec(&p, 83_400, Blend::Linear);
        assert_eq!(s.labels[0].text, "1:23");
        assert!(!s.labels[0].right && !s.labels[1].right);
        assert_eq!((s.labels[0].x, s.labels[1].x), (60.0, 436.0));
        assert_eq!(s.labels[1].y, 636.0);
        assert!(matches!(s.line, Line::Slider { rect, .. } if rect.height == 26.0));
    }

    #[test]
    fn nothing_is_drawn_before_the_window_is_known_or_with_the_mode_off() {
        let shared = Shared::new(Mode::Under);
        assert!(!shared.open());
        shared.placed(wide());
        assert_eq!(shared.drawn.load(Ordering::Relaxed), 0);
        let off = Shared::new(Mode::Off);
        off.set_window(7);
        assert!(!off.open());
        off.note_position(5);
        assert_eq!(off.latest(), None);
    }
}
