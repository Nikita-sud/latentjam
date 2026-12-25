// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Settings → Library → Audio duplicates (SettingsScreens.kt, `DuplicatesSettings`): the
//! finder's progress, then a summary with "Keep recommended copies" and a card a group, each copy
//! with its facts and path; "Keep selected copy" asks first, as the phone does.

use iced::widget::{button, column, container, row, scrollable, Space};
use iced::{Alignment, Border, Length, Padding};

use super::dialogs::{buttons, modal, title};
use super::pages::card;
use super::El;
use crate::app::duplicates::{megabytes, Ask, Dp};
use crate::app::extra::X;
use crate::app::{App, Message};
use crate::i18n::{fmt, tmpl};
use crate::strings as s;
use crate::theme::styles::{self, Kind};
use crate::theme::{Type, BODY, CAPTION, SECONDARY, SEMIBOLD};
use crate::ui::components::{icon_button, kind_button, kind_button_width, label, para, progress};
use crate::ui::icons::Icon;
use crate::ui::layout::Frame;
use crate::ui::widgets::clip::{clip, width_of};
use crate::ui::widgets::mirror::bar_at_end;
use lj_duplicates::{DuplicateCopy, DuplicateGroup};

fn dp(d: Dp) -> Message {
    Message::Duplicates(d)
}

fn dotted(parts: Vec<String>) -> String {
    let parts: Vec<String> = parts.into_iter().filter(|p| !p.is_empty()).collect();
    crate::i18n::dots(&parts)
}

/// A radio mark (20 px): a ring, with a dot when chosen.
fn radio<'a>(app: &'a App, on: bool) -> El<'a> {
    let p = app.look.p;
    let ink = if on { p.primary } else { p.dim };
    let dot: El<'a> = if on {
        container(Space::new())
            .width(10.0)
            .height(10.0)
            .style(styles::rounded(ink, 5.0))
            .into()
    } else {
        Space::new().into()
    };
    container(dot)
        .width(20.0)
        .height(20.0)
        .center_x(20.0)
        .center_y(20.0)
        .style(move |_| container::Style {
            border: Border {
                color: ink,
                width: 2.0,
                radius: 10.0.into(),
            },
            ..Default::default()
        })
        .into()
}

/// One copy (`DuplicateCopyRow`): format · kbps · MB, else the file's name; its path; album ·
/// listens · ♥; "Recommended"; and "Hide this copy".
fn copy_row<'a>(
    app: &'a App,
    group: &'a DuplicateGroup,
    copy: &'a DuplicateCopy,
    chosen: bool,
    enabled: bool,
) -> El<'a> {
    let p = app.look.p;
    let t = &copy.track;
    let facts: Vec<String> = [
        copy.format.clone(),
        copy.bitrate_kbps.map(|k| fmt(tmpl::kbps(), &[&k])),
        t.size_bytes.map(megabytes),
    ]
    .into_iter()
    .flatten()
    .collect();
    let headline = if facts.is_empty() {
        t.file_name
            .clone()
            .or_else(|| t.folder_path.clone())
            .or_else(|| t.title.clone())
            .unwrap_or_else(|| s::untitled().to_string())
    } else {
        dotted(facts.clone())
    };
    let path: Vec<String> = [
        t.folder_path
            .as_deref()
            .map(|f| f.trim_end_matches('/').to_string())
            .filter(|f| !f.is_empty()),
        t.file_name.clone().filter(|_| !facts.is_empty()),
    ]
    .into_iter()
    .flatten()
    .collect();
    let details = dotted(
        [
            t.album.clone(),
            (copy.plays > 0).then(|| s::listens(copy.plays as usize)),
            copy.favorite.then(|| "\u{2665}".to_string()),
        ]
        .into_iter()
        .flatten()
        .collect(),
    );
    let mut words = column![clip(headline, BODY).color(p.on)].spacing(2);
    if !path.is_empty() {
        words = words.push(clip(path.join("/"), CAPTION).color(p.dim));
    }
    if !details.is_empty() {
        words = words.push(clip(details, CAPTION).color(p.dim));
    }
    if copy.track.id == group.recommended.track.id {
        words = words.push(label(s::dup_recommended(), CAPTION, p.primary));
    }
    let key = group.key();
    let id = t.id.0.clone();
    let pick = button(
        row![radio(app, chosen), words.width(Length::Fill)]
            .spacing(12)
            .align_y(Alignment::Center),
    )
    .padding(Padding::from([8.0, 4.0]))
    .width(Length::Fill)
    .style(styles::bare(p.on))
    .on_press_maybe(enabled.then(|| dp(Dp::Choose(key.clone(), id.clone()))));
    row![
        pick,
        icon_button(
            Icon::VisibilityOff,
            32.0,
            18.0,
            p.dim,
            None,
            false,
            enabled.then(|| dp(Dp::HideCopy(key, id))),
            s::dup_hide_copy(),
            p
        )
    ]
    .spacing(4)
    .align_y(Alignment::Center)
    .into()
}

