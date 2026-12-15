// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The seek line's picture (`crate::patch`) against iced's own drawing of the same time row:
//! the row is laid out and drawn offscreen by the renderer, the picture is drawn from where that
//! layout put its parts, and the two are compared pixel by pixel over the picture's area.

use std::borrow::Cow;

use iced::advanced::layout::{Layout, Limits};
use iced::advanced::renderer::{Headless, Style};
use iced::advanced::widget::Tree;
use iced::widget::container;
use iced::{mouse, Background, Color, Element, Length, Padding, Pixels, Rectangle, Size};

use super::{big_clock_of, progress_of, time_row_of, Clock, Ink};
use crate::app::Message;
use crate::patch::picture::{self, Blend, Painter};
use crate::patch::{spec, Kind, Look, Placed};
use crate::theme::accent::Accent;
use crate::theme::{rgb, Pal, CAPTION};
use crate::ui::widgets::hole::geometry;

fn renderer(backend: &str) -> Option<iced::Renderer> {
    iced::advanced::graphics::text::font_system()
        .write()
        .expect("font system")
        .load_font(Cow::Borrowed(crate::ROBOTO));
    iced::futures::executor::block_on(<iced::Renderer as Headless>::new(
        crate::theme::REGULAR,
        Pixels(14.0),
        Some(backend),
    ))
}

struct Case {
    dark: bool,
    seed: u32,
    scale: f32,
    /// The bar's width; the row sits in it as in the bar, off the window's origin.
    width: f32,
    left: f32,
    top: f32,
    clock: Clock,
    /// The narrow bar's progress line instead of the time row.
    narrow: bool,
    /// The big player's line with its clock under it instead.
    big: bool,
}

/// The worst channel difference over the picture's area, and how many pixels differ by more
/// than 8 of 255 (out of how many).
struct Diff {
    worst: u8,
    over8: usize,
    pixels: usize,
    /// Pixels of the renderer's drawing that are not the bar's surface (the line and the text):
    /// a check that there was something to compare.
    drawn: usize,
}

fn compare(renderer: &mut iced::Renderer, blend: Blend, case: &Case) -> Diff {
    let p = Pal::of(case.dark);
    let paints = Accent::target(Some(rgb(case.seed)), &p).paints(&p);
    let ink = Ink {
        on: paints.on,
        dim: paints.on65,
        on22: paints.on22,
        play_bg: p.primary,
        play_fg: p.on_primary,
        off: false,
    };
    let height = if case.big { 96.0 } else { 64.0 };
    let fill = paints.fill;
    let kind = if case.big {
        Kind::Big
    } else if case.narrow {
        Kind::Narrow
    } else {
        Kind::Wide
    };
    let done =
        (case.clock.position_ms as f32 / case.clock.duration_ms.max(1) as f32).clamp(0.0, 1.0);
    let row = if case.big {
        big_clock_of(case.clock, ink, p, case.width)
    } else if case.narrow {
        progress_of((done * 1000.0).round() as u16, ink)
    } else {
        time_row_of(case.clock, ink, p)
    };
    let mut root: Element<'_, Message> = container(
        container(row)
            .width(Length::Fixed(case.width))
            .padding(Padding::ZERO),
    )
    .padding(Padding {
        top: case.top,
        left: case.left,
        right: 0.0,
        bottom: 0.0,
    })
    .width(Length::Fill)
    .height(Length::Fill)
    .style(move |_| container::Style {
        background: Some(Background::Color(fill)),
        ..Default::default()
    })
    .into();
    let window = Size::new(case.width + case.left + 20.0, height);
    let mut tree = Tree::new(&root);
    let node = root
        .as_widget_mut()
        .layout(&mut tree, renderer, &Limits::new(Size::ZERO, window));
    let layout = Layout::new(&node);
    iced::advanced::Renderer::reset(renderer, Rectangle::with_size(window));
    root.as_widget().draw(
        &tree,
        renderer,
        &iced::Theme::Dark,
        &Style {
            text_color: Color::WHITE,
        },
        layout,
        mouse::Cursor::Unavailable,
        &Rectangle::with_size(window),
    );
    let physical = Size::new(
        (window.width * case.scale).round() as u32,
        (window.height * case.scale).round() as u32,
    );
    let shot = renderer.screenshot(physical, case.scale, fill);
    // root container → bar-wide container → the row.
    let row = layout
        .children()
        .next()
        .and_then(|l| l.children().next())
        .expect("the row's layout");
    let placed = Placed {
        area: row.bounds(),
        geometry: geometry(kind, row).expect("geometry"),
        look: Look {
            kind,
            scale: case.scale,
            fill,
            on: ink.on,
            on22: ink.on22,
            dim: ink.dim,
            caption: CAPTION,
            duration_ms: case.clock.duration_ms,
            seeking: case.clock.seeking,
            remaining: case.clock.remaining,
            handle: true,
            below: 0.0,
            position_ms: case.clock.position_ms,
        },
    };
    let spec = spec(&placed, case.clock.position_ms, blend);
    let pic = picture::draw(&spec, &mut Painter::new()).expect("picture");
    let (x0, y0) = (
        (pic.x * case.scale).round() as u32,
        (pic.y * case.scale).round() as u32,
    );
    let mut diff = Diff {
        worst: 0,
        over8: 0,
        pixels: 0,
        drawn: 0,
    };
    let surface = pic.rgba[..3].to_vec();
    for y in 0..pic.pixel_height {
        for x in 0..pic.pixel_width {
            let a = ((y * pic.pixel_width + x) * 4) as usize;
            let b = (((y0 + y) * physical.width + x0 + x) * 4) as usize;
            let d = (0..3)
                .map(|i| pic.rgba[a + i].abs_diff(shot[b + i]))
                .max()
                .unwrap_or(0);
            diff.worst = diff.worst.max(d);
            diff.over8 += usize::from(d > 8);
            diff.pixels += 1;
            diff.drawn += usize::from(shot[b..b + 3] != surface[..]);
        }
    }
    diff
}

