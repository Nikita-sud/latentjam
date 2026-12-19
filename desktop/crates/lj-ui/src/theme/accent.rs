// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: composeApp/.../app/TrackAccent.kt (toContainer, the 0.179 crossover), PlayerCloud.kt
// (pastelForLightSurface, toHsl), BrowseStyle.kt (accentInk), AppComponents.kt
// (miniPlayerSurfaceColor), core/playback/.../TrackColorSeed.kt (identityTrackColorSeed).

//! The track's accent colour, worked out as the phone does it. Compose mixes colours in Oklab
//! (`androidx.compose.ui.graphics.lerp`) and keeps sRGB colours as 8-bit values, so this does the
//! same: every mix goes through Oklab and lands on whole 8-bit channels.

use std::time::{Duration, Instant};

use iced::Color;

use super::{alpha, Pal};

/// An 8-bit sRGB colour as Compose stores one (channel × 255, rounded half up).
pub fn quantize(c: Color) -> Color {
    let q = |v: f32| ((v.clamp(0.0, 1.0) * 255.0 + 0.5) as u32).min(255) as f32 / 255.0;
    Color {
        r: q(c.r),
        g: q(c.g),
        b: q(c.b),
        a: q(c.a),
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

/// sRGB → Oklab (L, a, b).
pub fn to_oklab(c: Color) -> [f32; 3] {
    let (r, g, b) = (to_linear(c.r), to_linear(c.g), to_linear(c.b));
    let l = 0.412_221_47 * r + 0.536_332_54 * g + 0.051_445_99 * b;
    let m = 0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b;
    let s = 0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b;
    let (l, m, s) = (l.cbrt(), m.cbrt(), s.cbrt());
    [
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    ]
}

/// Oklab → sRGB, clamped into the gamut.
pub fn from_oklab(lab: [f32; 3], a: f32) -> Color {
    let [ll, aa, bb] = lab;
    let l = ll + 0.396_337_78 * aa + 0.215_803_76 * bb;
    let m = ll - 0.105_561_346 * aa - 0.063_854_17 * bb;
    let s = ll - 0.089_484_18 * aa - 1.291_485_5 * bb;
    let (l, m, s) = (l * l * l, m * m * m, s * s * s);
    let r = 4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_94 * s;
    let g = -1.268_438 * l + 2.609_757_4 * m - 0.341_319_38 * s;
    let b = -0.004_196_086_3 * l - 0.703_418_6 * m + 1.707_614_7 * s;
    Color {
        r: from_linear(r.clamp(0.0, 1.0)).clamp(0.0, 1.0),
        g: from_linear(g.clamp(0.0, 1.0)).clamp(0.0, 1.0),
        b: from_linear(b.clamp(0.0, 1.0)).clamp(0.0, 1.0),
        a,
    }
}

/// Compose's `lerp(start, stop, fraction)`: in Oklab, the result an 8-bit sRGB colour.
pub fn lerp(start: Color, stop: Color, t: f32) -> Color {
    let (a, b) = (to_oklab(start), to_oklab(stop));
    let mix = |x: f32, y: f32| x + (y - x) * t;
    quantize(from_oklab(
        [mix(a[0], b[0]), mix(a[1], b[1]), mix(a[2], b[2])],
        mix(start.a, stop.a),
    ))
}

/// Compose's `Color.luminance()`: relative luminance of the linear channels.
pub fn luminance(c: Color) -> f32 {
    let v = 0.2126 * to_linear(c.r) as f64
        + 0.7152 * to_linear(c.g) as f64
        + 0.0722 * to_linear(c.b) as f64;
    v.clamp(0.0, 1.0) as f32
}

/// Compose's `Color.hsl(hue, saturation, lightness)`.
pub fn hsl(h: f32, s: f32, l: f32) -> Color {
    let component = |n: f32| {
        let k = (n + h / 30.0) % 12.0;
        let a = s * l.min(1.0 - l);
        l - a * (-1.0f32).max((k - 3.0).min(9.0 - k).min(1.0))
    };
    quantize(Color {
        r: component(0.0),
        g: component(8.0),
        b: component(4.0),
        a: 1.0,
    })
}

/// PlayerCloud.kt `toHsl`: `None` for a grey (no hue).
pub fn to_hsl(c: Color) -> Option<(f32, f32, f32)> {
    let (r, g, b) = (c.r, c.g, c.b);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;
    let lightness = (max + min) / 2.0;
    if delta == 0.0 {
        return None;
    }
    let saturation = delta / (1.0 - (2.0 * lightness - 1.0).abs());
    let hue = if max == r {
        60.0 * (((g - b) / delta) % 6.0)
    } else if max == g {
        60.0 * (((b - r) / delta) + 2.0)
    } else {
        60.0 * (((r - g) / delta) + 4.0)
    };
    Some((
        ((hue % 360.0) + 360.0) % 360.0,
        saturation.clamp(0.0, 1.0),
        lightness.clamp(0.0, 1.0),
    ))
}

/// PlayerCloud.kt `pastelForLightSurface`.
pub fn pastel_for_light_surface(c: Color) -> Color {
    match to_hsl(c) {
        None => quantize(Color::from_rgb(0.90, 0.90, 0.91)),
        Some((h, s, _)) => hsl(h, s.clamp(0.35, 0.70), 0.88),
    }
}

/// TrackAccent.kt `toContainer`: the seed tamed into a surface text can sit on.
pub fn to_container(seed: Color, dark: bool) -> Color {
    if dark {
        lerp(seed, Color::BLACK, 0.45)
    } else {
        pastel_for_light_surface(seed)
    }
}

/// TrackColorSeed.kt `identityTrackColorSeed`: a stable hue from the id (UTF-16 units, Kotlin's
/// wrapping `Int`), saturation 0.42, lightness 0.5.
pub fn identity_seed(id: &str) -> Color {
    let mut hash: i32 = 0;
    for unit in id.encode_utf16() {
        hash = hash.wrapping_mul(31).wrapping_add(unit as i32);
    }
    // Kotlin's ((h % 360) + 360) % 360.
    let hue = hash.rem_euclid(360);
    hsl(hue as f32, 0.42, 0.5)
}

/// The two values the phone animates: the toned surface and the raw seed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Accent {
    pub container: Color,
    pub vivid: Color,
}

impl Accent {
    /// The target for `seed` (`None`: the theme's own neutral, as the phone's fallback).
    pub fn target(seed: Option<Color>, p: &Pal) -> Accent {
        match seed {
            Some(seed) => Accent {
                container: to_container(seed, p.dark),
                vivid: seed,
            },
            None => Accent {
                container: p.primary_container,
                vivid: p.primary_container,
            },
        }
    }

    pub fn lerp(self, other: Accent, t: f32) -> Accent {
        Accent {
            container: lerp(self.container, other.container, t),
            vivid: lerp(self.vivid, other.vivid, t),
        }
    }

    /// Everything painted with the accent, for this frame's values, the cloud at Normal.
    pub fn paints(self, p: &Pal) -> Paints {
        self.paints_at(p, CLOUD_NORMAL)
    }

    /// [`Accent::paints`] with the cloud at `cloud` times its Normal strength (Appearance.kt
    /// `CloudStrength.alphaScale`).
    pub fn paints_at(self, p: &Pal, cloud: f32) -> Paints {
        // AppComponents.kt `miniPlayerSurfaceColor`: the floor is surfaceContainer (a darker
        // one under Pure black).
        let (floor, share) = (p.cont, if p.dark { 0.72 } else { 0.35 });
        let fill = lerp(floor, self.container, share);
        // 0.179: where black and white have equal contrast on the surface.
        let on = if luminance(fill) > 0.179 {
            Color::BLACK
        } else {
            Color::WHITE
        };
        let ink = if p.dark {
            lerp(self.vivid, Color::WHITE, 0.7)
        } else {
            lerp(self.vivid, Color::BLACK, 0.7)
        };
        Paints {
            fill,
            on,
            on65: alpha(on, 0.65),
            on22: alpha(on, 0.22),
            border: alpha(ink, 0.14),
            ink,
            row: alpha(ink, if p.dark { 0.10 } else { 0.08 }),
            cloud: cloud_paint(self.vivid, p, cloud),
            vivid: self.vivid,
        }
    }
}

/// The accent's colours on screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Paints {
    /// The player bar.
    pub fill: Color,
    /// Text and icons on the bar, and the same at 65 % and 22 %.
    pub on: Color,
    pub on65: Color,
    pub on22: Color,
    /// The bar's top line.
    pub border: Color,
    /// The playing row's title.
    pub ink: Color,
    /// The playing row's background.
    pub row: Color,
    /// The top of the page's cloud.
    pub cloud: Color,
    /// The accent itself (For You's hero is washed with it).
    pub vivid: Color,
}

