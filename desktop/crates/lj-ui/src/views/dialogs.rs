// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Dialogs over the window (New playlist / Rename, Information, Edit tags, the history
//! questions) and the snackbar with Undo.

use iced::alignment::Horizontal;
use iced::widget::{
    center, column, container, mouse_area, opaque, row, scrollable, text, text_editor, text_input,
    Space,
};
use iced::{Alignment, Background, Border, Color, Length, Padding};

use super::El;
use crate::app::cover_edit::{Ce, PREVIEW};
use crate::app::extra::{BulkScope, Dialog, HistoryChoice, DIALOG_FIELD, FORM_LIST, X};
use crate::app::tagform::{BulkForm, CoverChoice, CoverField, Field, TagForm};
use crate::app::{App, Message};
use crate::i18n::has_rtl;
use crate::strings as s;
use crate::theme::styles::{self, Kind};
use crate::theme::{alpha, Pal, Type, BODY, CAPTION, MEDIUM, REGULAR, SECONDARY, SEMIBOLD};
use crate::ui::components::{cover, kind_button, label, para, progress};
use crate::ui::layout::Frame;
use crate::ui::widgets::clip::clip;
use crate::ui::widgets::field::field as text_field;
use crate::ui::widgets::lines::height_of;
use crate::ui::widgets::mirror::bar_at_end;

/// A dialog's title.
const TITLE: Type = Type::new(22.0, 28.0, SEMIBOLD);

/// The lyrics' box is at least and at most this high.
const LYRICS_ROOM: (f32, f32) = (96.0, 220.0);

/// A question about deleting the listening history, and that its damaged copies go too.
fn with_copies(question: &str) -> String {
    format!("{question}\n{}", s::clear_history_copies())
}

fn x(m: X) -> Message {
    Message::X(m)
}

/// The dialog's box: 24 padding, radius 24, over a scrim; a click on the scrim is Cancel.
pub(super) fn modal<'a>(app: &'a App, f: &Frame, width: f32, inner: El<'a>) -> El<'a> {
    let p = app.look.p;
    let width = width.min(f.width - 32.0).max(280.0);
    let boxed = container(inner)
        .padding(24)
        .width(Length::Fixed(width))
        .max_height((f.height - 48.0).max(200.0))
        .style(move |_| container::Style {
            background: Some(Background::Color(p.high)),
            border: Border {
                color: p.menu_border,
                width: 1.0,
                radius: app.look.r(24.0).into(),
            },
            text_color: Some(p.on),
            ..Default::default()
        });
    let scrim = mouse_area(
        container(Space::new())
            .width(Length::Fill)
            .height(Length::Fill)
            .style(styles::surface(p.scrim)),
    )
    .on_press(x(X::Cancel));
    iced::widget::stack![scrim, center(opaque(boxed))]
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

/// The height left for a dialog's scrolling fields in a window of `f`'s height, so that the
/// head (`head` high) and the buttons stay in view: the modal's margins and padding (96), two
/// gaps (36) and the buttons (40), and room for one error line (40).
fn fields_room(f: &Frame, head: f32) -> f32 {
    (f.height - 96.0 - 36.0 - 40.0 - 40.0 - head).max(120.0)
}

/// The height left for the scrolling part beside `used` of everything else in the dialog.
fn room_beside(f: &Frame, used: f32) -> f32 {
    (f.height - 96.0 - used).max(0.0)
}

/// The width of a dialog `width` wide inside its padding, as [`modal`] makes it.
fn inside(f: &Frame, width: f32) -> f32 {
    width.min(f.width - 32.0).max(280.0) - 48.0
}

pub(super) fn title<'a>(app: &'a App, t: &str) -> El<'a> {
    if has_rtl(t) {
        return para(t.to_string(), TITLE, app.look.p.on);
    }
    // A name in it may be one word longer than the dialog is wide.
    text(t.to_string())
        .size(TITLE.size)
        .line_height(text::LineHeight::Absolute(TITLE.line.into()))
        .font(TITLE.font)
        .color(app.look.p.on)
        .wrapping(text::Wrapping::WordOrGlyph)
        .into()
}

/// A dialog's answers at its end side; those that do not fit in a line go under it.
pub(super) fn buttons<'a>(items: Vec<El<'a>>) -> El<'a> {
    let line = row(items).spacing(8).align_y(Alignment::Center).wrap();
    container(line.vertical_spacing(8).align_x(Horizontal::Right))
        .align_right(Length::Fill)
        .into()
}

/// A 40 px field with its caption 12 px above.
fn field<'a>(
    app: &'a App,
    caption: &str,
    value: &str,
    error: Option<&str>,
    id: Option<&'static str>,
    on_input: Option<Box<dyn Fn(String) -> Message + 'a>>,
    placeholder: &str,
) -> El<'a> {
    let p = app.look.p;
    let bad = error.is_some();
    let r = app.look.r(10.0);
    let mut input = text_input(placeholder, value)
        .size(15)
        .padding(Padding::from([10.0, 12.0]))
        .on_submit(x(X::Submit));
    if let Some(id) = id {
        input = input.id(id);
    }
    let enabled = on_input.is_some();
    if let Some(f) = on_input {
        input = input.on_input(f);
    }
    // iced's own height for 15 px.
    let ty = Type::new(15.0, 19.5, REGULAR);
    let input = text_field(input, value, ty, enabled, move |status| {
        box_style(p, r, bad, status)
    });
    let mut col = column![label(caption.to_string(), CAPTION, p.dim), input].spacing(6);
    if let Some(e) = error {
        col = col.push(para(e.to_string(), CAPTION, p.err));
    }
    col.width(Length::Fill).into()
}

fn name_dialog<'a>(app: &'a App, f: &Frame, rename: bool, value: &'a str, failed: bool) -> El<'a> {
    let look = app.look;
    let ok = !value.trim().is_empty() || !rename;
    let body = column![
        title(
            app,
            if rename {
                s::rename_playlist()
            } else {
                s::new_playlist()
            }
        ),
        field(
            app,
            s::playlist_name(),
            value,
            failed.then(s::manage_failed),
            Some(DIALOG_FIELD),
            Some(Box::new(|v| x(X::Name(v)))),
            s::untitled_playlist(),
        ),
        buttons(vec![
            kind_button(
                look,
                Kind::Text,
                s::cancel(),
                None,
                40.0,
                Some(x(X::Cancel))
            ),
            kind_button(
                look,
                Kind::Filled,
                if rename { s::save() } else { s::create() },
                None,
                40.0,
                ok.then(|| x(X::Submit))
            ),
        ])
    ]
    .spacing(20);
    modal(app, f, 400.0, body.into())
}