fn cases() -> Vec<Case> {
    let clock = |position_ms: i64, remaining: bool| Clock {
        duration_ms: 213_000,
        position_ms,
        seeking: None,
        remaining,
    };
    let mut out = Vec::new();
    for scale in [1.0_f32, 2.0] {
        for (dark, seed) in [(true, 0xD8343F), (false, 0x1E90FF), (true, 0x14A05A)] {
            for (position, remaining) in [(0, false), (83_400, true), (213_000, false)] {
                out.push(Case {
                    dark,
                    seed,
                    scale,
                    width: 420.0,
                    left: 300.0,
                    top: 23.0,
                    clock: clock(position, remaining),
                    narrow: false,
                    big: false,
                });
            }
        }
    }
    // Off the device grid at 1x: a half-pixel left edge and top.
    out.push(Case {
        dark: true,
        seed: 0x783CC8,
        scale: 1.0,
        width: 401.5,
        left: 300.5,
        top: 23.5,
        clock: clock(61_000, false),
        narrow: false,
        big: false,
    });
    // The big player's, on and off the device grid.
    for (scale, width, left, position, remaining) in [
        (1.0, 520.0, 60.0, 83_400, false),
        (2.0, 520.0, 60.0, 0, true),
        (2.0, 333.25, 40.5, 213_000, false),
        (1.0, 401.5, 40.5, 106_500, true),
    ] {
        out.push(Case {
            dark: true,
            seed: 0x14A05A,
            scale,
            width,
            left,
            top: 23.0,
            clock: clock(position, remaining),
            narrow: false,
            big: true,
        });
    }
    // The narrow bar's line, on and off the device grid.
    for (scale, width, left, position) in [
        (1.0, 420.0, 0.0, 83_400),
        (2.0, 420.0, 0.0, 1_000),
        (2.0, 377.25, 0.0, 200_000),
        (1.0, 377.5, 10.5, 106_500),
    ] {
        out.push(Case {
            dark: false,
            seed: 0xFAD228,
            scale,
            width,
            left,
            top: 0.0,
            clock: clock(position, false),
            narrow: true,
            big: false,
        });
    }
    out
}

