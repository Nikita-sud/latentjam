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
mod bar;
mod big;
mod dialogs;
mod duplicates;
#[cfg(test)]
mod eq_preset_shots;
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
mod playlists;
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
mod settings;
#[cfg(test)]
mod settings_shots;
mod sidebar;
#[cfg(test)]
mod smart_page_shots;
#[cfg(test)]
mod smart_shots;
#[cfg(test)]
mod sound_shots;
mod stats;
#[cfg(test)]
mod stats_shots;
#[cfg(test)]
mod transfer_shots;

use iced::widget::{column, container, mouse_area, pin, row, stack, Space};
use iced::{Element, Length};

use crate::app::{App, Message};
use crate::patch;
use crate::theme::styles;
use crate::ui::components::menu_box;
use crate::ui::layout::Mode;
use crate::ui::widgets::hole::punched;
use crate::ui::widgets::mirror::mirror;
use crate::ui::widgets::row::tracker;

pub(crate) use bar::{SEEK_HANDLE, SEEK_RAIL};
pub(crate) use folders::folder_top;
pub(crate) use pages::{album_grid, Grid, GridItem};

pub type El<'a> = Element<'a, Message>;

impl App {
    pub fn view(&self) -> El<'_> {
        crate::frames::viewed();
        let began = crate::frames::step();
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
        if let Some(snack) = dialogs::snackbar(self, &f) {
            layers.push(snack);
        }
        if let Some(d) = dialogs::view(self, &f) {
            layers.push(d);
        }
        if let Some(m) = &self.menu {
            // A click outside the menu closes it.
            layers.push(
                mouse_area(Space::new().width(Length::Fill).height(Length::Fill))
                    .on_press(Message::CloseMenu)
                    .on_right_press(Message::CloseMenu)
                    .into(),
            );
            let open_sub = m.sub.map(|s| s.0);
            layers.push(
                pin(menu_box(
                    self.look,
                    &m.entries,
                    m.width,
                    open_sub,
                    Message::Act,
                    Message::Submenu,
                ))
                .x(m.at.x)
                .y(m.at.y)
                .width(Length::Fill)
                .height(Length::Fill)
                .into(),
            );
            if let Some((i, at)) = m.sub {
                if let Some(crate::ui::menu::Entry::Item(item)) = m.entries.get(i) {
                    if let Some(sub) = &item.submenu {
                        let width =
                            crate::ui::menu::width(sub, crate::app::SUBMENU_MIN, self.size.width);
                        layers.push(
                            pin(menu_box(self.look, sub, width, None, Message::Act, |_| {
                                Message::Nothing
                            }))
                            .x(at.x)
                            .y(at.y)
                            .width(Length::Fill)
                            .height(Length::Fill)
                            .into(),
                        );
                    }
                }
            }
        }
        tracker(mirror(
            stack(layers).width(Length::Fill).height(Length::Fill),
        ))
        .into()
    }
}
