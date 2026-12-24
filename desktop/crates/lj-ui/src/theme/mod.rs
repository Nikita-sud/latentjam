// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Design tokens: the colours of the phone's Theme.kt as the desktop memo's table lists them, the
//! sizes and radii (radii scaled by the Shape setting), and the type scale.

pub mod accent;
pub mod styles;

use iced::font::{Family, Weight};
use iced::{Color, Font};

/// A colour from `0xRRGGBB`.
pub const fn rgb(hex: u32) -> Color {
    Color {
        r: ((hex >> 16) & 0xFF) as f32 / 255.0,
        g: ((hex >> 8) & 0xFF) as f32 / 255.0,
        b: (hex & 0xFF) as f32 / 255.0,
        a: 1.0,
    }
}

/// `c` with its alpha multiplied by `a`.
pub fn alpha(c: Color, a: f32) -> Color {
    Color { a: c.a * a, ..c }
}

/// Every colour role of the window, for one of the two themes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pal {
    pub dark: bool,
    /// Window and sidebar.
    pub bg: Color,
    /// Text.
    pub on: Color,
    /// Secondary text.
    pub dim: Color,
    /// Queue / Lyrics panels.
    pub low: Color,
    /// Cards.
    pub cont: Color,
    /// Menus, dialogs, the queue card of the big player.
    pub high: Color,
    /// Recesses: slider tracks, tonal buttons, folder tiles.
    pub highest: Color,
    /// The cover placeholder's tile (surfaceVariant).
    pub var: Color,
    /// The placeholder's five bars (onSurfaceVariant @ 45 %).
    pub mark: Color,
    /// A selected chip.
    pub chip: Color,
    /// Lines and borders.
    pub line: Color,
    /// The border of a text field.
    pub outline: Color,
    /// The border of menus and dialogs.
    pub menu_border: Color,
    /// Main buttons (Play, Shuffle all) and their icon.
    pub primary: Color,
    pub on_primary: Color,
    /// The ink of the controls (switches, filled buttons, the Play discs): `primary`, or the
    /// listener's own colour under Player colors → Custom (the phone's `LocalControlInk`).
    pub control: Color,
    /// What reads on [`Pal::control`].
    pub on_control: Color,
    /// The phone's primaryContainer: the accent when a track has none.
    pub primary_container: Color,
    /// Row under the pointer.
    pub hover: Color,
    /// Selected row, active sidebar item.
    pub sel: Color,
    /// The 1 px line after a letter header.
    pub hair: Color,
    /// Text @ 22 %: the empty part of slider rails.
    pub on22: Color,
    /// The search field.
    pub field: Color,
    pub smart: Color,
    pub err: Color,
    pub scrim: Color,
}

impl Pal {
    pub const DARK: Pal = Pal {
        dark: true,
        bg: rgb(0x0B0B0B),
        on: rgb(0xF2F2F2),
        dim: rgb(0x9A9A9A),
        low: rgb(0x131313),
        cont: rgb(0x151515),
        high: rgb(0x1E1E1E),
        highest: rgb(0x282828),
        var: rgb(0x2A2A2A),
        mark: Color {
            a: 0.45,
            ..rgb(0x9A9A9A)
        },
        chip: rgb(0x262626),
        line: rgb(0x2E2E2E),
        outline: rgb(0x585858),
        menu_border: rgb(0x2E2E2E),
        primary: rgb(0xE6E6E6),
        on_primary: rgb(0x1A1A1A),
        control: rgb(0xE6E6E6),
        on_control: rgb(0x1A1A1A),
        primary_container: rgb(0x2E2E2E),
        hover: Color {
            a: 0.06,
            ..rgb(0xF2F2F2)
        },
        sel: Color {
            a: 0.10,
            ..rgb(0xF2F2F2)
        },
        hair: Color {
            a: 0.07,
            ..rgb(0xF2F2F2)
        },
        on22: Color {
            a: 0.22,
            ..rgb(0xF2F2F2)
        },
        field: rgb(0x151515),
        smart: rgb(0x7BD5E4),
        err: rgb(0xFFB4AB),
        scrim: Color {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 0.55,
        },
    };

    pub const LIGHT: Pal = Pal {
        dark: false,
        bg: rgb(0xF1F1F4),
        on: rgb(0x141414),
        // The phone's #2E2E2E, softened where it is secondary text; contrast stays >= 4.5:1.
        dim: rgb(0x5C5C5C),
        low: rgb(0xFFFFFF),
        cont: rgb(0xFFFFFF),
        high: rgb(0xFFFFFF),
        highest: rgb(0xE6E6EB),
        var: rgb(0xE3E3E8),
        mark: Color {
            a: 0.45,
            ..rgb(0x2E2E2E)
        },
        chip: rgb(0xE8E8E8),
        line: rgb(0xDCDCE2),
        outline: rgb(0x8A8A8A),
        menu_border: rgb(0x8A8A8A),
        primary: rgb(0x1F1F1F),
        on_primary: rgb(0xFFFFFF),
        control: rgb(0x1F1F1F),
        on_control: rgb(0xFFFFFF),
        primary_container: rgb(0xE8E8E8),
        hover: Color {
            a: 0.05,
            ..rgb(0x141414)
        },
        sel: Color {
            a: 0.09,
            ..rgb(0x141414)
        },
        hair: Color {
            a: 0.08,
            ..rgb(0x141414)
        },
        on22: Color {
            a: 0.22,
            ..rgb(0x141414)
        },
        field: rgb(0xE6E6EB),
        smart: rgb(0x00697A),
        err: rgb(0xBA1A1A),
        scrim: Color {
            a: 0.35,
            ..rgb(0x141414)
        },
    };