/// A group (`DuplicateGroupCard`).
fn group_card<'a>(app: &'a App, group: &'a DuplicateGroup, enabled: bool) -> El<'a> {
    let p = app.look.p;
    let look = app.look;
    let survivor = app.dups.survivor(group);
    let sub = dotted(
        [
            survivor.track.artist.clone(),
            Some(fmt(tmpl::dup_copies(), &[&group.copies.len()])),
            Some(fmt(
                tmpl::dup_reclaimable(),
                &[&megabytes(
                    group.reclaimable_bytes_keeping(&survivor.track.id.0),
                )],
            )),
        ]
        .into_iter()
        .flatten()
        .collect(),
    );
    let mut body = column![
        clip(
            survivor
                .track
                .title
                .clone()
                .unwrap_or_else(|| s::untitled().to_string()),
            Type::new(16.0, 22.0, SEMIBOLD)
        )
        .color(p.on),
        clip(sub, SECONDARY).color(p.dim),
    ]
    .spacing(2);
    for (i, copy) in group.copies.iter().enumerate() {
        if i > 0 {
            body = body.push(
                container(Space::new())
                    .width(Length::Fill)
                    .height(1.0)
                    .style(styles::line(p.line)),
            );
        }
        body = body.push(copy_row(
            app,
            group,
            copy,
            copy.track.id == survivor.track.id,
            enabled,
        ));
    }
    let key = group.key();
    body = body.push(buttons(vec![
        kind_button(
            look,
            Kind::Text,
            s::dup_not_duplicates(),
            None,
            36.0,
            enabled.then(|| dp(Dp::Dismiss(key.clone()))),
        ),
        kind_button(
            look,
            Kind::Filled,
            s::dup_keep_selected(),
            None,
            36.0,
            enabled.then(|| dp(Dp::AskKeep(key))),
        ),
    ]));
    container(body.spacing(6))
        .padding(Padding::from([14.0, 16.0]))
        .width(Length::Fill)
        .style(styles::rounded(p.highest, look.r(12.0)))
        .into()
}

/// How many songs the finder could compare, where not all (`DuplicateCoverageNote`).
fn compared(app: &App) -> El<'_> {
    let c = app.dups.coverage;
    para(s::analysis_done(c.analysed, c.tracks), BODY, app.look.p.on)
}