fn report(name: &str, diffs: &[Diff]) -> u8 {
    let worst = diffs.iter().map(|d| d.worst).max().unwrap_or(0);
    let over: usize = diffs.iter().map(|d| d.over8).sum();
    let pixels: usize = diffs.iter().map(|d| d.pixels).sum();
    let drawn: usize = diffs.iter().map(|d| d.drawn).sum();
    eprintln!(
        "[{name}] {} cases: worst channel difference {worst}/255; {over} of {pixels} pixels \
         differ by more than 8 ({drawn} of them not the bare surface)",
        diffs.len()
    );
    worst
}

#[test]
fn the_picture_matches_the_software_renderer_s_time_row() {
    let mut renderer = renderer("tiny-skia").expect("software renderer");
    let diffs: Vec<Diff> = cases()
        .iter()
        .map(|c| compare(&mut renderer, Blend::Stored, c))
        .collect();
    let worst = report("tiny-skia", &diffs);
    for (c, d) in cases().iter().zip(&diffs) {
        assert!(
            d.drawn > 100 * c.scale as usize,
            "nothing drawn: {}",
            d.drawn
        );
        if c.narrow {
            // Flat parts: only the pixel where they meet may be shared differently.
            assert!(
                d.over8 <= 3 * c.scale as usize,
                "narrow: {} differ",
                d.over8
            );
        }
        // Edge pixels of the round rail ends may differ (the arcs are approximated a little
        // differently); nearly every pixel is the same.
        assert!(
            d.over8 * 200 <= d.pixels,
            "scale {} dark {} position {}: {} of {} pixels differ (worst {})",
            c.scale,
            c.dark,
            c.clock.position_ms,
            d.over8,
            d.pixels,
            d.worst
        );
    }
    assert!(worst <= 64, "{worst}");
}

/// What macOS shows: the GPU renderer, offscreen. Needs a GPU; run with `--ignored`.
#[test]
#[ignore]
fn the_picture_matches_the_gpu_renderer_s_time_row() {
    let Some(mut renderer) = renderer("wgpu") else {
        eprintln!("no GPU adapter: nothing to compare");
        return;
    };
    let diffs: Vec<Diff> = cases()
        .iter()
        .map(|c| compare(&mut renderer, Blend::Linear, c))
        .collect();
    let worst = report("wgpu", &diffs);
    for d in &diffs {
        assert!(d.drawn > 100, "nothing drawn: {}", d.drawn);
        assert!(d.over8 * 200 <= d.pixels, "{} of {}", d.over8, d.pixels);
    }
    assert!(worst <= 64, "{worst}");
}

/// Draws `root` offscreen over a cleared (transparent) window and returns the pixels.
fn shot(
    renderer: &mut iced::Renderer,
    root: &mut Element<'_, Message>,
    window: Size,
    scale: f32,
) -> (Vec<u8>, Size<u32>) {
    let mut tree = Tree::new(&*root);
    let node = root
        .as_widget_mut()
        .layout(&mut tree, renderer, &Limits::new(Size::ZERO, window));
    iced::advanced::Renderer::reset(renderer, Rectangle::with_size(window));
    root.as_widget().draw(
        &tree,
        renderer,
        &iced::Theme::Dark,
        &Style {
            text_color: Color::WHITE,
        },
        Layout::new(&node),
        mouse::Cursor::Unavailable,
        &Rectangle::with_size(window),
    );
    let physical = Size::new(
        (window.width * scale).round() as u32,
        (window.height * scale).round() as u32,
    );
    (
        renderer.screenshot(physical, scale, Color::TRANSPARENT),
        physical,
    )
}

