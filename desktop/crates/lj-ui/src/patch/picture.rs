// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The player bar's seek line and clock as a picture drawn by the processor: the same shapes,
//! letters and colours the window's own renderer gives them, so that the picture can take their
//! place on screen without a seam.
//!
//! Nothing here knows of windows or systems: a [`Spec`] goes in, premultiplied RGBA comes out.
//! Places are in the window's logical pixels (points), as the window's layout gives them; the
//! picture covers the device pixels of [`Spec::area`], its edges rounded to whole device pixels.

use cosmic_text::{
    fontdb, Attrs, Buffer, CacheKey, Family, FontSystem, Metrics, Shaping, SwashCache,
    SwashContent, Weight, Wrap,
};
use iced::{Color, Rectangle};

/// How the window's renderer mixes colours, which the picture copies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Blend {
    /// The GPU renderer (macOS): colours mixed in linear light, shapes snapped to device pixels
    /// and smoothed by their distance to the edge.
    Linear,
    /// The software renderer: colours mixed as stored (sRGB), shapes where they fall, smoothed
    /// by tiny-skia's coverage. Used to check the picture against that renderer.
    #[cfg_attr(not(test), allow(dead_code))]
    Stored,
}

/// The moving line.
#[derive(Clone, Debug, PartialEq)]
pub enum Line {
    /// iced's slider as the bar styles it: a rail of two colours and a bar for a handle.
    Slider {
        /// The slider's bounds.
        rect: Rectangle,
        /// The value and the end of the range (the range starts at 0).
        value: f32,
        max: f32,
        /// The played part and the rest.
        on: Color,
        off: Color,
        /// The rail's height (its ends are round).
        rail: f32,
        /// The handle's width (0: none) and colour; it is as tall as the slider.
        handle: f32,
        handle_color: Color,
    },
    /// The narrow bar's progress: two flat parts sharing the width by `done` thousandths, as
    /// two `FillPortion` containers share it.
    Split {
        rect: Rectangle,
        done: u16,
        on: Color,
        off: Color,
    },
}

/// One line of text.
#[derive(Clone, Debug, PartialEq)]
pub struct Label {
    pub text: String,
    /// The left edge of the text, or its right edge when `right` is set.
    pub x: f32,
    pub right: bool,
    /// The top of the text's box.
    pub y: f32,
    pub color: Color,
    pub size: f32,
    pub line_height: f32,
}

/// Everything the picture shows.
#[derive(Clone, Debug, PartialEq)]
pub struct Spec {
    /// Device pixels per logical pixel.
    pub scale: f32,
    /// What the picture covers.
    pub area: Rectangle,
    /// The surface under it all (opaque).
    pub fill: Color,
    pub line: Line,
    pub labels: Vec<Label>,
    pub blend: Blend,
}

/// A drawn picture and where it goes.
#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    /// The place on screen in logical pixels: [`Spec::area`] grown or shrunk to device pixels.
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub pixel_width: u32,
    pub pixel_height: u32,
    /// Red, green, blue, alpha; colours multiplied by alpha; top row first.
    pub rgba: Vec<u8>,
}

/// `r` in device pixels, each edge rounded to the nearest whole one.
pub fn device_rect(r: Rectangle, scale: f32) -> (i32, i32, i32, i32) {
    let x0 = (r.x * scale).round() as i32;
    let y0 = (r.y * scale).round() as i32;
    let x1 = ((r.x + r.width) * scale).round() as i32;
    let y1 = ((r.y + r.height) * scale).round() as i32;
    (x0, y0, x1.max(x0), y1.max(y0))
}

/// `r` with its edges moved to whole device pixels, in logical pixels again: the place the
/// picture takes and the window leaves open.
pub fn snapped(r: Rectangle, scale: f32) -> Rectangle {
    let scale = scale.max(0.01);
    let (x0, y0, x1, y1) = device_rect(r, scale);
    Rectangle {
        x: x0 as f32 / scale,
        y: y0 as f32 / scale,
        width: (x1 - x0) as f32 / scale,
        height: (y1 - y0) as f32 / scale,
    }
}