    pub fn of(dark: bool) -> Pal {
        if dark {
            Pal::DARK
        } else {
            Pal::LIGHT
        }
    }

    /// Theme.kt `ColorScheme.pureBlack()`: the dark palette on a true black floor, every
    /// container one shade darker so cards and menus still stand off it. Only the dark palette
    /// has one; the light one comes back as it is.
    pub fn pure_black(self) -> Pal {
        if !self.dark {
            return self;
        }
        Pal {
            // background, surface
            bg: rgb(0x000000),
            // surfaceContainerLow
            low: rgb(0x0A0A0A),
            // surfaceContainer (the search field is one)
            cont: rgb(0x0E0E0E),
            field: rgb(0x0E0E0E),
            // surfaceContainerHigh, surfaceContainerHighest
            high: rgb(0x161616),
            highest: rgb(0x202020),
            // surfaceVariant
            var: rgb(0x222222),
            // outlineVariant
            line: rgb(0x262626),
            menu_border: rgb(0x262626),
            ..self
        }
    }
}

/// The Shape setting: every radius but a circle's is multiplied by it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Shape {
    #[default]
    Round,
    Soft,
    Sharp,
}

impl Shape {
    pub const ALL: [Shape; 3] = [Shape::Round, Shape::Soft, Shape::Sharp];

    pub fn factor(self) -> f32 {
        match self {
            Shape::Round => 1.0,
            Shape::Soft => 0.6,
            Shape::Sharp => 0.25,
        }
    }

    /// A designed radius `r`, scaled.
    pub fn r(self, r: f32) -> f32 {
        r * self.factor()
    }

    pub fn name(self) -> &'static str {
        match self {
            Shape::Round => "round",
            Shape::Soft => "soft",
            Shape::Sharp => "sharp",
        }
    }

    pub fn from_name(s: &str) -> Option<Shape> {
        Shape::ALL.into_iter().find(|v| v.name() == s)
    }
}

/// Everything a view needs to paint: the palette and the shape.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    pub p: Pal,
    pub shape: Shape,
}

impl Look {
    /// A designed radius, scaled by the Shape setting.
    pub fn r(&self, r: f32) -> f32 {
        self.shape.r(r)
    }
}

/// The embedded family. One variable file holds every weight.
pub const FAMILY: &str = "Roboto";

pub const fn font(weight: Weight) -> Font {
    Font {
        family: Family::Name(FAMILY),
        weight,
        stretch: iced::font::Stretch::Normal,
        style: iced::font::Style::Normal,
    }
}

pub const REGULAR: Font = font(Weight::Normal);
pub const MEDIUM: Font = font(Weight::Medium);
pub const SEMIBOLD: Font = font(Weight::Semibold);

/// One step of the type scale: size, line height, font.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Type {
    pub size: f32,
    pub line: f32,
    pub font: Font,
}

impl Type {
    pub const fn new(size: f32, line: f32, font: Font) -> Type {
        Type { size, line, font }
    }

    pub const fn weight(self, font: Font) -> Type {
        Type { font, ..self }
    }
}

/// 22/28 · 600: page titles.
pub const PAGE_TITLE: Type = Type::new(22.0, 28.0, SEMIBOLD);
/// 24/32 · 400: the title in the big player.
pub const PLAYER_TITLE: Type = Type::new(24.0, 32.0, REGULAR);
/// 28/36: an album's title.
pub const ALBUM_TITLE: Type = Type::new(28.0, 36.0, REGULAR);
/// 14/20: body.
pub const BODY: Type = Type::new(14.0, 20.0, REGULAR);
/// 13/18: secondary.
pub const SECONDARY: Type = Type::new(13.0, 18.0, REGULAR);
/// 12/16: captions and section heads.
pub const CAPTION: Type = Type::new(12.0, 16.0, REGULAR);
/// 17 · 600: "LatentJam" beside the mark.
pub const BRAND: Type = Type::new(17.0, 22.0, SEMIBOLD);

/// Fixed sizes from the memo (logical pixels).
pub mod size {
    pub const SIDEBAR: f32 = 220.0;
    pub const RAIL: f32 = 64.0;
    pub const HEADER: f32 = 64.0;
    /// The line over the search's results that counts them.
    pub const SEARCH_CAPTION: f32 = 28.0;
    pub const ROW: f32 = 52.0;
    pub const LETTER: f32 = 24.0;
    /// An album's title over its songs, on an artist's page.
    pub const CHAPTER: f32 = 48.0;
    pub const GROUP_ROW: f32 = 60.0;
    pub const BAR: f32 = 88.0;
    pub const BAR_NARROW: f32 = 72.0;
    pub const PANEL: f32 = 340.0;
    pub const PANEL_WIDE: f32 = 360.0;
    pub const PANEL_HEAD: f32 = 44.0;
    pub const ALPHABET: f32 = 30.0;
    pub const MENU_ITEM: f32 = 34.0;
    pub const MENU_PAD: f32 = 6.0;
    pub const MENU_DIVIDER: f32 = 9.0;
    pub const ALBUM_CELL: f32 = 176.0;
    pub const CLOUD: f32 = 220.0;
    pub const CLOUD_PLAYER: f32 = 420.0;
}

/// Durations of Motion.kt.
pub mod motion {
    pub const APPEAR_MS: u64 = 220;
    pub const TOOLTIP_MS: u64 = 600;
    /// A settle in place, with `NavigationEasing` (`accent::navigation`).
    pub const NAVIGATION_MS: u64 = 260;
}
