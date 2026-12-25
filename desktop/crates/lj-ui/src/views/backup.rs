// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Settings → Local backup, the phone's page: what a backup holds and where it may end up, then
//! Export backup and Import backup; below, the import of a listening history from ListenBrainz or
//! Last.fm, with the rows read while it runs.

use iced::widget::{column, row};

use super::pages::card;
use super::settings::chips_row;
use super::El;
use crate::app::backup::Bk;
use crate::app::listens::Ls;
use crate::app::{App, Message};
use crate::strings as s;
use crate::theme::styles::Kind;
use crate::theme::{BODY, SECONDARY};
use crate::ui::components::{kind_button, label, para};

fn bk(b: Bk) -> Message {
    Message::Backup(b)
}

pub(super) fn section<'a>(app: &'a App) -> El<'a> {
    let p = app.look.p;
    let look = app.look;
    let free = !app.transfer_busy();
    let mut history = column![para(s::history_import_body(), SECONDARY, p.dim)].spacing(12);
    history = match app.listens.progress {
        Some(rows) => history.push(
            row![
                label(s::history_import_progress(rows), BODY, p.on),
                kind_button(
                    look,
                    Kind::Text,
                    s::cancel(),
                    None,
                    36.0,
                    Some(Message::Listens(Ls::Cancel))
                ),
            ]
            .spacing(12)
            .align_y(iced::Alignment::Center)
            .wrap(),
        ),
        None => history.push(kind_button(
            look,
            Kind::Tonal,
            s::history_import(),
            None,
            36.0,
            free.then_some(Message::Listens(Ls::Pick)),
        )),
    };
    let waits = (app.backup.waits()).then(|| {
        row![
            label(s::reading_library(), BODY, p.on),
            kind_button(
                look,
                Kind::Text,
                s::cancel(),
                None,
                36.0,
                Some(bk(Bk::CancelWait))
            ),
        ]
        .spacing(12)
        .align_y(iced::Alignment::Center)
        .wrap()
    });
    column![
        card(
            app,
            s::set_backup(),
            column![
                para(s::backup_body(), SECONDARY, p.dim),
                para(s::backup_destination(), SECONDARY, p.dim),
                chips_row(vec![
                    kind_button(
                        look,
                        Kind::Tonal,
                        s::backup_export(),
                        None,
                        36.0,
                        free.then_some(bk(Bk::Export))
                    ),
                    kind_button(
                        look,
                        Kind::Tonal,
                        s::backup_import(),
                        None,
                        36.0,
                        free.then_some(bk(Bk::Import))
                    ),
                ]),
            ]
            .push(waits)
            .spacing(12)
            .into()
        ),
        card(app, s::history_import_section(), history.into()),
    ]
    .spacing(12)
    .into()
}
