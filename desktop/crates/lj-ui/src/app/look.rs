// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: composeApp/.../app/Appearance.kt (CloudStrength, PlayerBackground, the custom palette),
// AppSettings.kt (TrackColorMode), App.kt (`LatentJamAppTheme`: Pure black, the control ink),
// TrackAccent.kt (`rememberTrackAccentState`: the seed of each colour mode), PlayerCloud.kt
// (`PlayerCoverBackdrop`).

//! Settings → Appearance beyond the theme and the shape: where the player's colour comes from,
//! Pure black, the cloud's strength and the player's background, kept in `ui-settings.json` in
//! the phone's own words for them, so a backup carries them both ways.

use iced::widget::image;
use iced::Color;
use lj_backup::settings::{CloudStrength, PlayerBackground, TrackColorMode, CUSTOM_ACCENT_PALETTE};

use super::App;
use crate::covers::{FileKey, Thumb};
use crate::theme::accent::{contrast_over, control_ink};
use crate::theme::Pal;

/// Settings → Appearance's choices.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lk {
    /// Player colors.
    Colors(TrackColorMode),
    /// The custom colour, ARGB, one of [`CUSTOM_ACCENT_PALETTE`].
    Accent(i64),
    PureBlack(bool),
    Cloud(CloudStrength),
    Background(PlayerBackground),
}

/// The colour modes the desktop offers, in the phone's order. SMART's colours need the sound
/// analysis' vectors, which the window cannot read: see [`App::track_color_mode`].
pub const OFFERED_COLOR_MODES: [TrackColorMode; 3] = [
    TrackColorMode::Dynamic,
    TrackColorMode::Theme,
    TrackColorMode::Custom,
];

/// `CloudStrength.alphaScale` (Appearance.kt:15-18).
pub fn alpha_scale(c: CloudStrength) -> f32 {
    match c {
        CloudStrength::Off => 0.0,
        CloudStrength::Soft => 0.5,
        CloudStrength::Normal => 1.0,
        CloudStrength::Vivid => 1.45,
    }
}

/// `trackColorModeFromPersisted`: anything unknown is Artwork (AppSettings.kt:158).
pub fn color_mode_of(stored: &str) -> TrackColorMode {
    TrackColorMode::from_persisted(stored).unwrap_or(TrackColorMode::Dynamic)
}

/// The stored cloud strength; anything unknown is Normal, the phone's default.
pub fn cloud_of(stored: &str) -> CloudStrength {
    CloudStrength::ALL
        .into_iter()
        .find(|c| c.persisted() == stored)
        .unwrap_or(CloudStrength::Normal)
}

/// The stored player background; anything unknown is Cloud, the phone's default.
pub fn background_of(stored: &str) -> PlayerBackground {
    PlayerBackground::ALL
        .into_iter()
        .find(|b| b.persisted() == stored)
        .unwrap_or(PlayerBackground::Cloud)
}

/// An ARGB long of the palette as a colour; one outside it is the palette's first, as
/// `decodeAppearance` reads it.
pub fn accent_color(argb: i64) -> Color {
    let argb = if CUSTOM_ACCENT_PALETTE.contains(&argb) {
        argb
    } else {
        CUSTOM_ACCENT_PALETTE[0]
    };
    crate::theme::rgb((argb & 0xFF_FFFF) as u32)
}

/// The palette of the theme `dark` with these settings: Pure black on the dark one, and the
/// controls in the listener's colour under Custom.
pub fn palette(dark: bool, settings: &crate::settings::Settings) -> Pal {
    let mut p = Pal::of(dark);
    if dark && settings.pure_black {
        p = p.pure_black();
    }
    if color_mode_of(&settings.track_colors) == TrackColorMode::Custom {
        (p.control, p.on_control) = control_ink(accent_color(settings.custom_accent), &p);
    }
    p
}

/// The phone's backdrop source size (`BACKDROP_SOURCE_PX`, PlayerCloud.kt:333).
pub const BACKDROP_SOURCE_PX: u16 = 24;
/// The blurred picture's side: the source scaled four times, then blurred.
const BACKDROP_PX: usize = 96;
/// Three box passes of this radius (in [`BACKDROP_PX`] pixels) stand for the phone's 40 dp blur
/// of a 24 px picture filling the screen (PlayerCloud.kt:334): about two and a half source pixels.
const BACKDROP_BLUR: usize = 5;
/// The floor laid over the picture (`BACKDROP_DIM_DARK`, `BACKDROP_DIM_LIGHT`), at least.
const BACKDROP_DIM_DARK: f32 = 0.55;
const BACKDROP_DIM_LIGHT: f32 = 0.5;