/// Save, Rename and Delete of a saved equalizer preset (EqualizerCustomPresets.kt:100-155,
/// 214-253): the name field with the phone's note under it, the confirm button off while the
/// name may not go.
fn eq_preset_dialog<'a>(
    app: &'a App,
    f: &Frame,
    d: &'a crate::app::eq_presets::EqDialog,
) -> El<'a> {
    use crate::app::eq_presets::{ep, Ep, EqDialog};
    let p = app.look.p;
    let look = app.look;
    let cancel = kind_button(
        look,
        Kind::Text,
        s::cancel(),
        None,
        40.0,
        Some(x(X::Cancel)),
    );
    let body = match d {
        EqDialog::Delete { name } => column![
            title(
                app,
                &crate::i18n::fmt(crate::i18n::tmpl::eq_preset_delete_title(), &[name])
            ),
            para(s::eq_preset_delete_body(), BODY, p.dim),
            buttons(vec![
                cancel,
                kind_button(
                    look,
                    Kind::Filled,
                    s::delete(),
                    None,
                    40.0,
                    Some(ep(Ep::Confirm))
                ),
            ])
        ],
        EqDialog::Save { value } | EqDialog::Rename { value, .. } => {
            let verdict = app.eq_dialog_verdict(d);
            let (confirm, note, error, allowed) = verdict
                .map(|v| (v.confirm, v.note, v.error, v.allowed))
                .unwrap_or((s::eq_preset_save(), None, false, false));
            let head = if matches!(d, EqDialog::Save { .. }) {
                s::eq_preset_save_title()
            } else {
                s::eq_preset_rename_title()
            };
            let mut col = column![
                title(app, head),
                field(
                    app,
                    s::eq_preset_name(),
                    value,
                    None,
                    Some(DIALOG_FIELD),
                    Some(Box::new(|v| ep(Ep::Name(v)))),
                    "",
                )
            ]
            .spacing(8);
            if let Some(note) = note {
                col = col.push(para(note, CAPTION, if error { p.err } else { p.dim }));
            }
            column![
                col,
                buttons(vec![
                    cancel,
                    kind_button(
                        look,
                        Kind::Filled,
                        confirm,
                        None,
                        40.0,
                        allowed.then(|| ep(Ep::Confirm))
                    ),
                ])
            ]
        }
    };
    modal(app, f, 420.0, body.spacing(20).into())
}

fn info_dialog<'a>(app: &'a App, f: &Frame, info: &'a crate::app::extra::Info) -> El<'a> {
    let p = app.look.p;
    let look = app.look;
    let picture = app.thumb_of_track(&info.song, (96.0, 12.0));
    let (t, a) = (info.song.title.clone(), info.song.credit_line());
    // Where the song is now; gone, there is nothing to edit.
    let song = app.lib.by_id.get(&info.song.id.0).copied();
    let head = row![
        cover(p, picture, 96.0, app.look.r(12.0), 1.0),
        column![
            clip(t, Type::new(20.0, 26.0, SEMIBOLD)).color(p.on),
            clip(a, BODY).color(p.dim)
        ]
        .spacing(4)
        .width(Length::Fill)
    ]
    .spacing(16)
    .align_y(Alignment::Center);
    let mut rows = column![].spacing(10);
    if info.loading {
        rows = rows.push(label(s::reading_file(), BODY, p.dim));
    }
    for (k, v) in &info.rows {
        rows = rows.push(
            row![
                container(label(k.to_string(), SECONDARY, p.dim)).width(Length::Fixed(130.0)),
                container(broken(v.clone()).color(p.on)).width(Length::Fill),
            ]
            .spacing(12),
        );
    }
    let edit = song.filter(|_| !info.loading);
    let body = column![
        head,
        container(bar_at_end(
            scrollable(rows)
                .style(styles::scrollbar(p))
                .height(Length::Shrink)
        ))
        .max_height(fields_room(f, 96.0)),
        buttons(vec![
            kind_button(
                look,
                Kind::Text,
                s::edit_tags(),
                None,
                40.0,
                edit.map(|i| x(X::EditTags(std::sync::Arc::from([i]))))
            ),
            kind_button(
                look,
                Kind::Filled,
                s::close(),
                None,
                40.0,
                Some(x(X::Cancel))
            ),
        ])
    ]
    .spacing(20);
    modal(app, f, 520.0, body.into())
}

fn discard_box<'a>(app: &'a App, f: &Frame) -> El<'a> {
    let look = app.look;
    let body = column![
        title(app, s::discard_title()),
        buttons(vec![
            kind_button(
                look,
                Kind::Text,
                s::keep_editing(),
                None,
                40.0,
                Some(x(X::KeepEditing))
            ),
            kind_button(
                look,
                Kind::Filled,
                s::discard(),
                None,
                40.0,
                Some(x(X::Discard))
            ),
        ])
    ]
    .spacing(20);
    modal(app, f, 400.0, body.into())
}

/// The picture a cover row shows: the file's, none when it will be removed, or the picked one.
fn cover_picture(
    current: Option<iced::widget::image::Handle>,
    field: &CoverField,
) -> Option<iced::widget::image::Handle> {
    match &field.choice {
        CoverChoice::Keep => current,
        CoverChoice::Remove => None,
        CoverChoice::Replace(c) => c.preview.clone(),
    }
}