/// The time labels' typeface, kept apart from the window's own text system so that the player's
/// thread can draw without waiting for the window.
pub struct Painter {
    fonts: FontSystem,
    glyphs: SwashCache,
}

impl Painter {
    pub fn new() -> Painter {
        let mut db = fontdb::Database::new();
        db.load_font_data(crate::ROBOTO.to_vec());
        Painter {
            fonts: FontSystem::new_with_locale_and_db("en-US".to_string(), db),
            glyphs: SwashCache::new(),
        }
    }

    /// The width of `text` as the window's text widget measures it.
    #[cfg(test)]
    pub fn measure(&mut self, text: &str, size: f32, line_height: f32) -> f32 {
        let buffer = self.shape(text, size, line_height);
        buffer
            .layout_runs()
            .fold(0.0_f32, |w, run| w.max(run.line_w))
    }

    /// Lays `text` out as iced does for a `text` widget in Roboto Regular without wrapping.
    fn shape(&mut self, text: &str, size: f32, line_height: f32) -> Buffer {
        let mut buffer = Buffer::new(&mut self.fonts, Metrics::new(size, line_height));
        buffer.set_size(&mut self.fonts, None, None);
        buffer.set_wrap(&mut self.fonts, Wrap::None);
        // iced's `Shaping::Auto`: plain for ASCII, full shaping otherwise (the minus sign).
        let shaping = if text.is_ascii() {
            Shaping::Basic
        } else {
            Shaping::Advanced
        };
        let attrs = Attrs::new()
            .family(Family::Name(crate::theme::FAMILY))
            .weight(Weight::NORMAL);
        buffer.set_text(&mut self.fonts, text, &attrs, shaping, None);
        buffer
    }

    /// Whether the typeface has a glyph for every character of `text`.
    #[cfg(test)]
    pub fn covers(&mut self, text: &str) -> bool {
        let buffer = self.shape(text, 12.0, 16.0);
        let glyphs: Vec<u16> = buffer
            .layout_runs()
            .flat_map(|r| r.glyphs.iter().map(|g| g.glyph_id))
            .collect();
        glyphs.len() == text.chars().count() && glyphs.iter().all(|&g| g != 0)
    }

    /// The glyphs of a label: (left, top) in device pixels, width, height, coverage.
    fn glyph_masks(&mut self, label: &Label, scale: f32) -> Vec<(i32, i32, u32, u32, Vec<u8>)> {
        let buffer = self.shape(&label.text, label.size, label.line_height);
        let width = buffer
            .layout_runs()
            .fold(0.0_f32, |w, run| w.max(run.line_w));
        let left = if label.right {
            label.x - width
        } else {
            label.x
        };
        let origin = (left * scale, label.y * scale);
        let mut out = Vec::new();
        for run in buffer.layout_runs() {
            let line_y = (run.line_y * scale).round() as i32;
            for glyph in run.glyphs {
                let physical = glyph.physical(origin, scale);
                let Some(image) = self.image(physical.cache_key) else {
                    continue;
                };
                out.push((
                    physical.x + image.0,
                    physical.y - image.1 + line_y,
                    image.2,
                    image.3,
                    image.4,
                ));
            }
        }
        out
    }

    /// A glyph's coverage: (left, top, width, height, bytes).
    fn image(&mut self, key: CacheKey) -> Option<(i32, i32, u32, u32, Vec<u8>)> {
        let image = self.glyphs.get_image(&mut self.fonts, key).as_ref()?;
        if image.content != SwashContent::Mask || image.placement.width == 0 {
            return None;
        }
        Some((
            image.placement.left,
            image.placement.top,
            image.placement.width,
            image.placement.height,
            image.data.clone(),
        ))
    }
}

impl Default for Painter {
    fn default() -> Painter {
        Painter::new()
    }
}

