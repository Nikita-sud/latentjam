// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: composeApp/.../app/SettingsScreens.kt `PagesSettings` and `PageOrderRow`.

//! Settings → Pages: the opening page, then the sidebar's pages in order. A row is dragged to its
//! place, moved one place by its arrows, or chosen with a click and moved with Alt+↑/↓.

use iced::widget::{button, column, container, row, Space};
use iced::{Alignment, Length, Padding};
use lj_backup::settings::{PageLayout, StartPage};

use super::pages::card;
use super::settings::chips_row;
use super::El;
use crate::app::page_order::{self as po, name_of, Po, DEFAULT_START_PAGE};
use crate::app::{App, Message};
use crate::i18n::{fmt, tmpl};
use crate::strings as s;
use crate::theme::styles::{self, Kind};
use crate::theme::{BODY, SECONDARY};
use crate::ui::components::{chip, icon_button, kind_button, label, para};
use crate::ui::icons::Icon;
use crate::ui::widgets::reorder::reorder;

/// One row of the order: the 48 px arrows and 2 px apart.
pub(crate) const ROW: f32 = 52.0;

fn pages(m: Po) -> Message {
    Message::Pages(m)
}

pub(super) fn section(app: &App) -> El<'_> {
    let p = app.look.p;
    let st = &app.settings;
    let order = po::order(st);
    let opens = po::start_page(st);
    // "Opening page": the pages in the sidebar's order, the chosen one marked.
    let chips = order
        .iter()
        .map(|&page| {
            chip(
                app.look,
                name_of(page),
                page == opens,
                pages(Po::Opens(page)),
            )
        })
        .collect();
    let start = card(
        app,
        s::start_page(),
        column![
            label(s::opens_on_launch().to_string(), BODY, p.on),
            chips_row(chips),
            para(s::start_page_body(), SECONDARY, p.dim),
        ]
        .spacing(10)
        .into(),
    );
    let rows: Vec<El<'_>> = order
        .iter()
        .enumerate()
        .map(|(i, &page)| page_row(app, page, i, order.len()))
        .collect();
    let ghost = app.page_state.lifted.and_then(|i| {
        order
            .get(i)
            .map(|&page| page_row(app, page, i, order.len()))
    });
    let list = reorder(
        rows,
        0,
        order.len(),
        ROW,
        |i| pages(Po::Lift(i)),
        |from, to| pages(Po::Drop(from, to)),
        |dy| pages(Po::Scroll(dy)),
        pages(Po::Cancel),
    )
    .ghost(ghost)
    .lift(p.highest, p.line, app.look.r(12.0));
    let order_card = card(
        app,
        s::pages_order(),
        column![para(s::pages_body(), SECONDARY, p.dim), list]
            .spacing(10)
            .into(),
    );
    // The phone's "Reset pages", on while anything differs from a fresh install.
    let changed = po::layout(st) != PageLayout::default() || opens != DEFAULT_START_PAGE;
    let reset = kind_button(
        app.look,
        Kind::Tonal,
        s::pages_reset(),
        None,
        32.0,
        changed.then_some(pages(Po::Reset)),
    );
    column![start, order_card, reset].spacing(14).into()
}

fn page_row(app: &App, page: StartPage, i: usize, count: usize) -> El<'_> {
    let p = app.look.p;
    let name = name_of(page);
    let chosen = app.page_state.chosen == Some(page);
    let arrow = |which: Icon, words: String, offset: i32, on: bool| {
        icon_button(
            which,
            40.0,
            20.0,
            p.dim,
            None,
            false,
            on.then_some(pages(Po::Move(page, offset))),
            &words,
            p,
        )
    };
    let up = arrow(
        Icon::ArrowUpward,
        fmt(tmpl::page_move_up(), &[&name]),
        -1,
        i > 0,
    );
    let down = arrow(
        Icon::ArrowDownward,
        fmt(tmpl::page_move_down(), &[&name]),
        1,
        i + 1 < count,
    );
    let face = row![
        label(name.to_string(), BODY, p.on),
        Space::new().width(Length::Fill),
        up,
        down
    ]
    .spacing(4)
    .align_y(Alignment::Center)
    .height(Length::Fill);
    container(
        button(face)
            .padding(Padding::from([0.0, 12.0]))
            .width(Length::Fill)
            .height(Length::Fill)
            .style(styles::row_button(app.look, p.on, chosen, app.look.r(12.0)))
            .on_press(pages(Po::Choose(page))),
    )
    .padding(Padding::from([1.0, 0.0]))
    .height(Length::Fixed(ROW))
    .into()
}