/// The playing track's blurred cover, ready to draw.
#[derive(Clone, Debug)]
pub struct Backdrop {
    pub key: FileKey,
    pub picture: image::Handle,
    /// How much of the floor lies over it: the phone's, or more where the words need it.
    pub dim: f32,
    /// The theme it was dimmed for.
    pub dark: bool,
}

/// What the look keeps besides the settings.
#[derive(Debug, Default)]
pub struct LookState {
    pub backdrop: Option<Backdrop>,
    /// The source picture of the last backdrop, to dim it again for the other theme.
    source: Option<(FileKey, Vec<u8>)>,
}

/// `rgba` (`px` × `px`) scaled to [`BACKDROP_PX`] and blurred.
pub fn blurred(rgba: &[u8], px: usize) -> Vec<u8> {
    let n = BACKDROP_PX;
    let mut out = vec![0f32; n * n * 3];
    if px == 0 || rgba.len() < px * px * 4 {
        return vec![0; n * n * 4];
    }
    // Bilinear, sample centres matched.
    let at = |x: usize, y: usize, c: usize| rgba[(y * px + x) * 4 + c] as f32;
    let scale = px as f32 / n as f32;
    for y in 0..n {
        let sy = ((y as f32 + 0.5) * scale - 0.5).clamp(0.0, (px - 1) as f32);
        let (y0, fy) = (sy.floor() as usize, sy.fract());
        let y1 = (y0 + 1).min(px - 1);
        for x in 0..n {
            let sx = ((x as f32 + 0.5) * scale - 0.5).clamp(0.0, (px - 1) as f32);
            let (x0, fx) = (sx.floor() as usize, sx.fract());
            let x1 = (x0 + 1).min(px - 1);
            for c in 0..3 {
                let top = at(x0, y0, c) * (1.0 - fx) + at(x1, y0, c) * fx;
                let bottom = at(x0, y1, c) * (1.0 - fx) + at(x1, y1, c) * fx;
                out[(y * n + x) * 3 + c] = top * (1.0 - fy) + bottom * fy;
            }
        }
    }
    let mut tmp = vec![0f32; n * n * 3];
    for _ in 0..3 {
        box_pass(&out, &mut tmp, n, true);
        box_pass(&tmp, &mut out, n, false);
    }
    let mut bytes = Vec::with_capacity(n * n * 4);
    for px in out.chunks(3) {
        bytes.extend(px.iter().map(|v| v.round().clamp(0.0, 255.0) as u8));
        bytes.push(255);
    }
    bytes
}

/// One box blur along rows (`across`) or columns, edges held.
fn box_pass(src: &[f32], dst: &mut [f32], n: usize, across: bool) {
    let r = BACKDROP_BLUR as isize;
    let width = (2 * r + 1) as f32;
    for line in 0..n {
        for i in 0..n {
            let mut sum = [0f32; 3];
            for d in -r..=r {
                let j = (i as isize + d).clamp(0, n as isize - 1) as usize;
                let (x, y) = if across { (j, line) } else { (line, j) };
                for (c, s) in sum.iter_mut().enumerate() {
                    *s += src[(y * n + x) * 3 + c];
                }
            }
            let (x, y) = if across { (i, line) } else { (line, i) };
            for c in 0..3 {
                dst[(y * n + x) * 3 + c] = sum[c] / width;
            }
        }
    }
}

/// How much of `p`'s floor to lay over the blurred `rgba`: the phone's share, raised by 0.01
/// until the text colour holds 4.5:1 and the secondary colour 3:1 on every pixel, whichever way
/// the renderer mixes.
pub fn backdrop_dim(rgba: &[u8], p: &Pal) -> f32 {
    let mut dim = if p.dark {
        BACKDROP_DIM_DARK
    } else {
        BACKDROP_DIM_LIGHT
    };
    // The pixels that bound the contrast: the lightest and the darkest of each channel's sum
    // order would miss mixed hues, so every distinct pixel is checked.
    let mut pixels: Vec<[u8; 3]> = rgba.chunks(4).map(|c| [c[0], c[1], c[2]]).collect();
    pixels.sort_unstable();
    pixels.dedup();
    let holds = |dim: f32| {
        pixels.iter().all(|&[r, g, b]| {
            let under = Color::from_rgb8(r, g, b);
            contrast_over(p.on, p.bg, under, dim) >= 4.5
                && contrast_over(p.dim, p.bg, under, dim) >= 3.0
        })
    };
    while dim < 1.0 && !holds(dim) {
        dim = (dim + 0.01).min(1.0);
    }
    dim
}