fn to_linear(c: f32) -> f32 {
    if c <= 0.040_45 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn from_linear(c: f32) -> f32 {
    if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

/// The canvas: colours in the space the renderer mixes them in.
struct Canvas {
    width: i32,
    height: i32,
    /// The device pixel of the canvas' top-left corner.
    x0: i32,
    y0: i32,
    blend: Blend,
    pixels: Vec<[f32; 3]>,
}

impl Canvas {
    fn space(&self, c: Color) -> [f32; 3] {
        match self.blend {
            Blend::Linear => [to_linear(c.r), to_linear(c.g), to_linear(c.b)],
            Blend::Stored => [c.r, c.g, c.b],
        }
    }

    /// Lays `color` over the device pixel (`x`, `y`) with `cover` (0–1) of it covered.
    fn put(&mut self, x: i32, y: i32, color: [f32; 3], alpha: f32) {
        let (cx, cy) = (x - self.x0, y - self.y0);
        if alpha <= 0.0 || cx < 0 || cy < 0 || cx >= self.width || cy >= self.height {
            return;
        }
        let a = alpha.min(1.0);
        let p = &mut self.pixels[(cy * self.width + cx) as usize];
        for i in 0..3 {
            p[i] = color[i] * a + p[i] * (1.0 - a);
        }
    }

    fn bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.pixels.len() * 4);
        let mut last: Option<([f32; 3], [u8; 3])> = None;
        for p in &self.pixels {
            let rgb = match last {
                Some((k, v)) if k == *p => v,
                _ => {
                    let enc = |v: f32| {
                        let v = match self.blend {
                            Blend::Linear => from_linear(v.clamp(0.0, 1.0)),
                            Blend::Stored => v.clamp(0.0, 1.0),
                        };
                        (v * 255.0).round() as u8
                    };
                    let v = [enc(p[0]), enc(p[1]), enc(p[2])];
                    last = Some((*p, v));
                    v
                }
            };
            out.extend_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
        }
        out
    }

    /// A rounded rectangle (logical pixels) in `color`, smoothed as the renderer smooths it.
    fn quad(&mut self, r: Rectangle, radius: f32, color: Color, scale: f32) {
        if r.width <= 0.0 || r.height <= 0.0 || color.a <= 0.0 {
            return;
        }
        let radius = radius.min(r.width / 2.0).min(r.height / 2.0).max(0.0);
        let c = self.space(color);
        match self.blend {
            Blend::Linear => self.quad_sdf(r, radius, c, color.a, scale),
            Blend::Stored => self.quad_coverage(r, radius, c, color.a, scale),
        }
    }

    /// iced_wgpu's quad: the bounds snapped to device pixels ("crisp"), each pixel covered by
    /// `0.5 - distance` to the rounded box at its centre.
    fn quad_sdf(&mut self, r: Rectangle, radius: f32, c: [f32; 3], a: f32, scale: f32) {
        let px = r.x * scale;
        let py = r.y * scale;
        let x0 = (px + 0.001).round();
        let y0 = (py + 0.001).round();
        let x1 = (px + r.width * scale + 0.001).round();
        let y1 = (py + r.height * scale + 0.001).round();
        let (w, h) = (x1 - x0, y1 - y0);
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        let rad = radius * scale;
        let (cx, cy) = (x0 + w / 2.0, y0 + h / 2.0);
        let (hx, hy) = (w / 2.0, h / 2.0);
        for y in (y0 as i32 - 1)..=(y1 as i32) {
            for x in (x0 as i32 - 1)..=(x1 as i32) {
                let p = ((x as f32 + 0.5 - cx).abs(), (y as f32 + 0.5 - cy).abs());
                let q = (p.0 - hx + rad, p.1 - hy + rad);
                let outside = (q.0.max(0.0).powi(2) + q.1.max(0.0).powi(2)).sqrt();
                let dist = q.0.max(q.1).min(0.0) + outside - rad;
                let cover = (0.5 - dist).clamp(0.0, 1.0);
                self.put(x, y, c, cover * a);
            }
        }
    }

    /// iced_tiny_skia's quad: the path of the rounded box filled with anti-aliasing.
    fn quad_coverage(&mut self, r: Rectangle, radius: f32, c: [f32; 3], a: f32, scale: f32) {
        let Some(path) = rounded_path(r, radius) else {
            return;
        };
        let Some(mut mask) = tiny_skia::Mask::new(self.width as u32, self.height as u32) else {
            return;
        };
        let transform = tiny_skia::Transform::from_row(
            scale,
            0.0,
            0.0,
            scale,
            -(self.x0 as f32),
            -(self.y0 as f32),
        );
        mask.fill_path(&path, tiny_skia::FillRule::EvenOdd, true, transform);
        let data = mask.data().to_vec();
        for (i, &m) in data.iter().enumerate() {
            if m > 0 {
                let x = self.x0 + i as i32 % self.width;
                let y = self.y0 + i as i32 / self.width;
                self.put(x, y, c, f32::from(m) / 255.0 * a);
            }
        }
    }
}