/// The cover's caption and its buttons (TagEditorFields.kt `CoverEditRow`): Replace, then Keep
/// current once something is chosen, else Remove when there is a cover; the other pictures the
/// file keeps under them.
fn cover_controls<'a>(app: &'a App, field: &CoverField, enabled: bool) -> El<'a> {
    let p = app.look.p;
    let look = app.look;
    let caption = match field.choice {
        CoverChoice::Keep => s::info_cover(),
        CoverChoice::Remove => s::cover_removed(),
        CoverChoice::Replace(_) => s::cover_new(),
    };
    let on = enabled && !field.picking;
    let mut buttons = row![kind_button(
        look,
        Kind::Text,
        s::cover_replace(),
        None,
        32.0,
        on.then(|| x(X::Cover(Ce::Pick))),
    )]
    .spacing(4)
    .align_y(Alignment::Center);
    if !field.choice.is_keep() {
        buttons = buttons.push(kind_button(
            look,
            Kind::Text,
            s::cover_keep(),
            None,
            32.0,
            on.then(|| x(X::Cover(Ce::Keep))),
        ));
    } else if field.can_remove {
        buttons = buttons.push(kind_button(
            look,
            Kind::Text,
            s::remove(),
            None,
            32.0,
            on.then(|| x(X::Cover(Ce::Remove))),
        ));
    }
    if field.picking {
        buttons = buttons.push(label(s::reading_file(), CAPTION, p.dim));
    }
    let mut col = column![label(caption.to_string(), CAPTION, p.dim), buttons].spacing(2);
    if field.others > 0 {
        col = col.push(label(s::cover_more(field.others as usize), CAPTION, p.dim));
    }
    col.width(Length::Fill).into()
}

fn tag_fields<'a>(app: &'a App, form: &'a TagForm, saving: bool, wide: bool) -> El<'a> {
    let input = |fl: Field| -> El<'a> {
        let on: Option<Box<dyn Fn(String) -> Message + 'a>> = if saving || form.refused.is_some() {
            None
        } else {
            Some(Box::new(move |v| x(X::Input(fl, v))))
        };
        field(
            app,
            fl.label(),
            form.get(fl),
            form.error(fl),
            (fl == Field::ALL[0]).then_some(DIALOG_FIELD),
            on,
            "",
        )
    };
    let pairs: Vec<Field> = Field::ALL
        .iter()
        .copied()
        .filter(|f| *f != Field::Lyrics)
        .collect();
    let mut col = column![].spacing(14);
    if form.refused.is_none() {
        col = col.push(cover_controls(app, &form.cover, !saving));
    }
    if wide {
        for chunk in pairs.chunks(2) {
            let mut r = row![].spacing(16);
            for fl in chunk {
                r = r.push(input(*fl));
            }
            if chunk.len() == 1 {
                r = r.push(Space::new().width(Length::Fill));
            }
            col = col.push(r);
        }
    } else {
        for fl in pairs {
            col = col.push(input(fl));
        }
    }
    col = col.push(lyrics_field(app, form, saving));
    col.into()
}

/// Words with a file's path in them: a name too long for a line is broken, its end is seen.
fn broken<'a>(words: String) -> text::Text<'a> {
    text(words).size(14).wrapping(text::Wrapping::WordOrGlyph)
}

/// The lyrics with their lines, taller as they are until it scrolls.
fn lyrics_field<'a>(app: &'a App, form: &'a TagForm, saving: bool) -> El<'a> {
    let p = app.look.p;
    let r = app.look.r(10.0);
    let read_only = form.refused.is_some();
    let mut editor = text_editor(&form.lyrics.content)
        .size(15)
        .padding(Padding::from([10.0, 12.0]))
        .min_height(LYRICS_ROOM.0)
        // As in the other fields, a shortcut types no letter and goes on to the window.
        .key_binding(|mut press| {
            if crate::ui::widgets::field::is_shortcut(press.modifiers) {
                press.text = None;
            }
            text_editor::Binding::from_key_press(press)
        })
        .style(move |_, status| {
            let look = box_style(p, r, false, box_state(status));
            text_editor::Style {
                background: look.background,
                border: look.border,
                placeholder: look.placeholder,
                value: look.value,
                selection: look.selection,
            }
        });
    // One that cannot be typed in does not scroll by itself either: it shows every line.
    if !read_only {
        editor = editor.max_height(LYRICS_ROOM.1);
    }
    if !read_only && !saving {
        editor = editor.on_action(|a| x(X::LyricsBox(a)));
    }
    column![
        label(Field::Lyrics.label().to_string(), CAPTION, p.dim),
        editor
    ]
    .spacing(6)
    .width(Length::Fill)
    .into()
}

fn box_state(status: text_editor::Status) -> text_input::Status {
    match status {
        text_editor::Status::Focused { is_hovered } => text_input::Status::Focused { is_hovered },
        text_editor::Status::Disabled => text_input::Status::Disabled,
        _ => text_input::Status::Active,
    }
}

/// The look of a box to type in. Read only (a file the editor does not write, or a save under
/// way): a fainter outline and quieter words.
fn box_style(p: Pal, r: f32, bad: bool, status: text_input::Status) -> text_input::Style {
    let focused = matches!(status, text_input::Status::Focused { .. });
    let off = matches!(status, text_input::Status::Disabled);
    text_input::Style {
        background: Background::Color(if p.dark { p.cont } else { p.bg }),
        border: Border {
            color: if bad {
                p.err
            } else if focused {
                p.on
            } else if off {
                alpha(p.outline, 0.5)
            } else {
                p.outline
            },
            width: if focused || bad { 2.0 } else { 1.0 },
            radius: r.into(),
        },
        icon: p.dim,
        placeholder: alpha(p.dim, 0.8),
        value: if off { p.dim } else { p.on },
        selection: alpha(p.primary, 0.35),
    }
}

