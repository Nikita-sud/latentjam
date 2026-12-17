// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The window: layout A of the desktop design (sidebar, page, Queue or Lyrics panel, player bar)
//! and the big player, drawn with iced on Roboto and Material Symbols.

mod app;
mod covers;
mod fonts;
mod frames;
mod i18n;
mod patch;
mod place;
mod prio;
mod settings;
mod strings;
mod theme;
mod ui;
mod views;

use std::sync::Arc;

use iced::{window, Size};
use lj_core::{AppDirs, TagReader};
use lj_player::Player;

use app::App;

/// What the window needs from the rest of the program.
#[derive(Clone)]
pub struct Deps {
    pub dirs: AppDirs,
    pub tag_reader: Arc<dyn TagReader>,
    pub player: Arc<Player>,
    /// The library analysis (its process starts after the first scan).
    pub analysis: Arc<lj_app_analysis::Analysis>,
    /// SMART: the engine answering the player's top-ups.
    pub smart: Arc<lj_smart_service::SmartService>,
}

/// Roboto 3.015 (variable: weights 100–900, widths 75–100), Open Font License 1.1.
const ROBOTO: &[u8] = include_bytes!("../assets/fonts/Roboto-wdth-wght.ttf");

/// Opens the window and runs until it is closed.
pub fn run(deps: Deps) -> iced::Result {
    let (min_w, min_h) = ui::layout::MIN_WINDOW;
    let (dw, dh) = ui::layout::DEFAULT_WINDOW;
    let saved = place::load(&deps.dirs.data, (min_w, min_h));
    let (w, h) = saved.map_or((dw, dh), |p| (p.width, p.height));
    let position = match saved.and_then(|p| p.at) {
        Some((x, y)) => window::Position::Specific(iced::Point::new(x, y)),
        None => window::Position::default(),
    };
    // macOS: no strip of the system's above the window. The window draws up to its top edge,
    // the three window buttons lie over the sidebar, and the title is left to the Window menu
    // and Mission Control. The columns leave the bar's room free at their tops (`title_top`),
    // from the first frame on: the system's usual height now, the window's own once it is open.
    #[cfg(target_os = "macos")]
    let platform_specific = {
        ui::layout::set_title_bar(lj_platform::title_bar_height());
        window::settings::PlatformSpecific {
            title_hidden: true,
            titlebar_transparent: true,
            fullsize_content_view: true,
        }
    };
    #[cfg(not(target_os = "macos"))]
    let platform_specific = window::settings::PlatformSpecific::default();
    iced::application(move || App::boot(deps.clone()), App::update, App::view)
        .title(App::title)
        .font(ROBOTO)
        .default_font(theme::REGULAR)
        .window(window::Settings {
            size: Size::new(w, h),
            min_size: Some(Size::new(min_w, min_h)),
            position,
            platform_specific,
            ..window::Settings::default()
        })
        .theme(App::theme)
        // The seek line under the window's drawing (macOS, `patch`): the window is cleared to
        // nothing and paints its own background around the line's hole.
        .style(|_, theme| {
            let mut style = iced::theme::Base::base(theme);
            if patch::Mode::get() == patch::Mode::Under {
                style.background_color = iced::Color::TRANSPARENT;
            }
            style
        })
        .subscription(App::subscription)
        // On macOS closing the window leaves the program in the Dock, playing (`CloseRequested`).
        .exit_on_close_request(!cfg!(target_os = "macos"))
        .run()
}