/// The window as macOS draws it under the picture: a root that paints the background, a bar
/// surface, and the time row in a hole. Everything is opaque but the hole, which is clear.
fn hole_in(renderer: &mut iced::Renderer, scale: f32) {
    use crate::patch::{Mode, Shared};
    use crate::ui::widgets::hole::{hole, punched};
    let shared = Shared::new(Mode::Under);
    shared.set_window(1);
    let p = Pal::DARK;
    let paints = Accent::target(Some(rgb(0xD8343F)), &p).paints(&p);
    let ink = Ink {
        on: paints.on,
        dim: paints.on65,
        on22: paints.on22,
        play_bg: p.primary,
        play_fg: p.on_primary,
        off: false,
    };
    let clock = Clock {
        duration_ms: 213_000,
        position_ms: 83_000,
        seeking: None,
        remaining: false,
    };
    let look = Look {
        kind: Kind::Wide,
        scale,
        fill: paints.fill,
        on: ink.on,
        on22: ink.on22,
        dim: ink.dim,
        caption: CAPTION,
        duration_ms: clock.duration_ms,
        seeking: None,
        remaining: false,
        handle: true,
        below: 0.0,
        position_ms: clock.position_ms,
    };
    let row = hole(shared.clone(), look, time_row_of(clock, ink, p));
    let bar = punched(
        shared.clone(),
        Some(paints.fill),
        false,
        container(container(row).width(Length::Fixed(420.0)))
            .padding(Padding {
                top: 23.0,
                left: 300.0,
                right: 0.0,
                bottom: 0.0,
            })
            .width(Length::Fill)
            .height(Length::Fixed(64.0)),
    );
    let page = container(iced::widget::Space::new())
        .width(Length::Fill)
        .height(Length::Fixed(100.0));
    let mut root: Element<'_, Message> = punched(
        shared.clone(),
        Some(p.bg),
        true,
        iced::widget::column![page, bar],
    )
    .into();
    let window = Size::new(800.0, 164.0);
    let (pixels, size) = shot(renderer, &mut root, window, scale);
    let hole = shared.frame_hole().expect("a hole was drawn");
    assert!(shared.live_at(0));
    let (hx0, hy0) = ((hole.x * scale) as u32, (hole.y * scale) as u32);
    let (hx1, hy1) = (
        ((hole.x + hole.width) * scale) as u32,
        ((hole.y + hole.height) * scale) as u32,
    );
    assert_eq!((hx0, hy0), ((300.0 * scale) as u32, (123.0 * scale) as u32));
    let (mut clear, mut opaque, mut other) = (0, 0, 0);
    for y in 0..size.height {
        for x in 0..size.width {
            let a = pixels[((y * size.width + x) * 4 + 3) as usize];
            let inside = (hx0..hx1).contains(&x) && (hy0..hy1).contains(&y);
            match (inside, a) {
                (true, 0) => clear += 1,
                (false, 255) => opaque += 1,
                _ => other += 1,
            }
        }
    }
    assert_eq!(
        other, 0,
        "pixels neither opaque outside nor clear inside the hole"
    );
    assert_eq!(clear, (hx1 - hx0) * (hy1 - hy0));
    assert!(opaque > 0);
    // The next frame without the hole: the picture goes, nothing waits for it.
    let mut plain: Element<'_, Message> = punched(
        shared.clone(),
        Some(p.bg),
        true,
        container(iced::widget::Space::new())
            .width(Length::Fill)
            .height(Length::Fill),
    )
    .into();
    let (pixels, _) = shot(renderer, &mut plain, window, scale);
    assert!(shared.frame_hole().is_none() && !shared.live_at(0));
    assert!(pixels.chunks(4).all(|c| c[3] == 255));
}

#[test]
fn the_window_leaves_a_clear_hole_for_the_picture_and_nothing_else() {
    let mut renderer = renderer("tiny-skia").expect("software renderer");
    for scale in [1.0, 2.0] {
        hole_in(&mut renderer, scale);
    }
}

/// The same with the GPU renderer macOS uses. Needs a GPU; run with `--ignored`.
#[test]
#[ignore]
fn the_gpu_renderer_leaves_a_clear_hole_for_the_picture_and_nothing_else() {
    let Some(mut renderer) = renderer("wgpu") else {
        eprintln!("no GPU adapter: nothing to check");
        return;
    };
    for scale in [1.0, 2.0] {
        hole_in(&mut renderer, scale);
    }
}