fn tags_dialog<'a>(
    app: &'a App,
    f: &Frame,
    song: &lj_core::Track,
    form: Option<&'a TagForm>,
    error: Option<&'a str>,
    saving: bool,
) -> El<'a> {
    let p = app.look.p;
    let look = app.look;
    let current = app.thumb_of_track(song, PREVIEW);
    let picture = match form {
        Some(f) => cover_picture(current, &f.cover),
        None => current,
    };
    // "Saved into the file itself" is not said of a file nothing is saved into.
    let read_only = form.is_some_and(|f| f.refused.is_some());
    let mut words = column![
        title(app, s::edit_tags()),
        clip(song.title.clone(), BODY).color(p.dim),
        clip(song.path.display().to_string(), CAPTION).color(p.dim),
    ]
    .spacing(2)
    .width(Length::Fill);
    if !read_only {
        words = words.push(clip(s::edit_note(), CAPTION).color(p.dim));
    }
    let head = row![cover(p, picture, 72.0, app.look.r(10.0), 1.0), words]
        .spacing(16)
        .align_y(Alignment::Center);
    let width = 640.0f32.min(f.width - 32.0);
    let wide = width >= 520.0;
    let mut body = column![head].spacing(18);
    // The buttons keep their height however long the error is: the fields give way to it.
    let said = error.map_or(0.0, |e| 18.0 + height_of(e, SECONDARY, inside(f, 640.0)));
    let room = fields_room(f, 72.0).min(room_beside(f, 86.0 + 18.0 + 18.0 + 40.0 + said));
    match form {
        None if error.is_none() => body = body.push(label(s::reading_file(), BODY, p.dim)),
        None => {}
        Some(form) => {
            body = body.push(
                container(bar_at_end(
                    scrollable(
                        container(tag_fields(app, form, saving, wide)).padding(Padding {
                            top: 0.0,
                            right: 12.0,
                            bottom: 0.0,
                            left: 0.0,
                        }),
                    )
                    .id(FORM_LIST)
                    .style(styles::scrollbar(p))
                    .height(Length::Shrink),
                ))
                .max_height(room),
            )
        }
    }
    if let Some(e) = error {
        body = body.push(para(e.to_string(), SECONDARY, p.err));
    }
    let can = form.is_some_and(|f| f.can_save() && f.refused.is_none()) && !saving;
    body = body.push(buttons(vec![
        kind_button(
            look,
            Kind::Text,
            s::cancel(),
            None,
            40.0,
            (!saving).then(|| x(X::Cancel)),
        ),
        kind_button(
            look,
            Kind::Filled,
            if saving { s::saving() } else { s::save() },
            None,
            40.0,
            can.then(|| x(X::Submit)),
        ),
    ]));
    modal(app, f, 640.0, body.into())
}

/// How many files a list of refused or unchanged ones names (BulkTagForm.kt).
const LISTED: usize = 20;

/// `head`, then a line a file with why it is left as it is.
fn files_and_reasons<'a>(app: &'a App, head: String, files: &[(String, String)]) -> El<'a> {
    let p = app.look.p;
    let mut col = column![para(head, SECONDARY, p.on)].spacing(4);
    for (id, why) in files.iter().take(LISTED) {
        let track = (app.lib.by_id.get(id.as_str())).and_then(|&i| app.lib.core.get(i));
        let name = match track {
            Some(t) if !t.title.trim().is_empty() => t.title.to_string(),
            Some(t) => (t.path.file_name())
                .map_or_else(|| id.clone(), |n| n.to_string_lossy().into_owned()),
            None => lj_core::pathcodec::name_in_id(id).unwrap_or_else(|| id.clone()),
        };
        col = col.push(para(s::bulk_file_reason(&name, why), SECONDARY, p.dim));
    }
    if files.len() > LISTED {
        let more = s::bulk_more(files.len() - LISTED);
        col = col.push(para(more, SECONDARY, p.dim));
    }
    col.into()
}

fn bulk_dialog<'a>(
    app: &'a App,
    f: &Frame,
    count: usize,
    scope: BulkScope,
    form: Option<&'a BulkForm>,
    error: Option<&'a str>,
    saving: bool,
) -> El<'a> {
    let p = app.look.p;
    let look = app.look;
    let mut body = column![
        title(
            app,
            match scope {
                BulkScope::Album => s::edit_album(),
                BulkScope::Artist => s::edit_artist(),
                BulkScope::Tracks => s::edit_tags(),
            }
        ),
        label(s::bulk_files(count), SECONDARY, p.dim)
    ]
    .spacing(14);
    // The title, the count and the buttons with their gaps, and the error, however long.
    let said = error.map_or(0.0, |e| 14.0 + height_of(e, SECONDARY, inside(f, 640.0)));
    let used = 28.0 + 14.0 + 18.0 + 14.0 + 14.0 + 40.0 + said;
    match form {
        None if error.is_none() => body = body.push(label(s::reading_file(), BODY, p.dim)),
        None => {}
        Some(form) if form.result.is_some() => {}
        Some(form) => {
            let mut col = column![].spacing(14);
            if !form.left_out.is_empty() {
                let head = s::bulk_refused(form.left_out.len());
                col = col.push(files_and_reasons(app, head, &form.left_out));
            }
            // The first file's picture stands for "the cover" (BulkTagEditorSheet.kt).
            let current = form
                .files
                .first()
                .and_then(|(_, id)| app.lib.by_id.get(id.as_str()).copied())
                .and_then(|i| app.thumb(i, PREVIEW));
            col = col.push(
                row![
                    cover(
                        p,
                        cover_picture(current, &form.cover),
                        PREVIEW.0,
                        app.look.r(PREVIEW.1),
                        1.0
                    ),
                    cover_controls(app, &form.cover, !saving)
                ]
                .spacing(16)
                .align_y(Alignment::Center),
            );
            for (fl, b) in form.ordered(scope == BulkScope::Album) {
                let fl = *fl;
                // An emptied box keeps the value the files share, which it goes on naming.
                let placeholder = match &b.common {
                    _ if b.removed => "",
                    None => s::bulk_different(),
                    Some(shared) => shared.as_str(),
                };
                let on: Option<Box<dyn Fn(String) -> Message + 'a>> = if saving {
                    None
                } else {
                    Some(Box::new(move |v| x(X::Input(fl, v))))
                };
                let caption = if b.removed {
                    format!("{} \u{b7} {}", fl.label(), s::bulk_will_remove())
                } else {
                    fl.label().to_string()
                };
                let input = field(
                    app,
                    &caption,
                    &b.value,
                    form.error(fl),
                    None,
                    on,
                    placeholder,
                );
                let action = if b.removed || b.changed() {
                    kind_button(
                        look,
                        Kind::Text,
                        s::bulk_keep_field(),
                        None,
                        32.0,
                        (!saving).then(|| x(X::BulkKeep(fl))),
                    )
                } else {
                    kind_button(
                        look,
                        Kind::Text,
                        s::bulk_remove_field(),
                        None,
                        32.0,
                        (!saving).then(|| x(X::BulkRemove(fl))),
                    )
                };
                col = col.push(
                    row![
                        input,
                        container(action).padding(Padding {
                            top: 26.0,
                            right: 0.0,
                            bottom: 0.0,
                            left: 0.0
                        })
                    ]
                    .spacing(8),
                );
            }
            // The bar and its words while it saves.
            let bar = if saving { 44.0 } else { 0.0 };
            let room = fields_room(f, 48.0 + if saving { 32.0 } else { 0.0 });
            body = body.push(
                container(bar_at_end(
                    scrollable(container(col).padding(Padding {
                        top: 0.0,
                        right: 12.0,
                        bottom: 0.0,
                        left: 0.0,
                    }))
                    .id(FORM_LIST)
                    .style(styles::scrollbar(p))
                    .height(Length::Shrink),
                ))
                .max_height(room.min(room_beside(f, used + bar))),
            );
        }
    }
    if let Some(e) = error {
        body = body.push(para(e.to_string(), SECONDARY, p.err));
    }
    if let (true, Some(form)) = (saving, form) {
        let done = form.done as f32 / form.files.len().max(1) as f32;
        let words = s::bulk_saving(form.done, form.files.len());
        body = body.push(column![progress(p, done), label(words, SECONDARY, p.dim)].spacing(8));
        let on = !form.stop.load(std::sync::atomic::Ordering::Relaxed);
        body = body.push(buttons(vec![kind_button(
            look,
            Kind::Tonal,
            s::bulk_stop(),
            None,
            40.0,
            on.then(|| x(X::BulkStop)),
        )]));
        return modal(app, f, 640.0, body.into());
    }
    if let Some(done) = form.and_then(|f| f.result.as_ref()) {
        body = body.push(label(s::bulk_result(done.saved, done.total), BODY, p.on));
        let head = s::bulk_not_changed(done.not_changed.len());
        body = body.push(
            container(bar_at_end(
                scrollable(files_and_reasons(app, head, &done.not_changed))
                    .style(styles::scrollbar(p))
                    .height(Length::Shrink),
            ))
            .max_height(fields_room(f, 80.0).min(room_beside(f, used + 34.0))),
        );
        body = body.push(buttons(vec![kind_button(
            look,
            Kind::Filled,
            s::done(),
            None,
            40.0,
            Some(x(X::Cancel)),
        )]));
        return modal(app, f, 640.0, body.into());
    }
    let can = form.is_some_and(|f| f.can_save()) && !saving;
    body = body.push(buttons(vec![
        kind_button(
            look,
            Kind::Text,
            s::cancel(),
            None,
            40.0,
            (!saving).then(|| x(X::Cancel)),
        ),
        kind_button(
            look,
            Kind::Filled,
            if saving { s::saving() } else { s::save() },
            None,
            40.0,
            can.then(|| x(X::Submit)),
        ),
    ]));
    modal(app, f, 640.0, body.into())
}

