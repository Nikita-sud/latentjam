// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Settings → Library → Interrupted saves (SettingsScreens.kt:1382): only while some file waits;
//! the phone's words, "Finish now", a row a file with its notes and, where it may be, "Forget",
//! which asks first (SettingsScreens.kt:1510).

use iced::widget::{column, container, row, Space};
use iced::{Alignment, Length};

use super::dialogs::{buttons, modal, title};
use super::pages::card;
use super::El;
use crate::app::extra::X;
use crate::app::interrupted::{InterruptedSave, Is};
use crate::app::{App, Message};
use crate::strings as s;
use crate::theme::styles::Kind;
use crate::theme::{BODY, CAPTION, SECONDARY};
use crate::ui::components::{kind_button, para};
use crate::ui::layout::Frame;
use crate::ui::widgets::clip::clip;

fn is(i: Is) -> Message {
    Message::Interrupted(i)
}

/// The card, or nothing when no save waits.
pub fn card_view(app: &App) -> El<'_> {
    let saves = app.interrupted_saves();
    if saves.is_empty() {
        return Space::new().height(0.0).into();
    }
    let n = saves.len();
    let p = app.look.p;
    let look = app.look;
    let idle = !app.interrupted.busy;
    let mut rows = column![].spacing(6);
    for save in saves {
        let mut words = column![clip(
            save.label
                .clone()
                .unwrap_or_else(|| s::untitled().to_string()),
            BODY
        )
        .color(p.on)];
        if save.missing {
            words = words.push(para(s::tag_missing(), CAPTION, p.dim));
        }
        if save.under_repair {
            words = words.push(para(s::interrupted_being_repaired(), CAPTION, p.dim));
        }
        let mut line = row![container(words).width(Length::Fill)]
            .spacing(8)
            .align_y(Alignment::Center);
        // A file under repair only after Finish failed: Finish is its way back.
        if save.forgettable {
            line = line.push(kind_button(
                look,
                Kind::Text,
                s::forget(),
                None,
                36.0,
                idle.then(|| is(Is::AskForget(Box::new(save.clone())))),
            ));
        }
        rows = rows.push(line);
    }
    card(
        app,
        s::interrupted_saves(),
        column![
            para(s::interrupted_saves_body(n), SECONDARY, p.dim),
            kind_button(
                look,
                Kind::Tonal,
                s::interrupted_finish(),
                None,
                36.0,
                idle.then_some(is(Is::Finish))
            ),
            rows,
        ]
        .spacing(12)
        .into(),
    )
}

/// "Forget this save?": the file stays as it is only when its bytes prove it whole; one that may
/// be torn is asked about only after Finish could not finish it, and its Forget keeps a whole copy.
pub fn forget_dialog<'a>(app: &'a App, f: &Frame, save: &InterruptedSave) -> El<'a> {
    let p = app.look.p;
    let look = app.look;
    // Mid-patch or mid-replace the file may hold part old bytes, part new: it may not play.
    let body = if save.under_repair {
        s::interrupted_forget_keep_body()
    } else {
        s::interrupted_forget_body()
    };
    modal(
        app,
        f,
        440.0,
        column![
            title(app, s::interrupted_forget_title()),
            para(body, BODY, p.dim),
            buttons(vec![
                kind_button(
                    look,
                    Kind::Text,
                    s::cancel(),
                    None,
                    40.0,
                    Some(Message::X(X::Cancel))
                ),
                kind_button(
                    look,
                    Kind::Filled,
                    s::forget(),
                    None,
                    40.0,
                    Some(is(Is::Forget))
                ),
            ])
        ]
        .spacing(20)
        .into(),
    )
}
