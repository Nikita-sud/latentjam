// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: composeApp/.../app/SettingsScreens.kt `AppearanceSettings` and `AccentPalette`.

//! Settings → Appearance's Pure black, Player colors, Cloud and Player background, laid out as
//! the phone lays them out.

use iced::widget::{button, column, container, Space};
use iced::{Background, Border, Color, Length, Padding};
use lj_backup::settings::{CloudStrength, PlayerBackground, TrackColorMode, CUSTOM_ACCENT_PALETTE};

use super::pages::{card, setting_row};
use super::settings::chips_row;
use super::El;
use crate::app::look::{accent_color, Lk, OFFERED_COLOR_MODES};
use crate::app::{App, Message};
use crate::settings::ThemePref;
use crate::strings as s;
use crate::theme::SECONDARY;
use crate::ui::components::{chip, para, switch, tip};

fn look(lk: Lk) -> Message {
    Message::Look(lk)
}

/// "Pure black", under the theme's chips: black only means something on the dark theme, so the
/// light theme hides it (SettingsScreens.kt:837).
pub(super) fn pure_black(app: &App) -> Option<El<'_>> {
    if app.settings.theme == ThemePref::Light {
        return None;
    }
    let on = app.settings.pure_black;
    Some(setting_row(
        app,
        s::pure_black(),
        s::pure_black_body(),
        switch(app.look, on, look(Lk::PureBlack(!on))),
    ))
}

fn mode_name(m: TrackColorMode) -> &'static str {
    match m {
        TrackColorMode::Dynamic => s::color_dynamic(),
        TrackColorMode::Smart => s::color_smart(),
        TrackColorMode::Theme => s::color_theme(),
        TrackColorMode::Custom => s::color_custom(),
    }
}

fn mode_body(m: TrackColorMode) -> &'static str {
    match m {
        TrackColorMode::Dynamic => s::color_dynamic_body(),
        TrackColorMode::Smart => s::color_smart_body(),
        TrackColorMode::Theme => s::color_theme_body(),
        TrackColorMode::Custom => s::color_custom_body(),
    }
}

/// "Player colors": where the accent comes from, the custom palette under Custom, and what the
/// chosen one does.
pub(super) fn colors(app: &App) -> El<'_> {
    let lk = app.look;
    let chosen = app.track_color_mode();
    let mut modes: Vec<TrackColorMode> = OFFERED_COLOR_MODES.to_vec();
    // A mode a phone backup brought that the desktop does not offer is still shown chosen.
    if !modes.contains(&chosen) {
        modes.insert(1, chosen);
    }
    let chips = modes
        .into_iter()
        .map(|m| chip(lk, mode_name(m), m == chosen, look(Lk::Colors(m))))
        .collect();
    let mut col = column![chips_row(chips)].spacing(10);
    if chosen == TrackColorMode::Custom {
        col = col.push(palette(app));
    }
    col = col.push(para(mode_body(chosen), SECONDARY, lk.p.dim));
    card(app, s::track_colors(), col.into())
}

/// The ten colours; the chosen one wears a ring (SettingsScreens.kt `AccentPalette`).
fn palette(app: &App) -> El<'_> {
    let p = app.look.p;
    let chosen = app.settings.custom_accent;
    let ring = p.on;
    let swatches = CUSTOM_ACCENT_PALETTE
        .iter()
        .enumerate()
        .map(|(i, &argb)| {
            let on = argb == chosen;
            let colour = accent_color(argb);
            let dot = container(Space::new())
                .width(Length::Fill)
                .height(Length::Fill)
                .style(move |_| container::Style {
                    background: Some(Background::Color(colour)),
                    border: Border {
                        radius: 18.0.into(),
                        ..Border::default()
                    },
                    ..container::Style::default()
                });
            // 36 across; the chosen one inside a 3 px ring with 5 px between.
            let face = container(dot)
                .width(Length::Fixed(36.0))
                .height(Length::Fixed(36.0))
                .padding(if on { 8.0 } else { 0.0 })
                .style(move |_| container::Style {
                    border: Border {
                        color: if on { ring } else { Color::TRANSPARENT },
                        width: if on { 3.0 } else { 0.0 },
                        radius: 18.0.into(),
                    },
                    ..container::Style::default()
                });
            let b = button(container(face).center(Length::Fixed(48.0)))
                .padding(0)
                .style(|_, _| button::Style::default())
                .on_press(look(Lk::Accent(argb)));
            tip(
                b,
                crate::i18n::fmt(
                    crate::i18n::tmpl::accent_swatch(),
                    &[&(i + 1), &CUSTOM_ACCENT_PALETTE.len()],
                ),
                p,
                iced::widget::tooltip::Position::Top,
            )
        })
        .collect();
    container(chips_row(swatches))
        .padding(Padding::from([0.0, 0.0]))
        .into()
}

fn cloud_name(c: CloudStrength) -> &'static str {
    match c {
        CloudStrength::Off => s::cloud_off(),
        CloudStrength::Soft => s::cloud_soft(),
        CloudStrength::Normal => s::cloud_normal(),
        CloudStrength::Vivid => s::cloud_vivid(),
    }
}

/// "Cloud": how strongly the accent colours the top of the pages and the big player. The
/// phone's "Motion in the player" is left out: the desktop draws nothing while nothing changes.
pub(super) fn cloud(app: &App) -> El<'_> {
    let chosen = app.cloud_strength();
    let chips = CloudStrength::ALL
        .into_iter()
        .map(|c| chip(app.look, cloud_name(c), c == chosen, look(Lk::Cloud(c))))
        .collect();
    card(app, s::cloud(), chips_row(chips))
}

/// "Player background": the cloud or the blurred cover behind the big player.
pub(super) fn background(app: &App) -> El<'_> {
    let chosen = app.player_background();
    let chips = PlayerBackground::ALL
        .into_iter()
        .map(|b| {
            let words = match b {
                PlayerBackground::Cloud => s::player_background_cloud(),
                PlayerBackground::BlurredCover => s::player_background_cover(),
            };
            chip(app.look, words, b == chosen, look(Lk::Background(b)))
        })
        .collect();
    card(app, s::player_background(), chips_row(chips))
}