/// A question: its words and its answers, in the order shown.
fn question<'a>(
    app: &'a App,
    f: &Frame,
    head: &str,
    body: impl Into<String>,
    answers: Vec<(Kind, &'static str, X)>,
) -> El<'a> {
    let body: String = body.into();
    let answers = answers
        .into_iter()
        .map(|(kind, words, m)| kind_button(app.look, kind, words, None, 40.0, Some(x(m))))
        .collect();
    modal(
        app,
        f,
        440.0,
        column![title(app, head)]
            .push((!body.is_empty()).then(|| para(body, BODY, app.look.p.dim)))
            .push(buttons(answers))
            .spacing(20)
            .into(),
    )
}

pub fn view<'a>(app: &'a App, f: &Frame) -> Option<El<'a>> {
    let look = app.look;
    let p = look.p;
    // Over the form, which keeps its place in its fields for "Keep editing".
    let asked = |form: El<'a>, discard: bool| -> El<'a> {
        let question = match discard {
            true => opaque(discard_box(app, f)),
            false => Space::new().into(),
        };
        iced::widget::stack![form, question]
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    };
    Some(match app.x.dialog.as_ref()? {
        Dialog::Name {
            rename,
            value,
            failed,
            ..
        } => name_dialog(app, f, rename.is_some(), value, *failed),
        Dialog::Info(info) => info_dialog(app, f, info),
        Dialog::Tags {
            song,
            form,
            error,
            saving,
            discard,
        } => asked(
            tags_dialog(app, f, song, form.as_deref(), error.as_deref(), *saving),
            *discard,
        ),
        Dialog::Bulk {
            count,
            scope,
            form,
            error,
            saving,
            discard,
            ..
        } => asked(
            bulk_dialog(
                app,
                f,
                *count,
                *scope,
                form.as_deref(),
                error.as_deref(),
                *saving,
            ),
            *discard,
        ),
        Dialog::HistoryOff => modal(
            app,
            f,
            440.0,
            column![
                title(app, s::listening_history()),
                para(with_copies(s::history_off_body()), BODY, p.dim),
                buttons(vec![
                    kind_button(
                        look,
                        Kind::Text,
                        s::cancel(),
                        None,
                        40.0,
                        Some(x(X::Cancel))
                    ),
                    kind_button(
                        look,
                        Kind::Text,
                        s::delete_existing(),
                        None,
                        40.0,
                        Some(x(X::HistoryChoice(HistoryChoice::Delete)))
                    ),
                    kind_button(
                        look,
                        Kind::Filled,
                        s::keep_existing(),
                        None,
                        40.0,
                        Some(x(X::HistoryChoice(HistoryChoice::Keep)))
                    ),
                ])
            ]
            .spacing(20)
            .into(),
        ),
        Dialog::SearchesOff => question(
            app,
            f,
            s::remember_searches(),
            s::searches_off_body(),
            vec![
                (Kind::Text, s::cancel(), X::Cancel),
                (
                    Kind::Text,
                    s::delete_existing(),
                    X::SearchesChoice(HistoryChoice::Delete),
                ),
                (
                    Kind::Filled,
                    s::keep_existing(),
                    X::SearchesChoice(HistoryChoice::Keep),
                ),
            ],
        ),
        Dialog::Output => output_dialog(app, f),
        Dialog::RestoreHidden => question(
            app,
            f,
            s::restore_all(),
            s::restore_all_body(),
            vec![
                (Kind::Text, s::cancel(), X::Cancel),
                (Kind::Filled, s::restore(), X::RestoreHidden),
            ],
        ),
        Dialog::ClearExclusions => question(
            app,
            f,
            s::exclusions_clear(),
            s::exclusions_body(),
            vec![
                (Kind::Text, s::cancel(), X::Cancel),
                (Kind::Filled, s::clear(), X::ClearExclusions),
            ],
        ),
        Dialog::ClearSearches => question(
            app,
            f,
            s::clear_searches(),
            s::clear_searches_confirm(),
            vec![
                (Kind::Text, s::cancel(), X::Cancel),
                (Kind::Filled, s::clear(), X::ClearSearches),
            ],
        ),
        Dialog::AnalysisFailures => failures_dialog(app, f),
        Dialog::AnalysisRetry(id) => {
            let answer = |go_on| X::AnalysisRetryPaused {
                id: id.clone(),
                go_on,
            };
            question(
                app,
                f,
                s::analysis_retry_continue_title(),
                "",
                vec![
                    (Kind::Text, s::cancel(), X::AnalysisFailures),
                    (Kind::Text, s::analysis_retry_continue_no(), answer(false)),
                    (Kind::Filled, s::analysis_retry_continue_yes(), answer(true)),
                ],
            )
        }
        Dialog::M3u(offer) => m3u_dialog(app, f, offer),
        Dialog::Backup(ask) => backup_dialog(app, f, ask),
        Dialog::HistoryImported(summary) => history_imported_dialog(app, f, summary),
        Dialog::Duplicates(ask) => super::duplicates::dialog(app, f, ask),
        Dialog::AddFile(ask) => add_file_dialog(app, f, ask),
        Dialog::ForgetSave(save) => super::interrupted::forget_dialog(app, f, save),
        Dialog::Delete(ask) => modal(
            app,
            f,
            440.0,
            column![
                title(app, &crate::app::delete::ask_title(ask)),
                para(crate::app::delete::ask_words(ask), BODY, p.dim),
                buttons(vec![
                    kind_button(
                        look,
                        Kind::Text,
                        s::cancel(),
                        None,
                        40.0,
                        Some(x(X::Cancel))
                    ),
                    kind_button(
                        look,
                        Kind::Filled,
                        s::delete(),
                        None,
                        40.0,
                        Some(x(X::ConfirmDelete))
                    ),
                ])
            ]
            .spacing(20)
            .into(),
        ),
        Dialog::HowSmart => modal(
            app,
            f,
            440.0,
            column![
                title(app, s::how_smart_works()),
                para(s::how_smart_works_body(), BODY, p.dim),
                buttons(vec![kind_button(
                    look,
                    Kind::Filled,
                    s::close(),
                    None,
                    40.0,
                    Some(x(X::Cancel))
                )]),
            ]
            .spacing(20)
            .into(),
        ),
        Dialog::EqPreset(d) => eq_preset_dialog(app, f, d),
        // The phone's confirmation (SettingsScreens.kt:2237-2254).
        Dialog::RebuildSmart => modal(
            app,
            f,
            440.0,
            column![
                title(app, s::smart_rebuild()),
                para(s::smart_rebuild_confirm(), BODY, p.dim),
                buttons(vec![
                    kind_button(
                        look,
                        Kind::Text,
                        s::cancel(),
                        None,
                        40.0,
                        Some(x(X::Cancel))
                    ),
                    kind_button(
                        look,
                        Kind::Filled,
                        s::smart_rebuild(),
                        None,
                        40.0,
                        Some(x(X::Smart(crate::app::smart_page::Sp::Rebuild)))
                    ),
                ])
            ]
            .spacing(20)
            .into(),
        ),
        Dialog::ClearHistory => modal(
            app,
            f,
            440.0,
            column![
                title(app, s::clear_history()),
                para(with_copies(s::clear_history_confirm()), BODY, p.dim),
                buttons(vec![
                    kind_button(
                        look,
                        Kind::Text,
                        s::cancel(),
                        None,
                        40.0,
                        Some(x(X::Cancel))
                    ),
                    kind_button(
                        look,
                        Kind::Filled,
                        s::clear(),
                        None,
                        40.0,
                        Some(x(X::ClearHistory))
                    ),
                ])
            ]
            .spacing(20)
            .into(),
        ),
    })
}