impl App {
    /// Player colors as stored. SMART, which a phone backup can bring, is drawn as the phone
    /// draws a track SMART has not analysed: its identity colour.
    pub fn track_color_mode(&self) -> TrackColorMode {
        color_mode_of(&self.settings.track_colors)
    }

    pub fn cloud_strength(&self) -> CloudStrength {
        cloud_of(&self.settings.cloud)
    }

    pub fn player_background(&self) -> PlayerBackground {
        background_of(&self.settings.player_background)
    }

    /// The cloud's scale for [`crate::theme::accent::Accent::paints_at`].
    pub fn cloud_scale(&self) -> f32 {
        alpha_scale(self.cloud_strength())
    }

    /// The window's palette for the theme shown now.
    pub fn palette(&self) -> Pal {
        palette(self.is_dark(), &self.settings)
    }

    /// The accent's seed when the colour mode decides it without the cover: none under Theme,
    /// the listener's colour under Custom, under SMART the identity colour the phone gives a
    /// track SMART has not analysed (TrackAccent.kt:92-97, :197). `None`: the cover decides.
    pub(super) fn fixed_seed(&self) -> Option<Option<Color>> {
        match self.track_color_mode() {
            TrackColorMode::Theme => Some(None),
            TrackColorMode::Custom => Some(Some(accent_color(self.settings.custom_accent))),
            TrackColorMode::Smart => Some(
                self.ps
                    .track
                    .as_ref()
                    .map(|t| crate::theme::accent::identity_seed(&t.id.0)),
            ),
            TrackColorMode::Dynamic => None,
        }
    }

    /// The accent and the palette follow a change of the colour settings.
    fn recolor(&mut self) {
        self.apply_look();
        self.accent_for = None;
        self.on_player_change();
    }

    pub(super) fn update_look(&mut self, lk: Lk) -> iced::Task<super::Message> {
        let st = &mut self.settings;
        match lk {
            Lk::Colors(m) => st.track_colors = m.persisted().to_string(),
            Lk::Accent(a) => {
                if !CUSTOM_ACCENT_PALETTE.contains(&a) {
                    return iced::Task::none();
                }
                st.custom_accent = a;
            }
            Lk::PureBlack(on) => st.pure_black = on,
            Lk::Cloud(c) => st.cloud = c.persisted().to_string(),
            Lk::Background(b) => st.player_background = b.persisted().to_string(),
        }
        self.settings.save(&self.deps.dirs.data);
        self.recolor();
        iced::Task::none()
    }

    /// The blurred cover behind the big player, when it is chosen and the playing track's is
    /// ready; asks for the picture otherwise. `None`: the cloud, as the phone keeps it while a
    /// cover loads or when a track has none.
    pub fn backdrop(&self) -> Option<&Backdrop> {
        if self.player_background() != PlayerBackground::BlurredCover {
            return None;
        }
        let key = self.playing_key()?;
        if let Some(b) = self
            .look_state
            .backdrop
            .as_ref()
            .filter(|b| b.key == key && b.dark == self.look.p.dark)
        {
            return Some(b);
        }
        if self.has_no_picture(key) {
            return None;
        }
        let path = match self.playing_song() {
            Some(i) => self.lib.core[i].path.clone(),
            None => std::path::PathBuf::from(self.ps.track.as_ref()?.audio_uri.clone()?),
        };
        self.covers.request(backdrop_thumb(key), &path, false);
        None
    }

    /// A picture came from the cover workers: when it is a backdrop's source, the backdrop is
    /// made of it (once per track: a few milliseconds of arithmetic on 96 × 96 pixels).
    pub(super) fn note_backdrop(&mut self, thumb: Thumb, rgba: &[u8]) {
        if thumb != backdrop_thumb(thumb.key) {
            return;
        }
        self.look_state.source = Some((thumb.key, rgba.to_vec()));
        self.make_backdrop();
    }

    /// Drops the backdrop when it was made of one of these pictures.
    pub(super) fn forget_backdrop(&mut self, keys: &std::collections::HashSet<FileKey>) {
        let state = &mut self.look_state;
        state.source.take_if(|(key, _)| keys.contains(key));
        state.backdrop.take_if(|b| keys.contains(&b.key));
    }

    /// The backdrop from its source, for the theme shown now.
    pub(super) fn make_backdrop(&mut self) {
        let Some((key, rgba)) = &self.look_state.source else {
            return;
        };
        let pixels = blurred(rgba, BACKDROP_SOURCE_PX as usize);
        let p = self.look.p;
        let dim = backdrop_dim(&pixels, &p);
        self.look_state.backdrop = Some(Backdrop {
            key: *key,
            picture: image::Handle::from_rgba(BACKDROP_PX as u32, BACKDROP_PX as u32, pixels),
            dim,
            dark: p.dark,
        });
    }
}