/// Normal's scale of the cloud (`CloudStrength.NORMAL.alphaScale`).
pub const CLOUD_NORMAL: f32 = 1.0;

/// The cloud's opacity at its top at Normal, dark and light.
const CLOUD_ALPHA_DARK: f32 = 0.26;
const CLOUD_ALPHA_LIGHT: f32 = 0.20;

/// What the page's words hold on the cloud where it is densest (its top): the text colour 4.5:1,
/// the body text contrast; the secondary colour never less than at Normal, nor than 3:1 where
/// Normal gives more.
pub const CLOUD_TEXT_CONTRAST: f32 = 4.5;
pub const CLOUD_DIM_CONTRAST: f32 = 3.0;

/// PlayerCloud.kt `contrastRatio`: WCAG contrast of two opaque colours, 1..21.
pub fn contrast(a: Color, b: Color) -> f32 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// PlayerCloud.kt `Color.over`: `c` at `a` over an opaque `floor`, mixed in sRGB as Compose and
/// the software renderer mix.
pub fn over(c: Color, floor: Color, a: f32) -> Color {
    Color {
        r: c.r * a + floor.r * (1.0 - a),
        g: c.g * a + floor.g * (1.0 - a),
        b: c.b * a + floor.b * (1.0 - a),
        a: 1.0,
    }
}