/// How many of a file's lines that found nothing are listed; the rest are counted.
const M3U_ROWS_SHOWN: usize = 200;

/// What picked M3U files came to, before anything is written: the phone's title and "Found 12
/// of 20 tracks", then each file's lines that found nothing and why, then the phone's choices.
fn m3u_dialog<'a>(app: &'a App, f: &Frame, offer: &'a crate::app::m3u::Offer) -> El<'a> {
    use crate::app::m3u::{reason_words, M3};
    let p = app.look.p;
    let look = app.look;
    let several = offer.files.len() > 1;
    let mut rows = column![].spacing(10);
    for file in &offer.files {
        let mut part = column![].spacing(4);
        let summary = match &file.report {
            Err(()) => s::m3u_unreadable().to_string(),
            Ok(r) if r.too_many_entries => s::m3u_too_many().to_string(),
            Ok(r) => s::m3u_import_found(r.resolved.len(), r.entries_total),
        };
        if several {
            part = part.push(clip(file.file_name.clone(), BODY).color(p.on));
            part = part.push(label(summary, SECONDARY, p.dim));
        } else if file.report.is_err() || file.report.as_ref().is_ok_and(|r| r.too_many_entries) {
            part = part.push(label(summary, SECONDARY, p.dim));
        }
        if let Ok(r) = &file.report {
            // Every line that found nothing, in the file's order, with its line number.
            let mut lines: Vec<(usize, &str, String)> = r
                .unresolved
                .iter()
                .map(|u| (u.line, u.text.as_str(), reason_words(u.reason).to_string()))
                .chain(
                    r.unsupported
                        .iter()
                        .map(|u| (u.line, u.text.as_str(), s::m3u_stream(&u.scheme))),
                )
                .collect();
            lines.sort_by_key(|l| l.0);
            let more = lines.len().saturating_sub(M3U_ROWS_SHOWN);
            for (line, text_, why) in lines.into_iter().take(M3U_ROWS_SHOWN) {
                part = part.push(
                    row![
                        container(label(line.to_string(), CAPTION, p.dim))
                            .width(Length::Fixed(44.0)),
                        column![
                            clip(text_.to_string(), SECONDARY).color(p.on),
                            label(why, CAPTION, p.dim),
                        ]
                        .spacing(1)
                        .width(Length::Fill),
                    ]
                    .spacing(8),
                );
            }
            if more > 0 {
                part = part.push(label(format!("+{more}"), CAPTION, p.dim));
            }
        }
        rows = rows.push(part);
    }
    let playlists = offer.playlists().len();
    let any = playlists > 0;
    let body = column![
        column![
            // A file's name, as long as it likes: the list under it keeps its room.
            clip(offer.title(), TITLE).color(p.on),
            label(offer.found_line(), BODY, p.dim),
        ]
        .spacing(4),
        container(bar_at_end(
            scrollable(container(rows).padding(Padding {
                top: 0.0,
                right: 12.0,
                bottom: 0.0,
                left: 0.0,
            }))
            .style(styles::scrollbar(p))
            .height(Length::Shrink)
        ),)
        .max_height(fields_room(f, 60.0)),
        buttons(vec![
            kind_button(
                look,
                Kind::Text,
                s::cancel(),
                None,
                40.0,
                Some(x(X::Cancel))
            ),
            kind_button(
                look,
                Kind::Text,
                s::add_favorite(),
                Some(crate::ui::icons::Icon::Favorite),
                40.0,
                any.then_some(Message::M3u(M3::Favorites))
            ),
            kind_button(
                look,
                Kind::Filled,
                &if !offer.single() {
                    s::new_playlist_count(playlists)
                } else {
                    s::new_playlist().to_string()
                },
                Some(crate::ui::icons::Icon::PlaylistAdd),
                40.0,
                any.then_some(Message::M3u(M3::NewPlaylists))
            ),
        ]),
    ]
    .spacing(20);
    modal(app, f, 600.0, body.into())
}