/// The path iced_tiny_skia builds for a box with equal round corners.
fn rounded_path(r: Rectangle, radius: f32) -> Option<tiny_skia::Path> {
    if radius <= 0.0 {
        return Some(tiny_skia::PathBuilder::from_rect(
            tiny_skia::Rect::from_xywh(r.x, r.y, r.width, r.height)?,
        ));
    }
    if radius == r.width / 2.0 && radius == r.height / 2.0 {
        return tiny_skia::PathBuilder::from_circle(
            r.x + r.width / 2.0,
            r.y + r.height / 2.0,
            radius,
        );
    }
    // A quarter circle as one cubic, as kurbo gives it for a radius this small.
    const K: f32 = 0.552_284_8;
    let (x0, y0, x1, y1) = (r.x, r.y, r.x + r.width, r.y + r.height);
    let k = radius * K;
    let mut b = tiny_skia::PathBuilder::new();
    b.move_to(x0 + radius, y0);
    b.line_to(x1 - radius, y0);
    b.cubic_to(x1 - radius + k, y0, x1, y0 + radius - k, x1, y0 + radius);
    if y1 - radius > y0 + radius {
        b.line_to(x1, y1 - radius);
    }
    b.cubic_to(x1, y1 - radius + k, x1 - radius + k, y1, x1 - radius, y1);
    if x0 + radius < x1 - radius {
        b.line_to(x0 + radius, y1);
    }
    b.cubic_to(x0 + radius - k, y1, x0, y1 - radius + k, x0, y1 - radius);
    if y0 + radius < y1 - radius {
        b.line_to(x0, y0 + radius);
    }
    b.cubic_to(x0, y0 + radius - k, x0 + radius - k, y0, x0 + radius, y0);
    b.close();
    b.finish()
}

