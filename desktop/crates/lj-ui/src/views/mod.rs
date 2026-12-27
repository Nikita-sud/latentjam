// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Drawing the window: layout A of the boards (sidebar, page, right panel, player bar), the big
//! player over it, and menus over everything.

#[cfg(test)]
mod analysis_shots;
mod appearance;
#[cfg(test)]
mod away_shots;
mod backup;
pub(crate) mod bar;
mod big;
mod dialogs;
mod duplicates;
#[cfg(test)]
mod eq_preset_shots;
#[cfg(test)]
mod fits_tests;
mod folders;
mod foryou;
#[cfg(test)]
mod groups_shots;
#[cfg(test)]
mod hearts_shots;
mod interrupted;
#[cfg(test)]
mod interrupted_shots;
#[cfg(test)]
mod lang_shots;
#[cfg(test)]
mod library_shots;
#[cfg(test)]
mod lists_shots;
#[cfg(test)]
mod look_shots;
#[cfg(test)]
mod lyrics_shots;
mod map;
#[cfg(test)]
mod map_shots;
#[cfg(test)]
mod memory_probe;
#[cfg(test)]
mod output_shots;
mod page_order;
#[cfg(test)]
mod page_shots;
mod pages;
mod panel;
pub mod playlists;
#[cfg(test)]
mod privacy_shots;
#[cfg(test)]
mod queue_tests;
#[cfg(test)]
mod rescan_tests;
#[cfg(test)]
mod return_tests;
mod rows;
#[cfg(test)]
mod rtl_shots;
pub(crate) mod settings;
#[cfg(test)]
mod settings_shots;
mod sidebar;
#[cfg(test)]
mod smart_page_shots;
#[cfg(test)]
mod smart_shots;
#[cfg(test)]
mod sound_shots;
#[cfg(test)]
mod speed_probe;
mod stats;
#[cfg(test)]
mod stats_shots;
#[cfg(test)]
mod transfer_shots;

use iced::widget::{column, container, mouse_area, pin, row, stack, Column, Space};
use iced::{Element, Length, Padding, Point, Size};

use crate::app::{App, Message, MENU_LIST, SUBMENU_LIST};
use crate::patch;
use crate::theme::styles;
use crate::ui::components::menu_box;
use crate::ui::layout::Mode;
use crate::ui::menu;
use crate::ui::widgets::hole::punched;
use crate::ui::widgets::mirror::mirror;
use crate::ui::widgets::row::tracker;

pub(crate) use bar::{SEEK_HANDLE, SEEK_RAIL};
pub(crate) use folders::folder_top;
pub(crate) use pages::{album_grid, Grid, GridItem};

pub type El<'a> = Element<'a, Message>;

/// A menu of `size` at `at`: in a window made smaller since it opened, where all of it is seen.
fn placed(menu: El<'_>, at: Point, size: Size, window: Size) -> El<'_> {
    let at = menu::clamp(at, size, window);
    pin(menu)
        .x(at.x)
        .y(at.y)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

/// `parts` under the title bar where one lies over the window ([`Frame::top`]). Room left by an
/// empty widget of no height would be no child at all (iced leaves those out): in full screen
/// every part would move up a place, and a list would start over at its top.
fn below_bar<'a>(top: f32, parts: Column<'a, Message>) -> Column<'a, Message> {
    parts.padding(Padding {
        top,
        ..Padding::ZERO
    })
}

impl App {
    pub fn view(&self) -> El<'_> {
        crate::frames::viewed();
        let began = crate::frames::step();
        self.memory.begin_view();
        let el = self.view_inner();
        crate::frames::step_done(began, || "view".to_string());
        el
    }

    fn view_inner(&self) -> El<'_> {
        crate::ui::components::pause_tips(self.menu.is_some());
        let f = self.frame();
        let p = self.look.p;
        let body: El<'_> = if self.big {
            big::view(self, &f)
        } else {
            let side = sidebar::view(self, &f);
            let vline = container(Space::new())
                .width(Length::Fixed(1.0))
                .height(Length::Fill)
                .style(styles::line(p.line));
            let mut middle = row![side, vline].height(Length::Fill);
            match (f.mode, self.panel) {
                (Mode::Narrow, Some(which)) => {
                    middle = middle.push(panel::view(self, which, &f));
                }
                (_, Some(which)) => {
                    middle = middle.push(pages::view(self, &f));
                    middle = middle.push(
                        container(Space::new())
                            .width(Length::Fixed(1.0))
                            .height(Length::Fill)
                            .style(styles::line(p.line)),
                    );
                    middle = middle.push(panel::view(self, which, &f));
                }
                _ => middle = middle.push(pages::view(self, &f)),
            }
            column![middle, bar::view(self, &f)].into()
        };
        let base = container(body)
            .width(Length::Fill)
            .height(Length::Fill)
            // No fill: the window is cleared to the theme's background (`p.bg`) already, and a
            // second full-window fill doubled the software renderer's work on every redraw.
            .style(move |_| container::Style {
                text_color: Some(p.on),
                ..Default::default()
            });
        // With the seek line a picture (macOS), the root tells it where frames end; under the
        // window's drawing the window is cleared to nothing, and the root paints the background
        // itself, everywhere but the picture's hole.
        let base: El<'_> = match self.patch.mode() {
            patch::Mode::Off => base.into(),
            patch::Mode::Under => punched(self.patch.clone(), Some(p.bg), true, base).into(),
            patch::Mode::Over => punched(self.patch.clone(), None, true, base).into(),
        };
        let mut layers: Vec<El<'_>> = vec![base];
        // Each has its place whether it shows or not: a layer is known by its place, and a
        // message that comes or goes must not take the keyboard from the form above it.
        let nothing = || -> El<'_> { Space::new().into() };
        layers.push(dialogs::snackbar(self, &f).unwrap_or_else(nothing));
        layers.push(dialogs::view(self, &f).unwrap_or_else(nothing));
        if let Some(m) = &self.menu {
            // A click outside the menu closes it.
            layers.push(
                mouse_area(Space::new().width(Length::Fill).height(Length::Fill))
                    .on_press(Message::CloseMenu)
                    .on_right_press(Message::CloseMenu)
                    .into(),
            );
            let size = menu::size_in(&m.entries, m.width, self.size);
            let entries = menu_box(
                self.look,
                &m.entries,
                (MENU_LIST, size),
                m.sub.map(|s| s.0),
                Message::MenuScrolled,
                Message::Act,
                Message::Submenu,
            );
            layers.push(placed(entries, m.at, size, self.size));
            let sub = m.sub.and_then(|(i, at, width)| match m.entries.get(i) {
                Some(menu::Entry::Item(item)) => Some((item.submenu.as_ref()?, at, width)),
                _ => None,
            });
            if let Some((sub, at, width)) = sub {
                let size = menu::size_in(sub, width, self.size);
                let entries = menu_box(
                    self.look,
                    sub,
                    (SUBMENU_LIST, size),
                    None,
                    |_| Message::Nothing,
                    Message::Act,
                    |_| Message::Nothing,
                );
                layers.push(placed(entries, at, size, self.size));
            }
        }
        tracker(
            mirror(stack(layers).width(Length::Fill).height(Length::Fill)),
            |file| Message::M3u(crate::app::m3u::M3::Dropped(file)),
        )
        .into()
    }
}