/// The phone's restore question: merge or replace, and which sections; Replace asks again with
/// the phone's warning.
fn backup_dialog<'a>(app: &'a App, f: &Frame, ask: &'a crate::app::backup::Ask) -> El<'a> {
    use crate::app::backup::{any_chosen, Bk, Part};
    let p = app.look.p;
    let look = app.look;
    let bk = Message::Backup;
    if ask.replace {
        return modal(
            app,
            f,
            440.0,
            column![
                title(app, s::backup_replace()),
                para(s::backup_replace_warning(), BODY, p.dim),
                buttons(vec![
                    kind_button(
                        look,
                        Kind::Text,
                        s::cancel(),
                        None,
                        40.0,
                        Some(bk(Bk::Back))
                    ),
                    kind_button(
                        look,
                        Kind::Filled,
                        s::backup_replace(),
                        None,
                        40.0,
                        Some(bk(Bk::Replace))
                    ),
                ]),
            ]
            .spacing(20)
            .into(),
        );
    }
    let mut chips = row![].spacing(8);
    for part in Part::ALL {
        chips = chips.push(crate::ui::components::chip(
            look,
            part.label(),
            part.chosen(&ask.sections),
            bk(Bk::Toggle(part)),
        ));
    }
    let any = any_chosen(&ask.sections);
    let body = column![
        title(app, s::backup_import_title()),
        para(s::backup_import_body(), BODY, p.dim),
        container(bar_at_end(
            scrollable(chips.wrap().vertical_spacing(8))
                .style(styles::scrollbar(p))
                .height(Length::Shrink)
        ),)
        .max_height(fields_room(f, 80.0)),
        buttons(vec![
            kind_button(
                look,
                Kind::Text,
                s::cancel(),
                None,
                40.0,
                Some(x(X::Cancel))
            ),
            kind_button(
                look,
                Kind::Text,
                s::backup_replace(),
                None,
                40.0,
                any.then_some(bk(Bk::AskReplace))
            ),
            kind_button(
                look,
                Kind::Filled,
                s::backup_merge(),
                None,
                40.0,
                any.then_some(bk(Bk::Merge))
            ),
        ]),
    ]
    .spacing(20);
    modal(app, f, 520.0, body.into())
}

/// "Add to library" for a file opened from outside: where its copy goes, then how far it is.
fn add_file_dialog<'a>(app: &'a App, f: &Frame, ask: &'a crate::app::add_file::Ask) -> El<'a> {
    use crate::app::add_file::Af;
    let p = app.look.p;
    let look = app.look;
    let cancel = kind_button(
        look,
        Kind::Text,
        s::cancel(),
        None,
        40.0,
        Some(x(X::Cancel)),
    );
    let mut body = column![title(app, s::add_to_library())].spacing(20);
    let Some(folder) = ask.folders.get(ask.chosen) else {
        body = body
            .push(para(s::add_file_no_folder(), BODY, p.dim))
            .push(buttons(vec![
                cancel,
                kind_button(
                    look,
                    Kind::Filled,
                    s::add_folder(),
                    None,
                    40.0,
                    Some(x(X::AddFile(Af::AddFolder))),
                ),
            ]));
        return modal(app, f, 440.0, body.into());
    };
    let name = |path: &std::path::Path| {
        let last = path.file_name().unwrap_or(path.as_os_str());
        last.to_string_lossy().into_owned()
    };
    let words = crate::i18n::fmt(crate::i18n::tmpl::add_file_body(), &[&name(&ask.file)]);
    body = body.push(para(words, BODY, p.dim));
    let copying = ask.copying.as_ref();
    if ask.folders.len() > 1 && copying.is_none() {
        let mut chips = row![].spacing(8);
        for (n, folder) in ask.folders.iter().enumerate() {
            chips = chips.push(crate::ui::components::chip(
                look,
                &name(folder),
                n == ask.chosen,
                x(X::AddFile(Af::Folder(n))),
            ));
        }
        body = body.push(
            container(bar_at_end(
                scrollable(chips.wrap().vertical_spacing(8))
                    .style(styles::scrollbar(p))
                    .height(Length::Shrink),
            ))
            .max_height(fields_room(f, 160.0)),
        );
    }
    body = body.push(para(folder.to_string_lossy(), SECONDARY, p.on));
    let mut choices = vec![cancel];
    match copying {
        Some(copying) => {
            body = body.push(progress(p, copying.done));
        }
        None => choices.push(kind_button(
            look,
            Kind::Filled,
            s::add_to_library(),
            None,
            40.0,
            Some(x(X::AddFile(Af::Confirm))),
        )),
    }
    modal(app, f, 440.0, body.push(buttons(choices)).into())
}