/// The same mixed in linear light, as the GPU renderer blends into an sRGB surface.
pub fn over_linear(c: Color, floor: Color, a: f32) -> Color {
    let mix = |x: f32, y: f32| from_linear(to_linear(x) * a + to_linear(y) * (1.0 - a));
    Color {
        r: mix(c.r, floor.r),
        g: mix(c.g, floor.g),
        b: mix(c.b, floor.b),
        a: 1.0,
    }
}

/// `text`'s contrast on `c` at `a` over `floor`, the lower of the two ways of mixing.
pub fn contrast_over(text: Color, c: Color, floor: Color, a: f32) -> f32 {
    contrast(text, over(c, floor, a)).min(contrast(text, over_linear(c, floor, a)))
}

/// `c` with its HSL lightness stepped by 0.02 (PlayerCloud.kt `liftForDarkCloud`'s step) away
/// from the text until `holds` it: darker on the dark theme, lighter on the light one. A grey
/// stays grey.
fn step_until(c: Color, dark: bool, holds: impl Fn(Color) -> bool) -> Color {
    let (h, s, start) = to_hsl(c).unwrap_or((0.0, 0.0, c.r.max(c.g).max(c.b)));
    let mut l = start;
    let mut out = c;
    while !holds(out) && (if dark { l > 0.0 } else { l < 1.0 }) {
        l = if dark {
            (l - 0.02).max(0.0)
        } else {
            (l + 0.02).min(1.0)
        };
        out = hsl(h, s, l);
    }
    out
}

thread_local! {
    /// The last cloud worked out: a view asks for the paints several times a frame.
    static CLOUD: std::cell::Cell<Option<([u32; 6], Color)>> = const { std::cell::Cell::new(None) };
}