/// Draws the picture. `None` when the area has no device pixel.
pub fn draw(spec: &Spec, painter: &mut Painter) -> Option<Picture> {
    let scale = spec.scale.max(0.01);
    let (x0, y0, x1, y1) = device_rect(spec.area, scale);
    let (width, height) = (x1 - x0, y1 - y0);
    if width <= 0 || height <= 0 {
        return None;
    }
    let mut canvas = Canvas {
        width,
        height,
        x0,
        y0,
        blend: spec.blend,
        pixels: Vec::new(),
    };
    let fill = canvas.space(Color {
        a: 1.0,
        ..spec.fill
    });
    canvas.pixels = vec![fill; (width * height) as usize];
    match &spec.line {
        Line::Slider {
            rect,
            value,
            max,
            on,
            off,
            rail,
            handle,
            handle_color,
        } => {
            // iced_widget's slider::draw, with a rectangle handle as tall as the bounds.
            let hw = *handle;
            let offset = if *max <= 0.0 {
                0.0
            } else {
                (rect.width - hw) * value.clamp(0.0, *max) / max
            };
            let rail_y = rect.y + rect.height / 2.0;
            let top = rail_y - rail / 2.0;
            let played = Rectangle {
                x: rect.x,
                y: top,
                width: offset + hw / 2.0,
                height: *rail,
            };
            let rest = Rectangle {
                x: rect.x + offset + hw / 2.0,
                y: top,
                width: rect.width - offset - hw / 2.0,
                height: *rail,
            };
            canvas.quad(played, rail / 2.0, *on, scale);
            canvas.quad(rest, rail / 2.0, *off, scale);
            if hw > 0.0 {
                let knob = Rectangle {
                    x: rect.x + offset,
                    y: rail_y - rect.height / 2.0,
                    width: hw,
                    height: rect.height,
                };
                canvas.quad(knob, hw / 2.0, *handle_color, scale);
            }
        }
        Line::Split {
            rect,
            done,
            on,
            off,
        } => {
            let a = f32::from((*done).clamp(1, 1000));
            let b = f32::from((1000 - (*done).min(1000)).max(1));
            let first = rect.width * a / (a + b);
            canvas.quad(
                Rectangle {
                    width: first,
                    ..*rect
                },
                0.0,
                *on,
                scale,
            );
            canvas.quad(
                Rectangle {
                    x: rect.x + first,
                    width: rect.width - first,
                    ..*rect
                },
                0.0,
                *off,
                scale,
            );
        }
    }
    for label in &spec.labels {
        let color = canvas.space(label.color);
        // Glyph colours are carried as 8-bit values by both renderers.
        let color = match spec.blend {
            Blend::Stored => color.map(|v| (v * 255.0).round() / 255.0),
            Blend::Linear => color,
        };
        let alpha = (label.color.a * 255.0).round() / 255.0;
        for (gx, gy, w, h, mask) in painter.glyph_masks(label, scale) {
            for row in 0..h as i32 {
                for col in 0..w as i32 {
                    let m = mask[(row * w as i32 + col) as usize];
                    if m > 0 {
                        canvas.put(gx + col, gy + row, color, f32::from(m) / 255.0 * alpha);
                    }
                }
            }
        }
    }
    Some(Picture {
        x: x0 as f32 / scale,
        y: y0 as f32 / scale,
        width: width as f32 / scale,
        height: height as f32 / scale,
        pixel_width: width as u32,
        pixel_height: height as u32,
        rgba: canvas.bytes(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILL: Color = Color {
        r: 0.2,
        g: 0.1,
        b: 0.1,
        a: 1.0,
    };

    fn slider_spec(scale: f32, value: f32, handle: f32) -> Spec {
        let rect = Rectangle {
            x: 154.0,
            y: 61.0,
            width: 300.0,
            height: 18.0,
        };
        Spec {
            scale,
            area: Rectangle {
                x: 100.0,
                y: 61.0,
                width: 408.0,
                height: 18.0,
            },
            fill: FILL,
            line: Line::Slider {
                rect,
                value,
                max: 200_000.0,
                on: Color::WHITE,
                off: Color {
                    a: 0.22,
                    ..Color::WHITE
                },
                rail: 4.0,
                handle,
                handle_color: Color::WHITE,
            },
            labels: vec![
                Label {
                    text: "1:23".into(),
                    x: 144.0,
                    right: true,
                    y: 62.0,
                    color: Color {
                        a: 0.65,
                        ..Color::WHITE
                    },
                    size: 12.0,
                    line_height: 16.0,
                },
                Label {
                    text: "\u{2212}2:17".into(),
                    x: 464.0,
                    right: false,
                    y: 62.0,
                    color: Color {
                        a: 0.65,
                        ..Color::WHITE
                    },
                    size: 12.0,
                    line_height: 16.0,
                },
            ],
            blend: Blend::Linear,
        }
    }

    fn px(p: &Picture, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * p.pixel_width + x) * 4) as usize;
        [p.rgba[i], p.rgba[i + 1], p.rgba[i + 2], p.rgba[i + 3]]
    }

    fn fill8() -> [u8; 4] {
        let c = |v: f32| (v * 255.0).round() as u8;
        [c(FILL.r), c(FILL.g), c(FILL.b), 255]
    }

    /// Columns (device pixels from the picture's left) where row `y` is the full `on` colour.
    fn white_columns(p: &Picture, y: u32) -> Vec<u32> {
        (0..p.pixel_width)
            .filter(|&x| px(p, x, y) == [255, 255, 255, 255])
            .collect()
    }

    #[test]
    fn the_picture_covers_the_area_in_device_pixels() {
        let mut painter = Painter::new();
        for scale in [1.0, 2.0] {
            let p = draw(&slider_spec(scale, 0.0, 4.0), &mut painter).unwrap();
            assert_eq!(p.pixel_width, (408.0 * scale) as u32);
            assert_eq!(p.pixel_height, (18.0 * scale) as u32);
            assert_eq!(p.rgba.len(), (p.pixel_width * p.pixel_height * 4) as usize);
            assert_eq!((p.x, p.y, p.width, p.height), (100.0, 61.0, 408.0, 18.0));
        }
        // An area off the device grid grows or shrinks to it.
        let mut s = slider_spec(2.0, 0.0, 4.0);
        s.area.x = 100.3;
        s.area.width = 408.1;
        let p = draw(&s, &mut painter).unwrap();
        assert_eq!(p.x, 100.5);
        assert_eq!(p.pixel_width, 816);
    }

    #[test]
    fn the_picture_is_opaque_and_premultiplied() {
        let mut painter = Painter::new();
        let p = draw(&slider_spec(2.0, 50_000.0, 4.0), &mut painter).unwrap();
        assert!(p.rgba.chunks(4).all(|c| c[3] == 255));
        // The corners are the bar's own colour.
        assert_eq!(px(&p, 0, 0), fill8());
        assert_eq!(px(&p, p.pixel_width - 1, p.pixel_height - 1), fill8());
    }

    #[test]
    fn the_handle_and_the_played_rail_follow_the_position() {
        let mut painter = Painter::new();
        for scale in [1.0_f32, 2.0] {
            // The rail's middle row and the handle's top row (which only the handle reaches).
            let mid = (9.0 * scale) as u32;
            let top = 0;
            for (value, at) in [(0.0, 0.0), (100_000.0, 148.0), (200_000.0, 296.0)] {
                let p = draw(&slider_spec(scale, value, 4.0), &mut painter).unwrap();
                // The handle: 4 wide from the slider's left (54 into the picture) plus the offset.
                let knob: Vec<u32> = white_columns(&p, top + (2.0 * scale) as u32);
                let left = ((54.0 + at) * scale) as u32;
                assert_eq!(
                    knob,
                    (left..left + (4.0 * scale) as u32).collect::<Vec<_>>(),
                    "scale {scale}, value {value}"
                );
                // The played rail ends under the handle's middle; the rest is dimmer.
                let row = white_columns(&p, mid);
                let first = ((54.0 + 2.0) * scale) as u32;
                assert!(row.contains(&first) || value == 0.0);
                assert_eq!(*row.last().unwrap(), left + (4.0 * scale) as u32 - 1);
                let after = left + (8.0 * scale) as u32;
                if after < ((54.0 + 296.0) * scale) as u32 {
                    let rest = px(&p, after, mid);
                    assert!(rest[0] > fill8()[0] && rest[0] < 255, "{rest:?}");
                }
            }
        }
    }

    #[test]
    fn without_a_handle_the_rail_alone_is_drawn() {
        let mut painter = Painter::new();
        let p = draw(&slider_spec(1.0, 100_000.0, 0.0), &mut painter).unwrap();
        assert!(white_columns(&p, 2).is_empty());
        assert!(!white_columns(&p, 9).is_empty());
    }

    #[test]
    fn the_time_labels_are_drawn_where_they_belong() {
        let mut painter = Painter::new();
        for scale in [1.0_f32, 2.0] {
            let p = draw(&slider_spec(scale, 0.0, 4.0), &mut painter).unwrap();
            let lit = |x0: f32, x1: f32| {
                let mut n = 0;
                for y in 0..p.pixel_height {
                    for x in (x0 * scale) as u32..(x1 * scale) as u32 {
                        if px(&p, x, y) != fill8() {
                            n += 1;
                        }
                    }
                }
                n
            };
            // The position ends at the left box's right edge (44 wide), the length starts at the
            // right box; nothing in the gaps between them and the rail.
            assert!(lit(0.0, 44.0) > 20, "scale {scale}");
            assert!(lit(364.0, 408.0) > 20, "scale {scale}");
            assert_eq!(lit(44.5, 53.0), 0);
            assert_eq!(lit(354.5, 363.5), 0);
            let w = painter.measure("1:23", 12.0, 16.0);
            assert!(w > 15.0 && w < 30.0, "{w}");
            assert_eq!(lit(0.0, 43.5 - w - 0.5), 0);
        }
    }

    #[test]
    fn the_typeface_has_every_character_of_the_clock() {
        let mut painter = Painter::new();
        assert!(painter.covers("0123456789:\u{2212}"));
    }

    #[test]
    fn the_split_line_shares_the_width() {
        let mut painter = Painter::new();
        let spec = Spec {
            scale: 2.0,
            area: Rectangle {
                x: 0.0,
                y: 0.0,
                width: 100.0,
                height: 3.0,
            },
            fill: FILL,
            line: Line::Split {
                rect: Rectangle {
                    x: 0.0,
                    y: 0.0,
                    width: 100.0,
                    height: 3.0,
                },
                done: 250,
                on: Color::WHITE,
                off: Color::BLACK,
            },
            labels: vec![],
            blend: Blend::Linear,
        };
        let p = draw(&spec, &mut painter).unwrap();
        assert_eq!(white_columns(&p, 0).len(), 50);
        assert_eq!(px(&p, 60, 3), [0, 0, 0, 255]);
    }

    #[test]
    fn linear_mixing_is_lighter_than_stored_mixing() {
        // White at 22 % over the dark bar: the GPU renderer mixes in linear light.
        let mut painter = Painter::new();
        let mut s = slider_spec(1.0, 0.0, 0.0);
        let lin = draw(&s, &mut painter).unwrap();
        s.blend = Blend::Stored;
        let st = draw(&s, &mut painter).unwrap();
        let (a, b) = (px(&lin, 200, 9), px(&st, 200, 9));
        assert!(a[0] > b[0] + 30, "{a:?} {b:?}");
        // Stored: 0.2 + 0.22 × 0.8 = 0.376.
        assert!((i32::from(b[0]) - 96).abs() <= 1, "{b:?}");
    }

    #[test]
    fn a_picture_is_cheap_to_draw() {
        // The widest bar's row at 2x, the clock changing every time as it does each second.
        let mut painter = Painter::new();
        let mut spec = slider_spec(2.0, 0.0, 4.0);
        spec.area.width = 520.0;
        let mut times = Vec::new();
        for i in 0..40 {
            if let Line::Slider { value, .. } = &mut spec.line {
                *value = i as f32 * 1_000.0;
            }
            spec.labels[0].text = format!("0:{:02}", i);
            let t = std::time::Instant::now();
            draw(&spec, &mut painter).unwrap();
            times.push(t.elapsed().as_secs_f64() * 1000.0);
        }
        times.sort_by(f64::total_cmp);
        eprintln!(
            "[picture] median {:.3} ms, worst {:.3} ms",
            times[20], times[39]
        );
        assert!(times[20] < 50.0);
    }

    #[test]
    fn device_edges_round_to_the_nearest_pixel() {
        let r = Rectangle {
            x: 10.25,
            y: 3.0,
            width: 20.5,
            height: 1.0,
        };
        assert_eq!(device_rect(r, 2.0), (21, 6, 62, 8));
        let s = snapped(r, 2.0);
        assert_eq!((s.x, s.width), (10.5, 20.5));
    }
}
