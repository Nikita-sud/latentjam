// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Settings → Local backup, the phone's page: what a backup holds and where it may end up, then
//! Export backup and Import backup.

use iced::widget::{column, row};

use super::pages::card;
use super::El;
use crate::app::backup::Bk;
use crate::app::{App, Message};
use crate::strings as s;
use crate::theme::styles::Kind;
use crate::theme::SECONDARY;
use crate::ui::components::{kind_button, para};

fn bk(b: Bk) -> Message {
    Message::Backup(b)
}

pub(super) fn section<'a>(app: &'a App) -> El<'a> {
    let p = app.look.p;
    let look = app.look;
    let free = !app.transfer_busy();
    column![card(
        app,
        s::set_backup(),
        column![
            para(s::backup_body(), SECONDARY, p.dim),
            para(s::backup_destination(), SECONDARY, p.dim),
            row![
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
            ]
            .spacing(8),
        ]
        .spacing(12)
        .into()
    )]
    .spacing(12)
    .into()
}