/// The page's cloud for `vivid` at `scale` times Normal: the accent, darkened (dark theme) or
/// lightened (light theme) only as far as the words on it need, at the cloud's opacity.
pub fn cloud_paint(vivid: Color, p: &Pal, scale: f32) -> Color {
    let base = if p.dark {
        CLOUD_ALPHA_DARK
    } else {
        CLOUD_ALPHA_LIGHT
    };
    let a = (base * scale).clamp(0.0, 1.0);
    if a <= 0.0 {
        return Color::TRANSPARENT;
    }
    let key = [
        vivid.r.to_bits(),
        vivid.g.to_bits(),
        vivid.b.to_bits(),
        p.bg.r.to_bits() ^ u32::from(p.dark),
        a.to_bits(),
        p.dim.r.to_bits(),
    ];
    if let Some((k, c)) = CLOUD.with(|c| c.get()) {
        if k == key {
            return c;
        }
    }
    let on_holds = |c: Color| contrast_over(p.on, c, p.bg, base) >= CLOUD_TEXT_CONTRAST;
    let normal = step_until(vivid, p.dark, on_holds);
    let dim_floor = contrast_over(p.dim, normal, p.bg, base).min(CLOUD_DIM_CONTRAST);
    let colour = step_until(vivid, p.dark, |c| {
        contrast_over(p.on, c, p.bg, a) >= CLOUD_TEXT_CONTRAST
            && contrast_over(p.dim, c, p.bg, a) >= dim_floor - 1e-4
    });
    let out = alpha(colour, a);
    CLOUD.with(|c| c.set(Some((key, out))));
    out
}

/// PlayerCloud.kt `liftForDarkSurface`: at least 0.45 light and 0.45 saturated, same hue; a grey
/// stays grey, only brighter.
pub fn lift_for_dark_surface(c: Color) -> Color {
    match to_hsl(c) {
        None => {
            let grey = c.r.max(0.45);
            Color::from_rgb(grey, grey, grey)
        }
        Some((h, s, l)) => hsl(h, s.max(0.45), l.max(0.45)),
    }
}

/// PlayerCloud.kt `inkForLightSurface`: the same hue at most 0.5 light, darkened until it
/// holds 3:1 on `surface`.
pub fn ink_for_light_surface(c: Color, surface: Color) -> Color {
    let (h, s, l) = to_hsl(c).unwrap_or((0.0, 0.0, c.r));
    let mut l = l.min(0.5);
    let mut ink = hsl(h, s, l);
    while contrast(ink, surface) < 3.0 && l > 0.0 {
        l = (l - 0.02).max(0.0);
        ink = hsl(h, s, l);
    }
    ink
}

/// App.kt's control ink for the custom colour `custom` on `p`, and what reads on it. The phone
/// writes #141414 or white on it at luminance 0.4; here black or white at 0.179, where the
/// two have equal contrast, so a filled button's words hold 4.58:1 or more on any ink.
pub fn control_ink(custom: Color, p: &Pal) -> (Color, Color) {
    let ink = if p.dark {
        lift_for_dark_surface(custom)
    } else {
        ink_for_light_surface(custom, p.bg)
    };
    let on = if luminance(ink) > 0.179 {
        Color::BLACK
    } else {
        Color::WHITE
    };
    (ink, on)
}

/// Compose's `FastOutSlowInEasing`: cubic-bezier(0.4, 0, 0.2, 1).
pub fn fast_out_slow_in(t: f32) -> f32 {
    cubic_bezier(0.4, 0.0, 0.2, 1.0, t)
}

/// Motion.kt's `NavigationEasing`, cubic-bezier(0.16, 1, 0.3, 1): a quick start and a smooth
/// stop, with no overshoot.
pub fn navigation(t: f32) -> f32 {
    cubic_bezier(0.16, 1.0, 0.3, 1.0, t)
}