/// The backdrop's source thumbnail: the phone's 24 px, square corners.
pub fn backdrop_thumb(key: FileKey) -> Thumb {
    Thumb {
        key,
        px: BACKDROP_SOURCE_PX,
        radius: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::accent::{contrast, Accent, CLOUD_DIM_CONTRAST, CLOUD_TEXT_CONTRAST};
    use crate::theme::rgb;

    /// Every floor the window has: dark, dark on Pure black, light.
    fn palettes() -> [Pal; 3] {
        [Pal::DARK, Pal::DARK.pure_black(), Pal::LIGHT]
    }

    /// Seeds over the whole wheel, every grey step and the palette.
    fn seeds() -> Vec<Color> {
        let mut out: Vec<Color> = CUSTOM_ACCENT_PALETTE
            .iter()
            .map(|a| accent_color(*a))
            .collect();
        for h in (0..360).step_by(15) {
            for (s, l) in [(1.0, 0.5), (1.0, 0.85), (0.6, 0.3), (0.3, 0.7), (1.0, 0.97)] {
                out.push(crate::theme::accent::hsl(h as f32, s, l));
            }
        }
        for g in (0..=255).step_by(17) {
            out.push(Color::from_rgb8(g, g, g));
        }
        out
    }

    #[test]
    fn pure_black_is_the_phones_scheme_and_only_for_the_dark_theme() {
        let b = Pal::DARK.pure_black();
        assert_eq!(b.bg, rgb(0x000000));
        assert_eq!(b.low, rgb(0x0A0A0A));
        assert_eq!(b.cont, rgb(0x0E0E0E));
        assert_eq!(b.high, rgb(0x161616));
        assert_eq!(b.highest, rgb(0x202020));
        assert_eq!(b.var, rgb(0x222222));
        assert_eq!(b.line, rgb(0x262626));
        // What the phone leaves alone stays.
        assert_eq!(
            (b.on, b.dim, b.primary),
            (Pal::DARK.on, Pal::DARK.dim, Pal::DARK.primary)
        );
        assert_eq!(Pal::LIGHT.pure_black(), Pal::LIGHT);
    }

    #[test]
    fn text_holds_on_every_surface_of_every_palette() {
        for p in palettes() {
            for surface in [p.bg, p.low, p.cont, p.high, p.highest, p.field] {
                assert!(contrast(p.on, surface) >= 4.5, "{p:?} {surface:?}");
                assert!(contrast(p.dim, surface) >= 4.5, "{p:?} {surface:?}");
            }
        }
    }

    #[test]
    fn the_custom_ink_reads_on_its_floor_and_its_words_on_it() {
        for p in palettes() {
            for a in CUSTOM_ACCENT_PALETTE {
                let (ink, on) = control_ink(accent_color(a), &p);
                for floor in [p.bg, p.cont, p.high] {
                    // A control against what it sits on: 3:1 (WCAG's non-text contrast).
                    assert!(contrast(ink, floor) >= 3.0, "{a:x} on {floor:?}");
                }
                assert!(contrast(on, ink) >= 4.5, "{a:x}: words on the ink");
                // The Play disc on the player bar, which wears the same colour toned.
                let bar = crate::theme::accent::Accent::target(Some(accent_color(a)), &p)
                    .paints(&p)
                    .fill;
                assert!(contrast(ink, bar) >= 3.0, "{a:x} on the bar {bar:?}");
            }
        }
    }

    #[test]
    fn the_custom_palette_is_the_phones_and_its_controls_take_it() {
        assert_eq!(
            CUSTOM_ACCENT_PALETTE.map(accent_color),
            [
                0xD8343F, 0xE8613C, 0xE39B2D, 0xD9C23A, 0x5DBB63, 0x2FB4A6, 0x3E8EDE, 0x5B6CF0,
                0x8B5CF6, 0xD45AA8
            ]
            .map(rgb)
        );
        let mut st = crate::settings::Settings::default();
        assert_eq!(palette(true, &st).control, Pal::DARK.primary);
        st.track_colors = "custom".into();
        st.custom_accent = 0xFF3E8EDE;
        let p = palette(true, &st);
        assert_ne!(p.control, Pal::DARK.primary);
        // The words keep their colour: only the controls take the ink.
        assert_eq!((p.primary, p.on), (Pal::DARK.primary, Pal::DARK.on));
        // One outside the palette is its first, as the phone reads it.
        assert_eq!(accent_color(0xFF123456), rgb(0xD8343F));
    }

    #[test]
    fn the_cloud_keeps_the_words_readable_at_every_strength() {
        for p in palettes() {
            for seed in seeds() {
                let normal = Accent::target(Some(seed), &p).paints_at(&p, 1.0).cloud;
                let normal_dim = contrast_over(p.dim, Color { a: 1.0, ..normal }, p.bg, normal.a);
                for c in CloudStrength::ALL {
                    let cloud = Accent::target(Some(seed), &p)
                        .paints_at(&p, alpha_scale(c))
                        .cloud;
                    if c == CloudStrength::Off {
                        assert_eq!(cloud.a, 0.0);
                        continue;
                    }
                    let solid = Color { a: 1.0, ..cloud };
                    assert!(
                        contrast_over(p.on, solid, p.bg, cloud.a) >= CLOUD_TEXT_CONTRAST,
                        "{c:?} {seed:?} on {p:?}"
                    );
                    let dim = contrast_over(p.dim, solid, p.bg, cloud.a);
                    assert!(
                        dim >= normal_dim.min(CLOUD_DIM_CONTRAST) - 1e-3,
                        "{c:?} {seed:?}: {dim} < {normal_dim}"
                    );
                }
            }
        }
    }

    #[test]
    fn the_cloud_strengths_are_the_phones() {
        assert_eq!(CloudStrength::ALL.map(alpha_scale), [0.0, 0.5, 1.0, 1.45]);
        let p = Pal::DARK;
        let seed = rgb(0x3E8EDE);
        let a = |c| {
            Accent::target(Some(seed), &p)
                .paints_at(&p, alpha_scale(c))
                .cloud
                .a
        };
        assert!((a(CloudStrength::Normal) - 0.26).abs() < 1e-6);
        assert!((a(CloudStrength::Soft) - 0.13).abs() < 1e-6);
        assert!((a(CloudStrength::Vivid) - 0.377).abs() < 1e-6);
    }

    #[test]
    fn a_backdrop_is_dimmed_until_the_words_hold() {
        // A white cover, a black one, and one of every colour.
        let white = vec![255u8; 24 * 24 * 4];
        let black: Vec<u8> = (0..24 * 24).flat_map(|_| [0, 0, 0, 255]).collect();
        let mixed: Vec<u8> = (0..24 * 24)
            .flat_map(|i| {
                [
                    (i * 7 % 256) as u8,
                    (i * 13 % 256) as u8,
                    (i * 29 % 256) as u8,
                    255,
                ]
            })
            .collect();
        for p in palettes() {
            for source in [&white, &black, &mixed] {
                let pixels = blurred(source, 24);
                assert_eq!(pixels.len(), 96 * 96 * 4);
                let dim = backdrop_dim(&pixels, &p);
                let phone = if p.dark { 0.55 } else { 0.5 };
                assert!(dim >= phone && dim <= 1.0);
                for c in pixels.chunks(4) {
                    let under = Color::from_rgb8(c[0], c[1], c[2]);
                    assert!(contrast_over(p.on, p.bg, under, dim) >= 4.5);
                    assert!(contrast_over(p.dim, p.bg, under, dim) >= 3.0);
                }
            }
        }
        // A black cover needs no more than the phone's dim on the dark floor.
        let pixels = blurred(&black, 24);
        assert!((backdrop_dim(&pixels, &Pal::DARK) - 0.55).abs() < 1e-6);
    }

    #[test]
    fn the_blur_spreads_an_edge_and_keeps_a_flat_picture_flat() {
        let flat: Vec<u8> = (0..24 * 24).flat_map(|_| [10, 200, 30, 255]).collect();
        assert!(blurred(&flat, 24)
            .chunks(4)
            .all(|c| c == [10, 200, 30, 255]));
        // Left half black, right half white: the middle is grey, the ends keep their colour.
        let edge: Vec<u8> = (0..24 * 24)
            .flat_map(|i| {
                if i % 24 < 12 {
                    [0, 0, 0, 255]
                } else {
                    [255, 255, 255, 255]
                }
            })
            .collect();
        let b = blurred(&edge, 24);
        let at = |x: usize| b[(48 * 96 + x) * 4];
        assert_eq!(at(0), 0);
        assert_eq!(at(95), 255);
        assert!(at(47) > 60 && at(47) < 195, "{}", at(47));
        assert!(at(40) < at(47) && at(47) < at(55));
    }
}