/// Settings → Library's "Audio duplicates" card, with `room` inside; only with SMART on, as on
/// the phone.
pub(super) fn card_view<'a>(app: &'a App, room: f32) -> El<'a> {
    let p = app.look.p;
    let look = app.look;
    let d = &app.dups;
    let enabled = !d.busy && d.scanning.is_none();
    let mut body = column![para(s::dup_body(), SECONDARY, p.dim)].spacing(12);
    if let Some(done) = d.scanning {
        body = body
            .push(label(s::dup_scanning(), BODY, p.on))
            .push(progress(p, done));
    } else if d.failed {
        body = body
            .push(para(s::manage_failed(), BODY, p.on))
            .push(kind_button(
                look,
                Kind::Tonal,
                s::retry(),
                None,
                36.0,
                Some(dp(Dp::Find)),
            ));
    } else if !d.asked {
        body = body.push(kind_button(
            look,
            Kind::Tonal,
            s::dup_find(),
            None,
            36.0,
            (!d.busy).then_some(dp(Dp::Find)),
        ));
    } else if d.groups.is_empty() {
        body = body
            .push(if app.first_reading() {
                para(s::reading_library(), BODY, p.on)
            } else if d.coverage.partial() {
                compared(app)
            } else {
                para(s::dup_empty(), BODY, p.on)
            })
            .push(kind_button(
                look,
                Kind::Text,
                s::dup_find(),
                None,
                36.0,
                (!d.busy).then_some(dp(Dp::Find)),
            ));
    } else {
        let reclaimable: i64 = d
            .groups
            .iter()
            .map(|g| g.reclaimable_bytes_keeping(&d.survivor(g).track.id.0))
            .sum();
        let extra: usize = d.groups.iter().map(|g| g.copies.len() - 1).sum();
        let summary = fmt(
            tmpl::dup_summary(),
            &[&d.groups.len(), &megabytes(reclaimable)],
        );
        let extra = fmt(tmpl::dup_extra(), &[&extra]);
        let ty = Type::new(14.0, 20.0, SEMIBOLD);
        let keep = s::dup_keep_recommended();
        let beside = width_of(&summary, ty).max(width_of(&extra, CAPTION))
            + 12.0
            + kind_button_width(Kind::Tonal, keep, false)
            <= room;
        let words = column![para(summary, ty, p.on), para(extra, CAPTION, p.dim)]
            .spacing(2)
            .width(Length::Fill);
        let keep = kind_button(
            look,
            Kind::Tonal,
            keep,
            None,
            36.0,
            (enabled && d.any_recommended()).then_some(dp(Dp::AskKeepAll)),
        );
        // Under the words where both do not fit in a line.
        body = body.push(if beside {
            El::from(row![words, keep].spacing(12).align_y(Alignment::Center))
        } else {
            column![words, keep].spacing(8).into()
        });
        if d.coverage.partial() {
            body = body.push(compared(app));
        }
        body = body.push(label(
            crate::i18n::upper(s::dup_groups()),
            Type::new(12.0, 16.0, crate::theme::MEDIUM),
            p.dim,
        ));
        for group in &d.groups {
            body = body.push(group_card(app, group, enabled));
        }
    }
    card(app, s::dup_title(), body.into())
}

/// The merge question: what stays, and what becomes of the other copies: hidden (the safe
/// choice, chosen whenever the question opens) or their files moved to the Trash, offered when
/// every one is a file inside the library's folders.
pub(super) fn dialog<'a>(app: &'a App, f: &Frame, ask: &'a Ask) -> El<'a> {
    let p = app.look.p;
    let look = app.look;
    let others: usize = ask.merges.iter().map(|(g, _)| g.copies.len() - 1).sum();
    let mut words = column![].spacing(8);
    if ask.recommended {
        words = words.push(para(
            fmt(tmpl::dup_merge_all(), &[&ask.merges.len()]),
            BODY,
            p.dim,
        ));
    }
    words = words.push(para(fmt(tmpl::dup_merge_body(), &[&others]), BODY, p.dim));
    let trash = if cfg!(windows) {
        s::dup_bin_files()
    } else {
        s::dup_trash_files()
    };
    let choices = [(false, s::dup_hide_files()), (true, trash)];
    for (delete, words_of) in choices {
        if delete && !ask.can_delete {
            continue;
        }
        words = words.push(
            button(
                row![
                    radio(app, ask.delete_files == delete),
                    container(para(words_of, BODY, p.on)).width(Length::Fill)
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            )
            .padding(0)
            .style(styles::bare(p.on))
            .on_press(dp(Dp::DeleteFiles(delete))),
        );
    }
    // Under the choices, not among them, so it is seen without scrolling; three lines have room.
    let room = if ask.error.is_some() { 340.0 } else { 260.0 };
    let mut body = column![
        title(app, s::dup_title()),
        container(bar_at_end(scrollable(words).style(styles::scrollbar(p))))
            .max_height((f.height - room).max(120.0)),
    ]
    .spacing(20);
    if let Some(e) = &ask.error {
        body = body.push(para(e.clone(), SECONDARY, p.err));
    }
    body = body.push(buttons(vec![
        kind_button(
            look,
            Kind::Text,
            s::cancel(),
            None,
            40.0,
            Some(Message::X(X::Cancel)),
        ),
        kind_button(
            look,
            Kind::Filled,
            if ask.recommended {
                s::dup_keep_recommended()
            } else {
                s::dup_keep_selected()
            },
            None,
            40.0,
            Some(dp(Dp::Merge)),
        ),
    ]));
    modal(app, f, 460.0, body.into())
}