fn cubic_bezier(x1: f32, y1: f32, x2: f32, y2: f32, t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    let bez = |a: f32, b: f32, s: f32| {
        let u = 1.0 - s;
        3.0 * u * u * s * a + 3.0 * u * s * s * b + s * s * s
    };
    // Bisection on x(s) = t: monotonic for these control points.
    let (mut lo, mut hi) = (0.0f32, 1.0f32);
    for _ in 0..24 {
        let mid = (lo + hi) / 2.0;
        if bez(x1, x2, mid) < t {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    bez(y1, y2, (lo + hi) / 2.0)
}

/// The 220 ms cross-fade between two accents.
#[derive(Clone, Copy, Debug)]
pub struct Fade {
    from: Accent,
    to: Accent,
    start: Instant,
    duration: Duration,
}

impl Fade {
    pub fn settled(a: Accent) -> Fade {
        Fade {
            from: a,
            to: a,
            start: Instant::now() - Duration::from_secs(1),
            duration: Duration::from_millis(super::motion::APPEAR_MS),
        }
    }

    /// Starts towards `to` from wherever the fade is `now`.
    pub fn go(&mut self, to: Accent, now: Instant) {
        if to == self.to {
            return;
        }
        self.from = self.at(now);
        self.to = to;
        self.start = now;
    }

    /// Jumps (a theme switch: there is nothing to fade from).
    pub fn snap(&mut self, to: Accent) {
        *self = Fade::settled(to);
    }

    pub fn at(&self, now: Instant) -> Accent {
        let t =
            now.saturating_duration_since(self.start).as_secs_f32() / self.duration.as_secs_f32();
        if t >= 1.0 {
            return self.to;
        }
        self.from.lerp(self.to, fast_out_slow_in(t))
    }

    pub fn running(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.start) < self.duration
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::rgb;

    fn hex(c: Color) -> u32 {
        let ch = |v: f32| (v * 255.0).round() as u32;
        (ch(c.r) << 16) | (ch(c.g) << 8) | ch(c.b)
    }

    /// Within one step of 255 per channel of the value Compose computed: Compose converts
    /// through XYZ D50 with its own matrices, so a channel can land one step away.
    fn near(got: Color, want: u32) -> bool {
        let g = hex(got);
        (0..3).all(|i| {
            let a = ((g >> (8 * i)) & 0xFF) as i32;
            let b = ((want >> (8 * i)) & 0xFF) as i32;
            (a - b).abs() <= 1
        })
    }

    /// Values printed by Compose 1.11.1 itself (ui-graphics-desktop: `lerp`, `luminance`,
    /// `Color.hsl`) with the Kotlin formulas of TrackAccent.kt, PlayerCloud.kt, BrowseStyle.kt and
    /// AppComponents.kt around them. Columns: seed, dark container, dark bar, dark bar luminance,
    /// dark ink, light container, light bar, light bar luminance, light ink.
    /// Channels may differ from Compose by one 8-bit step (its Oklab matrices are float32);
    /// one step of green near white moves luminance by about 0.0055.
    const LUM_STEP: f32 = 0.007;

    type Reference = (u32, u32, u32, f32, u32, u32, u32, f32, u32);
    const COMPOSE: [Reference; 8] = [
        (
            0xD8343F, 0x5F1116, 0x4A1617, 0.02092, 0xFBC7C4, 0xF5CCCE, 0xFCEDEE, 0.87437, 0x250304,
        ),
        (
            0x1E90FF, 0x073D71, 0x113256, 0.03072, 0xC3E0FF, 0xCBE1F6, 0xEDF4FC, 0.89734, 0x01152E,
        ),
        (
            0x808080, 0x353535, 0x2C2C2C, 0.02519, 0xD7D7D7, 0xE6E6E8, 0xF6F6F7, 0.92220, 0x121212,
        ),
        (
            0xFAD228, 0x6F5C0C, 0x544717, 0.06453, 0xFDF3CC, 0xF6EECB, 0xFCF9ED, 0.94561, 0x2D2402,
        ),
        (
            0x14A05A, 0x044423, 0x10361F, 0.02847, 0xC3E3CC, 0xCBF6E0, 0xEDFCF4, 0.94157, 0x011909,
        ),
        (
            0x783CC8, 0x311557, 0x281744, 0.01481, 0xD3C7F2, 0xDECFF2, 0xF3EEFB, 0.87169, 0x100421,
        ),
        (
            0xFFFFFF, 0x717171, 0x555555, 0.09084, 0xFFFFFF, 0xE6E6E8, 0xF6F6F7, 0.92220, 0x2E2E2E,
        ),
        (
            0x0A0A0A, 0x020202, 0x050505, 0.00152, 0xACACAC, 0xE6E6E8, 0xF6F6F7, 0.92220, 0x000000,
        ),
    ];

    #[test]
    fn accent_matches_compose() {
        for (seed, cd, bd, ld, id, cl, bl, ll, il) in COMPOSE {
            let seed = rgb(seed);
            let dark = Accent::target(Some(seed), &Pal::DARK);
            assert!(near(dark.container, cd), "dark container of {seed:?}");
            let pd = dark.paints(&Pal::DARK);
            assert!(
                near(pd.fill, bd),
                "dark bar of {seed:?}: {:06X}",
                hex(pd.fill)
            );
            assert!((luminance(pd.fill) - ld).abs() < LUM_STEP);
            assert!(
                near(pd.ink, id),
                "dark ink of {seed:?}: {:06X}",
                hex(pd.ink)
            );
            assert_eq!(pd.on, Color::WHITE);
            let light = Accent::target(Some(seed), &Pal::LIGHT);
            assert!(near(light.container, cl), "light container of {seed:?}");
            let pl = light.paints(&Pal::LIGHT);
            assert!(
                near(pl.fill, bl),
                "light bar of {seed:?}: {:06X}",
                hex(pl.fill)
            );
            assert!(
                (luminance(pl.fill) - ll).abs() < LUM_STEP,
                "light bar luminance of {seed:?}: {} vs {ll} ({:06X} {:06X})",
                luminance(pl.fill),
                hex(pl.fill),
                hex(light.container)
            );
            assert!(
                near(pl.ink, il),
                "light ink of {seed:?}: {:06X}",
                hex(pl.ink)
            );
            assert_eq!(pl.on, Color::BLACK);
        }
    }

    #[test]
    fn hsl_matches_compose() {
        for (h, want) in [
            (0.0, 0xB54A4A),
            (17.0, 0xB5684A),
            (123.0, 0x4AB54F),
            (216.0, 0x4A75B5),
            (359.0, 0xB54A4C),
        ] {
            assert_eq!(hex(hsl(h, 0.42, 0.5)), want, "hue {h}");
        }
    }

    #[test]
    fn identity_hue_wraps_like_kotlin() {
        // Kotlin: hash = hash * 31 + char.code over UTF-16 units, Int overflow, then a positive
        // remainder. Hues printed by the same loop on the JVM.
        let hue_of = |id: &str| {
            let mut hash: i32 = 0;
            for u in id.encode_utf16() {
                hash = hash.wrapping_mul(31).wrapping_add(u as i32);
            }
            hash.rem_euclid(360)
        };
        assert_eq!(hue_of("track-a"), 95);
        assert_eq!(hue_of("/home/listener/Music/01 mp3 660.mp3"), 335);
        assert_eq!(hue_of("Группа"), 266);
        assert_eq!(identity_seed("track-a"), hsl(95.0, 0.42, 0.5));
    }

    #[test]
    fn oklab_midpoint_matches_compose() {
        assert!(near(lerp(rgb(0xD8343F), rgb(0x1E90FF), 0.5), 0x9C75A4));
    }

    #[test]
    fn no_seed_falls_back_to_the_neutral_container() {
        let a = Accent::target(None, &Pal::DARK);
        assert_eq!(a.container, Pal::DARK.primary_container);
    }

    #[test]
    fn easing_ends_and_is_monotonic() {
        assert!(fast_out_slow_in(0.0).abs() < 1e-4);
        assert!((fast_out_slow_in(1.0) - 1.0).abs() < 1e-4);
        let mut last = 0.0;
        for i in 1..=20 {
            let v = fast_out_slow_in(i as f32 / 20.0);
            assert!(v >= last);
            last = v;
        }
        // FastOutSlowIn is past the middle early.
        assert!(fast_out_slow_in(0.5) > 0.7);
    }

    #[test]
    fn fade_reaches_its_target() {
        let a = Accent::target(Some(rgb(0xD8343F)), &Pal::DARK);
        let b = Accent::target(Some(rgb(0x1E90FF)), &Pal::DARK);
        let mut f = Fade::settled(a);
        let t0 = Instant::now();
        f.go(b, t0);
        assert!(f.running(t0 + Duration::from_millis(100)));
        assert!(!f.running(t0 + Duration::from_millis(230)));
        assert_eq!(f.at(t0 + Duration::from_millis(300)), b);
        let mid = f.at(t0 + Duration::from_millis(110));
        assert_ne!(mid, a);
        assert_ne!(mid, b);
    }
}