/// What an imported listening history came to (the phone's report), with its offer to turn on
/// "Learn from my habits".
fn history_imported_dialog<'a>(
    app: &'a App,
    f: &Frame,
    summary: &'a crate::app::listens::Summary,
) -> El<'a> {
    use crate::app::listens::Ls;
    let p = app.look.p;
    let look = app.look;
    let mut lines = column![].spacing(4);
    for line in summary.lines() {
        lines = lines.push(para(line, BODY, p.on));
    }
    if summary.offer_habits {
        lines = lines.push(
            container(para(s::history_import_habits_hint(), BODY, p.dim)).padding(Padding {
                top: 8.0,
                right: 0.0,
                bottom: 0.0,
                left: 0.0,
            }),
        );
    }
    let actions = if summary.offer_habits {
        vec![
            kind_button(look, Kind::Text, s::close(), None, 40.0, Some(x(X::Cancel))),
            kind_button(
                look,
                Kind::Filled,
                s::history_import_habits_on(),
                None,
                40.0,
                Some(Message::Listens(Ls::HabitsOn)),
            ),
        ]
    } else {
        vec![kind_button(
            look,
            Kind::Filled,
            s::close(),
            None,
            40.0,
            Some(x(X::Cancel)),
        )]
    };
    let body = column![
        title(app, s::history_import_section()),
        container(bar_at_end(
            scrollable(lines)
                .style(styles::scrollbar(p))
                .height(Length::Shrink)
        ),)
        .max_height(fields_room(f, 48.0)),
        buttons(actions),
    ]
    .spacing(20);
    modal(app, f, 480.0, body.into())
}

/// How many files the list of failures shows at once: a drive unplugged fails every file it had,
/// and each row has buttons. The rest follow as the first ones are dealt with.
const FAILURES_SHOWN: usize = 200;

/// The tracks the analysis could not analyse: each file, why, and what can be done about it.
fn failures_dialog<'a>(app: &'a App, f: &Frame) -> El<'a> {
    let p = app.look.p;
    let look = app.look;
    let mut rows = column![].spacing(12);
    let st = &app.x.analysis;
    // Another program is on the disk: nothing is tried before a restart.
    let can_retry = !matches!(st.state, lj_app_analysis::State::Stopped(why) if !why.can_retry());
    let small = |words, m: Option<X>| kind_button(look, Kind::Text, words, None, 32.0, m.map(x));
    for fl in st.failures.iter().take(FAILURES_SHOWN) {
        rows = rows.push(
            column![
                broken(fl.path.clone()).color(p.on),
                para(s::analysis_failure_reason(fl.reason), SECONDARY, p.dim),
                buttons(vec![
                    small(
                        s::retry(),
                        can_retry.then(|| X::AnalysisRetry(Some(fl.id.clone())))
                    ),
                    small(s::remove_from_app(), Some(X::AnalysisRemove(fl.id.clone()))),
                ]),
            ]
            .spacing(2),
        );
    }
    let more = st.failures.len().saturating_sub(FAILURES_SHOWN);
    if more > 0 {
        rows = rows.push(label(
            format!("+ {}", crate::i18n::count(more as u64)),
            BODY,
            p.dim,
        ));
    }
    let words = height_of(s::analysis_problems_body(), BODY, inside(f, 560.0));
    let room = room_beside(f, 28.0 + 3.0 * 20.0 + 40.0 + words);
    let body = column![
        title(app, s::analysis_problems()),
        para(s::analysis_problems_body(), BODY, p.dim),
        container(bar_at_end(
            scrollable(container(rows).padding(Padding {
                top: 0.0,
                right: 12.0,
                bottom: 0.0,
                left: 0.0,
            }))
            .style(styles::scrollbar(p))
            .height(Length::Shrink)
        ),)
        .max_height(fields_room(f, 48.0).min(room)),
        buttons(vec![
            kind_button(
                look,
                Kind::Text,
                s::analysis_retry_all(),
                None,
                40.0,
                can_retry.then(|| x(X::AnalysisRetry(None)))
            ),
            kind_button(
                look,
                Kind::Filled,
                s::close(),
                None,
                40.0,
                Some(x(X::Cancel))
            )
        ]),
    ]
    .spacing(20);
    modal(app, f, 560.0, body.into())
}

/// The player's output chooser: what Settings → Sound has for the output, over the window.
fn output_dialog<'a>(app: &'a App, f: &Frame) -> El<'a> {
    let cards = column![
        super::settings::output_device(app, inside(f, 520.0) - 36.0),
        super::settings::output_level(app)
    ]
    .spacing(12);
    let body = column![
        container(bar_at_end(
            scrollable(cards)
                .style(styles::scrollbar(app.look.p))
                .height(Length::Shrink)
        ))
        .max_height(fields_room(f, 0.0)),
        buttons(vec![kind_button(
            app.look,
            Kind::Filled,
            s::close(),
            None,
            40.0,
            Some(x(X::Cancel))
        )]),
    ]
    .spacing(20);
    modal(app, f, 520.0, body.into())
}

/// The snackbar: bottom centre, above the player bar, with Undo when there is one.
pub fn snackbar<'a>(app: &'a App, f: &Frame) -> Option<El<'a>> {
    let snack = app.x.snack.as_ref()?;
    let p = app.look.p;
    // Inverse colours, as Material's snackbar.
    let bg = if p.dark {
        Color::from_rgb8(0xE6, 0xE1, 0xE5)
    } else {
        Color::from_rgb8(0x31, 0x30, 0x33)
    };
    let fg = if p.dark {
        Color::from_rgb8(0x31, 0x30, 0x33)
    } else {
        Color::from_rgb8(0xF4, 0xEF, 0xF4)
    };
    let mut r = row![container(broken(snack.text.clone()).color(fg)).width(Length::Fill)]
        .spacing(12)
        .align_y(Alignment::Center);
    if snack.undo.is_some() {
        let action = s::undo();
        r = r.push(
            iced::widget::button(text(action).size(14).font(MEDIUM).color(if p.dark {
                Color::from_rgb8(0x67, 0x50, 0xA4)
            } else {
                Color::from_rgb8(0xD0, 0xBC, 0xFF)
            }))
            .padding(Padding::from([6.0, 10.0]))
            .style(styles::bare(fg))
            .on_press(x(X::SnackAction)),
        );
    }
    let width = (f.width - 32.0).min(560.0);
    let bar_h = crate::theme::size::BAR;
    let boxed = container(r)
        .padding(Padding::from([8.0, 16.0]))
        .width(Length::Fixed(width))
        .style(move |_| container::Style {
            background: Some(Background::Color(bg)),
            border: Border {
                radius: 8.0.into(),
                ..Default::default()
            },
            ..Default::default()
        });
    Some(
        container(opaque(boxed))
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Alignment::Center)
            .align_y(Alignment::End)
            .padding(Padding {
                top: 0.0,
                right: 0.0,
                bottom: bar_h + 16.0,
                left: 0.0,
            })
            .into(),
    )
}
