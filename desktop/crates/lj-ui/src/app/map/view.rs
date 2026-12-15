// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Where the map sits in its canvas, and how the pointer and keys move it.
//!
//! The phone stretches the map's unit box over its plot (`screenPoint`) and keeps the plot
//! covered (`transformMapViewport`). A desktop canvas is wide and resizable, so here the box
//! keeps its own proportions (one scale on both axes, fitted inside the canvas less a margin)
//! and the view is (zoom, the map point at the canvas's centre). Each axis is clamped on its
//! own: centred while the zoomed map is narrower than the canvas, else kept covering it. A
//! resize keeps the same point in the middle. The labels, the dot index and the hit tests take
//! the phone's (width, height, zoom, pan) frame, which [`Plot::frame`] gives.

use super::labels::{Frame, Rect};
use super::page::{MAX_ZOOM, MIN_ZOOM};

/// The room between the canvas's edge and the map at the overview (the phone's 12 dp plot
/// padding).
pub const MARGIN: f32 = 12.0;

/// Zoom and the map point (unit box) shown at the canvas's centre.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Viewport {
    pub zoom: f32,
    pub cx: f32,
    pub cy: f32,
}

impl Viewport {
    pub const HOME: Viewport = Viewport {
        zoom: 1.0,
        cx: 0.5,
        cy: 0.5,
    };
}

impl Default for Viewport {
    fn default() -> Self {
        Viewport::HOME
    }
}

/// The canvas (logical pixels, its own origin) and the map's box in it at zoom 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Plot {
    pub width: f32,
    pub height: f32,
    /// The unit box's size at zoom 1.
    pub pw: f32,
    pub ph: f32,
}

impl Plot {
    /// The box of width-over-height `aspect` fitted in a `width` × `height` canvas.
    pub fn new(width: f32, height: f32, aspect: f32) -> Plot {
        let iw = (width - 2.0 * MARGIN).max(1.0);
        let ih = (height - 2.0 * MARGIN).max(1.0);
        let aspect = if aspect.is_finite() && aspect > 0.0 {
            aspect
        } else {
            1.0
        };
        let (pw, ph) = if iw / ih > aspect {
            (ih * aspect, ih)
        } else {
            (iw, iw / aspect)
        };
        Plot {
            width,
            height,
            pw,
            ph,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.width < 2.0 || self.height < 2.0
    }

    /// The phone's frame for `v`: the unit box spans (pw, ph) × zoom, offset by the pan.
    pub fn frame(&self, v: Viewport) -> Frame {
        Frame {
            width: self.pw,
            height: self.ph,
            zoom: v.zoom,
            pan_x: self.width / 2.0 - v.cx * self.pw * v.zoom,
            pan_y: self.height / 2.0 - v.cy * self.ph * v.zoom,
            view: Rect::new(0.0, 0.0, self.width, self.height),
        }
    }

    pub fn to_screen(self, v: Viewport, x: f32, y: f32) -> (f32, f32) {
        self.frame(v).point(x, y)
    }

    pub fn to_map(self, v: Viewport, sx: f32, sy: f32) -> (f32, f32) {
        (
            (sx - self.width / 2.0) / (self.pw * v.zoom) + v.cx,
            (sy - self.height / 2.0) / (self.ph * v.zoom) + v.cy,
        )
    }

    /// `v` with its centre clamped so the map stays where it can be seen.
    pub fn clamp(&self, v: Viewport) -> Viewport {
        let zoom = if v.zoom.is_finite() {
            v.zoom.clamp(MIN_ZOOM, MAX_ZOOM)
        } else {
            MIN_ZOOM
        };
        let axis = |c: f32, content: f32, room: f32| {
            let c = if c.is_finite() { c } else { 0.5 };
            if content <= room {
                0.5
            } else {
                let half = room / 2.0 / content;
                c.clamp(half, 1.0 - half)
            }
        };
        Viewport {
            zoom,
            cx: axis(v.cx, self.pw * zoom, self.width - 2.0 * MARGIN),
            cy: axis(v.cy, self.ph * zoom, self.height - 2.0 * MARGIN),
        }
    }

    /// Zoomed by `factor`, the map point under `at` (canvas pixels) staying under it.
    pub fn zoom_at(&self, v: Viewport, at: (f32, f32), factor: f32) -> Viewport {
        let (mx, my) = self.to_map(v, at.0, at.1);
        let zoom = (v.zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM);
        let moved = Viewport {
            zoom,
            cx: mx - (at.0 - self.width / 2.0) / (self.pw * zoom),
            cy: my - (at.1 - self.height / 2.0) / (self.ph * zoom),
        };
        self.clamp(moved)
    }

    /// Moved by (dx, dy) screen pixels: the map follows the pointer.
    pub fn pan(&self, v: Viewport, dx: f32, dy: f32) -> Viewport {
        self.clamp(Viewport {
            zoom: v.zoom,
            cx: v.cx - dx / (self.pw * v.zoom),
            cy: v.cy - dy / (self.ph * v.zoom),
        })
    }

    /// Centred on the map point (x, y), at least `zoom`.
    pub fn centred_on(&self, v: Viewport, x: f32, y: f32, zoom: f32) -> Viewport {
        self.clamp(Viewport {
            zoom: v.zoom.max(zoom),
            cx: x,
            cy: y,
        })
    }
}

/// `mapUsesSidePanel`: the controls beside the map rather than under it.
pub fn uses_side_panel(width: f32, height: f32) -> bool {
    width >= 640.0 && width > height * 1.25
}

/// `mapSidePanelWidth`.
pub fn side_panel_width(width: f32, font_scale: f32) -> f32 {
    (340.0 * font_scale.clamp(1.0, 1.3)).min(width * 0.45)
}

/// `mapPortraitPlotHeight`.
pub fn portrait_plot_height(width: f32) -> f32 {
    ((width - 16.0) * 0.94).clamp(260.0, 500.0)
}
