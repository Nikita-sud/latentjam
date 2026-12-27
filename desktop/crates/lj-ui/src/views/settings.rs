// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Settings: the sections on the left (300 px), the open one on the right; in a narrow window
//! the list first, a section opening with a back arrow. Only what works on the desktop is here.

use std::cell::RefCell;

use iced::widget::{
    button, column, container, image, row, scrollable, slider, text, vertical_slider, Space,
};
use iced::{Alignment, Background, Color, Length, Padding};

use super::pages::{card, main_area, setting_row, setting_words, Head};
use super::El;
use crate::app::extra::{hidden_rows, Section, X};
use crate::app::{App, Message};
use crate::settings::ThemePref;
use crate::strings as s;
use crate::theme::styles::{self, Kind};
use crate::theme::{alpha, Pal, Shape, Type, BODY, CAPTION, MEDIUM, SECONDARY, SEMIBOLD};
use crate::ui::components::{
    chip, chip_width, icon_button, kind_button, kind_button_width, label, para, switch,
    switch_maybe, tip,
};
use crate::ui::icons::{icon, Icon};
use crate::ui::layout::{Frame, Mode};
use crate::ui::widgets::clip::{clip, width_of};
use crate::ui::widgets::mirror::{self, bar_at_end, upright};

const NAV: f32 = 300.0;

fn meta(sec: Section) -> (&'static str, &'static str, Icon) {
    match sec {
        Section::Appearance => (s::appearance(), s::set_appearance_sub(), Icon::Settings),
        Section::Pages => (s::pages(), s::pages_sub(), Icon::Sort),
        Section::Sound => (s::set_sound(), s::set_sound_sub(), Icon::VolumeUp),
        Section::Library => (s::library(), s::set_library_sub(), Icon::Folder),
        Section::Smart => (s::set_smart(), s::set_smart_sub(), Icon::Mark),
        Section::Privacy => (s::set_privacy(), s::set_privacy_sub(), Icon::VisibilityOff),
        Section::Backup => (s::set_backup(), s::set_backup_sub(), Icon::FileOpen),
        Section::About => (s::set_about(), s::set_about_sub(), Icon::Info),
    }
}

fn group_of(sec: Section) -> &'static str {
    match sec {
        Section::Appearance | Section::Pages | Section::Sound => s::set_preferences(),
        Section::Library | Section::Smart => s::set_music(),
        Section::Privacy | Section::Backup | Section::About => s::set_data(),
    }
}

/// The list of sections; `beside` when the open section is shown next to it (wide window).
fn nav<'a>(app: &'a App, width: Length, beside: bool) -> El<'a> {
    let p = app.look.p;
    let mut col = column![].spacing(2);
    let mut last = "";
    for sec in Section::ALL {
        let g = group_of(sec);
        if g != last {
            last = g;
            col = col.push(
                container(label(g, Type::new(12.0, 16.0, MEDIUM), p.dim)).padding(Padding {
                    top: 14.0,
                    right: 12.0,
                    bottom: 6.0,
                    left: 12.0,
                }),
            );
        }
        let (name, sub, ic) = meta(sec);
        let on = app.x.section == sec && (beside || app.x.section_open);
        let ink = if sec == Section::Smart {
            alpha(p.smart, 0.6)
        } else if on {
            p.on
        } else {
            p.dim
        };
        let body = row![
            icon(ic, 20.0, ink, sec == Section::Smart || on),
            column![
                clip(name, if on { BODY.weight(SEMIBOLD) } else { BODY }).color(p.on),
                // Wrapped, not cut: the longer languages take a second line.
                para(sub, SECONDARY, p.dim)
            ]
            .width(Length::Fill)
        ]
        .spacing(14)
        .align_y(Alignment::Center);
        col = col.push(
            button(container(body).padding(Padding::from([8.0, 12.0])))
                .padding(0)
                .width(Length::Fill)
                .style(styles::row_button(app.look, p.on, on, app.look.r(12.0)))
                .on_press(Message::X(X::Section(sec))),
        );
    }
    container(col)
        .padding(Padding::from([0.0, 8.0]))
        .width(width)
        .into()
}

/// A chip whose name is too long for the `room` of its card is cut: the tooltip has it whole.
fn whole_in_tip<'a>(app: &'a App, room: f32, chip: El<'a>, name: &str, on: bool) -> El<'a> {
    if chip_width(name, on) <= room {
        chip
    } else {
        tip(
            chip,
            name,
            app.look.p,
            iced::widget::tooltip::Position::Bottom,
        )
    }
}

pub(super) fn chips_row<'a>(items: Vec<El<'a>>) -> El<'a> {
    let mut r = row![].spacing(8);
    for i in items {
        r = r.push(i);
    }
    r.wrap().into()
}

fn appearance<'a>(app: &'a App) -> El<'a> {
    let p = app.look.p;
    let look = app.look;
    let theme = app.settings.theme;
    let shape = Shape::from_name(&app.settings.shape).unwrap_or_default();
    let mut theme_col = column![
        label(s::theme(), SECONDARY, p.on),
        chips_row(vec![
            chip(
                look,
                s::theme_system(),
                theme == ThemePref::System,
                Message::SetTheme(ThemePref::System)
            ),
            chip(
                look,
                s::theme_light(),
                theme == ThemePref::Light,
                Message::SetTheme(ThemePref::Light)
            ),
            chip(
                look,
                s::theme_dark(),
                theme == ThemePref::Dark,
                Message::SetTheme(ThemePref::Dark)
            ),
        ])
    ]
    .spacing(10);
    if theme == ThemePref::System && app.system_dark.is_none() {
        theme_col = theme_col.push(para(s::theme_system_unknown(), SECONDARY, p.dim));
    }
    if let Some(black) = super::appearance::pure_black(app) {
        theme_col = theme_col.push(black);
    }
    column![
        card(app, s::appearance(), theme_col.into()),
        language(app),
        super::appearance::colors(app),
        super::appearance::cloud(app),
        super::appearance::background(app),
        card(
            app,
            s::shape(),
            column![
                chips_row(vec![
                    chip(
                        look,
                        s::shape_round(),
                        shape == Shape::Round,
                        Message::SetShape(Shape::Round)
                    ),
                    chip(
                        look,
                        s::shape_soft(),
                        shape == Shape::Soft,
                        Message::SetShape(Shape::Soft)
                    ),
                    chip(
                        look,
                        s::shape_sharp(),
                        shape == Shape::Sharp,
                        Message::SetShape(Shape::Sharp)
                    ),
                ]),
                para(s::shape_note(), SECONDARY, p.dim)
            ]
            .spacing(10)
            .into()
        ),
        card(
            app,
            "",
            setting_row(
                app,
                s::remaining_time(),
                "",
                switch(look, app.settings.time_remaining, Message::ToggleRemaining)
            )
        ),
    ]
    .spacing(12)
    .into()
}

/// "Language": the system's, or one of the phone's in its own name.
fn language<'a>(app: &'a App) -> El<'a> {
    use crate::i18n::Lang;
    let look = app.look;
    let chosen = Lang::from_code(&app.settings.language);
    let mut chips = vec![chip(
        look,
        s::language_system(),
        chosen.is_none(),
        Message::SetLanguage(None),
    )];
    for l in Lang::ALL {
        chips.push(chip(
            look,
            l.native_name(),
            chosen == Some(l),
            Message::SetLanguage(Some(l)),
        ));
    }
    card(
        app,
        s::language(),
        column![
            chips_row(chips),
            para(s::language_note(), SECONDARY, app.look.p.dim)
        ]
        .spacing(10)
        .into(),
    )
}

thread_local! {
    static CURVE: RefCell<Option<(CurveKey, image::Handle, f32, f32)>> = const { RefCell::new(None) };
}

type CurveKey = ([i32; 10], i32, bool, u32, u32, [u8; 4], i32);

/// The curve over the frequencies the graph spans at `rate`: 20 Hz to 20 kHz, or as far as the
/// stream reaches; and the level reserve in dB.
fn response(eq: &lj_dsp::EqSettings, rate: i32) -> (Vec<f32>, f32) {
    const N: usize = 96;
    let span = curve_top(rate) / 20.0;
    let freqs: Vec<f32> = (0..N)
        .map(|i| 20.0 * span.powf(i as f32 / (N - 1) as f32))
        .collect();
    let mut db = vec![0.0f32; N];
    let headroom =
        lj_dsp::frequency_response(rate, eq.enabled, &eq.levels, eq.bass, &freqs, &mut db);
    (db, headroom)
}

fn curve_top(rate: i32) -> f32 {
    (rate as f32 * 0.49).min(20_000.0)
}

/// The equalizer's frequency response drawn into a picture (iced here has no canvas), and the
/// level reserve in dB. Drawn again only when the curve or its size changes. `held` is the graph's
/// scale (`eq_scale`), which grows here with the curve.
fn curve(
    eq: &lj_dsp::EqSettings,
    rate: i32,
    held: &std::cell::Cell<f32>,
    (w, h): (u32, u32),
    ink: Color,
    line: Color,
) -> (image::Handle, f32) {
    let rgba = |c: Color| {
        [
            (c.r * 255.0) as u8,
            (c.g * 255.0) as u8,
            (c.b * 255.0) as u8,
            (c.a * 255.0) as u8,
        ]
    };
    let key: CurveKey = (eq.levels, eq.bass, eq.enabled, w, h, rgba(ink), rate);
    if let Some(hit) = CURVE.with(|c| {
        c.borrow()
            .as_ref()
            .filter(|(k, ..)| *k == key)
            .filter(|(_, _, _, scale)| *scale == held.get())
            .map(|(_, img, hr, _)| (img.clone(), *hr))
    }) {
        return hit;
    }
    let (db, headroom) = response(eq, rate);
    let peak = db.iter().fold(0.0f32, |m, d| m.max(d.abs()));
    let scale = crate::app::extra::eq_scale(held.get(), peak);
    held.set(scale);
    let mut pix = tiny_skia::Pixmap::new(w.max(1), h.max(1)).expect("size");
    let y = |d: f32| h as f32 / 2.0 - (d / scale).clamp(-1.0, 1.0) * (h as f32 / 2.0 - 6.0);
    let mut paint = tiny_skia::Paint {
        anti_alias: true,
        ..Default::default()
    };
    let c = rgba(line);
    paint.set_color_rgba8(c[0], c[1], c[2], c[3]);
    let mut mid = tiny_skia::PathBuilder::new();
    mid.move_to(0.0, h as f32 / 2.0);
    mid.line_to(w as f32, h as f32 / 2.0);
    if let Some(path) = mid.finish() {
        pix.stroke_path(
            &path,
            &paint,
            &tiny_skia::Stroke {
                width: 1.0,
                ..Default::default()
            },
            tiny_skia::Transform::identity(),
            None,
        );
    }
    let c = rgba(ink);
    paint.set_color_rgba8(c[0], c[1], c[2], c[3]);
    let mut pb = tiny_skia::PathBuilder::new();
    for (i, d) in db.iter().enumerate() {
        let x = i as f32 / (db.len() - 1) as f32 * (w as f32 - 4.0) + 2.0;
        if i == 0 {
            pb.move_to(x, y(*d));
        } else {
            pb.line_to(x, y(*d));
        }
    }
    if let Some(path) = pb.finish() {
        pix.stroke_path(
            &path,
            &paint,
            &tiny_skia::Stroke {
                width: 2.0,
                line_cap: tiny_skia::LineCap::Round,
                line_join: tiny_skia::LineJoin::Round,
                ..Default::default()
            },
            tiny_skia::Transform::identity(),
            None,
        );
    }
    // tiny-skia keeps premultiplied pixels; iced takes straight RGBA.
    let mut bytes = pix.take();
    for px in bytes.as_chunks_mut::<4>().0 {
        let a = px[3] as u32;
        if a > 0 && a < 255 {
            for ch in &mut px[..3] {
                *ch = ((*ch as u32 * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
    let img = image::Handle::from_rgba(w.max(1), h.max(1), bytes);
    CURVE.with(|c| *c.borrow_mut() = Some((key, img.clone(), headroom, scale)));
    (img, headroom)
}

pub(super) fn band_label(hz: i32) -> String {
    if hz >= 1000 {
        format!("{}k", hz / 1000)
    } else {
        hz.to_string()
    }
}

/// Where the music goes (the phone's output chooser, AudioOutputChooser.android.kt): the system
/// default first, named after the device it is now, then every device; a note when the chosen
/// device is not there; a Refresh button where the system does not say when devices come or go. The
/// card has `room` inside.
pub(super) fn output_device<'a>(app: &'a App, room: f32) -> El<'a> {
    use crate::app::outputs::Out;
    use lj_audio::OutputChoice;
    let p = app.look.p;
    let look = app.look;
    let choice = &app.ps.output_choice;
    let default_name = app.outputs.default_device().map(|d| d.name.as_str());
    let device = |name: &str, on: bool, to: OutputChoice| -> El<'a> {
        let chip = chip(look, name, on, Message::Output(Out::Choose(to)));
        whole_in_tip(app, room, chip, name, on)
    };
    let mut chips = vec![device(
        &s::output_system_default_named(default_name),
        *choice == OutputChoice::SystemDefault,
        OutputChoice::SystemDefault,
    )];
    for d in &app.outputs.devices {
        chips.push(device(
            &d.name,
            choice.device() == Some(&d.id),
            OutputChoice::Device(d.id.clone()),
        ));
    }
    let mut col = column![chips_row(chips)].spacing(10);
    if app.ps.output_fell_back {
        col = col.push(para(s::output_not_connected(), CAPTION, p.primary));
    }
    if !app.outputs.source.watched {
        col = col.push(kind_button(
            look,
            Kind::Tonal,
            s::output_refresh(),
            None,
            32.0,
            Some(Message::Output(Out::Refresh)),
        ));
    }
    card(app, s::output_title(), col.into())
}

/// A slider across a card: `value` between `from` and `to` in steps of `step`.
fn amount<'a>(
    p: Pal,
    on: bool,
    (from, to): (f32, f32),
    value: f32,
    step: f32,
    change: impl Fn(f32) -> Message + Copy + 'a,
) -> El<'a> {
    mirror::slider(move |turned| {
        let shown = if turned { from + to - value } else { value };
        slider(from..=to, shown, change)
            .step(step)
            .style(move |theme: &iced::Theme, status| {
                let mut look = handle(p, on)(theme, status);
                if turned {
                    let (before, after) = look.rail.backgrounds;
                    look.rail.backgrounds = (after, before);
                }
                look
            })
            .into()
    })
}

/// A slider's look on this page; `on` says it does something now.
fn handle(p: Pal, on: bool) -> impl Fn(&iced::Theme, slider::Status) -> slider::Style {
    move |_: &iced::Theme, _| slider::Style {
        rail: slider::Rail {
            backgrounds: (
                Background::Color(if on { p.on } else { p.dim }),
                Background::Color(alpha(p.on, 0.22)),
            ),
            width: 4.0,
            border: styles::border(Color::TRANSPARENT, 0.0, 2.0),
        },
        handle: slider::Handle {
            shape: slider::HandleShape::Circle { radius: 8.0 },
            background: Background::Color(if on { p.on } else { p.dim }),
            border_width: 0.0,
            border_color: Color::TRANSPARENT,
        },
    }
}

/// The level of the output in use, which is that output's own.
pub(super) fn output_level<'a>(app: &'a App) -> El<'a> {
    let p = app.look.p;
    let look = app.look;
    let pre = app.ps.equalizer.preamp;
    // The level is the output's own: say which output it is for.
    let mut level_words = column![para(s::output_level_note(), SECONDARY, p.dim)]
        .spacing(4)
        .width(Length::Fill);
    if let Some(d) = &app.ps.output_device {
        level_words = level_words.push(para(s::output_route(&d.name), CAPTION, p.dim));
    }
    card(
        app,
        s::output_level(),
        column![
            row![
                level_words,
                label(s::db_words(pre as f32 / 100.0), BODY.weight(SEMIBOLD), p.on)
            ]
            .spacing(12),
            row![
                kind_button(
                    look,
                    Kind::Tonal,
                    &s::db_number(-0.5),
                    None,
                    32.0,
                    (pre > -3000).then_some(Message::X(X::Preamp(pre - 50)))
                ),
                amount(p, true, (-3000.0, 0.0), pre as f32, 50.0, |x| {
                    Message::X(X::Preamp(x as i32))
                }),
                kind_button(
                    look,
                    Kind::Tonal,
                    &s::db_number(0.5),
                    None,
                    32.0,
                    (pre < 0).then_some(Message::X(X::Preamp(pre + 50)))
                ),
            ]
            .spacing(12)
            .align_y(Alignment::Center)
        ]
        .spacing(12)
        .into(),
    )
}

/// The height of the equalizer's graph.
const CURVE_H: f32 = 90.0;

fn sound<'a>(app: &'a App, width: f32, room: f32) -> El<'a> {
    let p = app.look.p;
    let look = app.look;
    let eq = app.ps.equalizer;
    let presets = lj_playback::software_equalizer::SoftwareEqualizerSettings::PRESETS;
    let current = presets
        .iter()
        .position(|l| *l == eq.levels && eq.bass == 0 && eq.enabled);
    let mut chips = Vec::new();
    for (i, name) in s::preset_names().iter().enumerate() {
        chips.push(chip(
            look,
            name,
            current == Some(i),
            Message::X(X::EqPreset(i)),
        ));
    }
    // Then the ones the listener saved, and what can be done with them
    // (EqualizerCustomPresets.kt:64-98).
    let saved = app.saved_eq_presets();
    let playing = app.playing_eq_preset(&saved);
    for (i, preset) in saved.iter().enumerate() {
        let on = playing == Some(i);
        let apply = crate::app::eq_presets::ep(crate::app::eq_presets::Ep::Apply(i));
        let chip = chip(look, &preset.name, on, apply);
        chips.push(whole_in_tip(app, room, chip, &preset.name, on));
    }
    let preset_tools = {
        use crate::app::eq_presets::{ep, Ep};
        // A curve that is not heard is not offered for saving: the equalizer must be on.
        let mut tools = vec![kind_button(
            look,
            Kind::Tonal,
            s::eq_preset_save(),
            None,
            32.0,
            eq.enabled.then(|| ep(Ep::AskSave)),
        )];
        if playing.is_some() {
            let mut tool = |words, press| {
                tools.push(kind_button(
                    look,
                    Kind::Text,
                    words,
                    None,
                    32.0,
                    Some(press),
                ));
            };
            tool(s::rename(), ep(Ep::AskRename));
            tool(s::delete(), ep(Ep::AskDelete));
        }
        chips_row(tools)
    };
    const SCALE_W: f32 = 44.0;
    let curve_w = (width - 36.0).clamp(150.0, 620.0) - SCALE_W;
    // The curve as the stream in use gets it; before one is open, as most do.
    let rate = app
        .ps
        .stream_rate
        .and_then(|r| i32::try_from(r).ok())
        .filter(|r| *r > 0)
        .unwrap_or(48_000);
    let scale = crate::ui::icons::scale().max(1.0);
    let (img, headroom) = curve(
        &eq,
        rate,
        &app.x.eq_scale,
        ((curve_w * scale) as u32, (CURVE_H * scale) as u32),
        if eq.enabled { p.on } else { p.dim },
        p.line,
    );
    let eq_head = container(
        column![
            setting_row(
                app,
                s::equalizer(),
                "",
                switch(look, eq.enabled, Message::X(X::EqEnabled(!eq.enabled)))
            ),
            para(s::eq_note(), SECONDARY, p.dim)
        ]
        .spacing(4),
    )
    .padding(18)
    .width(Length::Fill)
    .style(styles::rounded(p.chip, app.look.r(16.0)));
    // Half the bands under the other half where a band would be narrower than its words.
    let widest = (lj_dsp::equalizer::BAND_FREQUENCIES.iter())
        .map(|hz| width_of(&band_label(*hz), CAPTION))
        .fold(width_of(&s::db_number(-12.5), CAPTION), f32::max);
    let count = lj_dsp::equalizer::BAND_FREQUENCIES.len();
    let in_line = |n: usize| (room - 4.0 * (n as f32 - 1.0)) / n as f32 >= widest;
    let line = if in_line(count) {
        count
    } else {
        count.div_ceil(2)
    };
    let mut bands: Vec<El<'a>> = Vec::new();
    for (i, hz) in lj_dsp::equalizer::BAND_FREQUENCIES.iter().enumerate() {
        let v = eq.levels[i];
        // Out of this stream's range: the saved level stays, and can be moved again at a higher
        // rate.
        let live = (*hz as f32) < rate as f32 * 0.45;
        bands.push(
            column![
                label(s::db_number(v as f32 / 100.0), CAPTION, p.dim),
                vertical_slider(-1500.0..=1500.0, v as f32, move |x: f32| {
                    if live {
                        Message::X(X::EqBand(i, ((x / 50.0).round() * 50.0) as i32))
                    } else {
                        Message::Nothing
                    }
                })
                .step(50.0_f32)
                .height(Length::Fixed(150.0))
                .width(24.0)
                .style(handle(p, eq.enabled && live)),
                label(band_label(*hz), CAPTION, p.dim),
            ]
            .spacing(6)
            .align_x(Alignment::Center)
            .width(Length::Fill)
            .into(),
        );
    }
    let mut lines = column![].spacing(12);
    while !bands.is_empty() {
        let rest = bands.split_off(line.min(bands.len()));
        lines = lines.push(row(bands).spacing(4).align_y(Alignment::Center));
        bands = rest;
    }
    let bass = column![
        row![
            label(s::bass(), BODY, p.on),
            Space::new().width(Length::Fill),
            label(crate::i18n::percent(eq.bass / 10), SECONDARY, p.dim)
        ],
        amount(p, eq.enabled, (0.0, 1000.0), eq.bass as f32, 10.0, |x| {
            Message::X(X::EqBass(((x / 10.0).round() * 10.0) as i32))
        })
    ]
    .spacing(6);
    let end = app.x.eq_scale.get() as i32;
    let mark = |words: String| label(words, CAPTION, p.dim);
    // The rate between the ends of the scale, or under them where it would lie on them.
    let ends = [
        "20 Hz".to_string(),
        format!("{} kHz", s::trim_khz(curve_top(rate))),
    ];
    let preview = s::eq_rate(app.ps.stream_rate, rate);
    let taken: f32 = ends.iter().map(|w| width_of(w, CAPTION)).sum();
    let between = taken + width_of(&preview, CAPTION) + 2.0 * 8.0 <= curve_w;
    let [low, high] = ends.map(mark);
    let (middle, under): (El<'a>, Option<El<'a>>) = if between {
        let words = container(mark(preview)).center_x(Length::Fill);
        (words.into(), None)
    } else {
        let words = container(para(preview, CAPTION, p.dim)).padding(Padding {
            left: SCALE_W,
            ..Padding::ZERO
        });
        (Space::new().width(Length::Fill).into(), Some(words.into()))
    };
    let graph = column![
        row![
            column![
                mark(format!("+{end}")),
                Space::new().height(Length::Fill),
                mark(s::db_words(0.0)),
                Space::new().height(Length::Fill),
                mark(format!("\u{2212}{end}")),
            ]
            .width(Length::Fixed(SCALE_W))
            .height(Length::Fixed(CURVE_H)),
            image(img)
                .width(Length::Fixed(curve_w))
                .height(Length::Fixed(CURVE_H)),
        ],
        row![
            Space::new().width(Length::Fixed(SCALE_W)),
            low,
            middle,
            high,
        ]
        .width(Length::Fixed(SCALE_W + curve_w)),
    ]
    .push(under)
    .spacing(2);
    let reserve = s::level_reserve(-headroom);
    let beside = width_of(s::freq_response(), BODY) + 8.0 + width_of(&reserve, SECONDARY) <= room;
    let title = para(s::freq_response(), BODY, p.on);
    let reserve = label(reserve, SECONDARY, p.dim);
    let response: El<'a> = if beside {
        row![container(title).width(Length::Fill), reserve].into()
    } else {
        column![title, reserve].spacing(2).into()
    };
    let presets_card = card(
        app,
        s::presets(),
        column![
            chips_row(chips),
            preset_tools,
            response,
            // Low to high is left to right in every language: an axis, not a line of words.
            upright(graph),
            upright(lines),
            para(s::freq_note(), CAPTION, p.dim),
            bass,
        ]
        .spacing(12)
        .into(),
    );
    let level = output_level(app);
    // The phone's normalization card: the switch, and with it on, what it did to the playing
    // track (EqualizerSettings.kt).
    let normalize = app.ps.normalize_volume;
    let mut normalization = column![setting_row(
        app,
        s::normalize_volume(),
        s::normalize_volume_note(),
        switch(look, normalize, Message::X(X::NormalizeVolume(!normalize)))
    )]
    .spacing(8);
    if normalize {
        use lj_player::loudness::NormalizationPhase as Phase;
        let status = app.ps.normalization;
        let words = match status.phase {
            Phase::Off | Phase::Waiting => s::normalization_waiting().to_string(),
            Phase::Measuring => s::normalization_measuring().to_string(),
            Phase::Unavailable => s::normalization_unavailable().to_string(),
            Phase::Ready if status.reduction_db < 0.05 => s::normalization_unchanged().to_string(),
            Phase::Ready => s::normalization_reduced(status.reduction_db),
        };
        normalization = normalization.push(para(words, CAPTION, p.primary));
    }
    let normalization = card(app, "", normalization.into());
    let xf = app.ps.crossfade_seconds;
    // The slider becomes the longest blend; SMART shortens it across a change. With the slider at
    // 0 there is nothing to shorten, so the switch waits for it (as on the phone).
    let adaptive = app.ps.adaptive_crossfade;
    let transitions = card(
        app,
        s::transitions(),
        column![
            row![
                container(para(s::transitions_note(), SECONDARY, p.dim)).width(Length::Fill),
                label(
                    if xf == 0 {
                        s::transitions_off().to_string()
                    } else {
                        s::seconds(xf)
                    },
                    BODY.weight(SEMIBOLD),
                    p.on
                )
            ]
            .spacing(12),
            amount(p, true, (0.0, 12.0), xf as f32, 1.0, |x| {
                Message::X(X::Crossfade(x.round() as i32))
            }),
            setting_row(
                app,
                s::adaptive_crossfade(),
                s::adaptive_crossfade_note(),
                switch_maybe(
                    look,
                    adaptive,
                    (xf > 0).then_some(Message::X(X::AdaptiveCrossfade(!adaptive)))
                )
            ),
            para(s::gapless_note(), CAPTION, p.dim),
        ]
        .spacing(12)
        .into(),
    );
    column![
        output_device(app, room),
        eq_head,
        presets_card,
        level,
        normalization,
        transitions
    ]
    .spacing(12)
    .into()
}

fn library<'a>(app: &'a App, room: f32) -> El<'a> {
    let p = app.look.p;
    let look = app.look;
    let mut folders = column![].spacing(4);
    for folder in app.library.folders() {
        folders = folders.push(
            row![
                icon(Icon::Folder, 20.0, p.dim, false),
                clip(folder.display().to_string(), BODY).color(p.on),
                icon_button(
                    Icon::Close,
                    32.0,
                    18.0,
                    p.dim,
                    None,
                    true,
                    app.scanning
                        .is_none()
                        .then(|| Message::X(X::RemoveFolder(folder.clone()))),
                    s::remove_folder(),
                    p
                )
            ]
            .spacing(12)
            .align_y(Alignment::Center),
        );
        // A drive unplugged or a share not mounted: its songs are not shown, but nothing of
        // them is forgotten.
        if app.x.scan_reach.away_folders().contains(folder) {
            folders = folders.push(para(s::folder_away(), CAPTION, p.dim));
        } else if app.x.scan_reach.emptied_folders().contains(folder) {
            // Read, and nothing where its songs were (emptied, or a mount point left empty):
            // not "can't be read", but its songs are kept all the same.
            folders = folders.push(para(s::folder_emptied(), CAPTION, p.dim));
        }
    }
    let scan_words = match &app.scanning {
        Some(pr) => s::scan_progress(pr.done, pr.found),
        None => s::tracks(app.lib.songs.len()),
    };
    let hidden = app.x.stores.hidden_set.len();
    column![
        // The phone lists them above its Library section, only while a file waits.
        super::interrupted::card_view(app),
        card(
            app,
            s::folders_in_library(),
            column![
                folders,
                label(scan_words, SECONDARY, p.dim),
                chips_row(vec![
                    kind_button(
                        look,
                        Kind::Tonal,
                        s::add_folder(),
                        Some(Icon::CreateNewFolder),
                        36.0,
                        Some(Message::AddFolder)
                    ),
                    kind_button(
                        look,
                        Kind::Text,
                        if app.scanning.is_some() {
                            s::refreshing()
                        } else {
                            s::refresh()
                        },
                        None,
                        36.0,
                        (app.scanning.is_none() && !app.library.folders().is_empty())
                            .then_some(Message::Refresh)
                    ),
                ]),
                para(s::folder_remove_note(), CAPTION, p.dim),
            ]
            .spacing(12)
            .into()
        ),
        card(
            app,
            s::hidden_tracks(),
            column![
                para(s::hidden_tracks_body(), SECONDARY, p.dim),
                para(
                    if hidden == 0 {
                        s::hidden_tracks_empty().to_string()
                    } else {
                        s::hidden_count(hidden)
                    },
                    BODY,
                    p.on
                ),
            ]
            .push((hidden > 0).then(|| hidden_list(app)))
            .spacing(12)
            .into()
        ),
        // The phone's Library > Audio duplicates, only with SMART on (it compares SMART's vectors).
        if app.settings.smart_enabled {
            super::duplicates::card_view(app, room)
        } else {
            Space::new().height(0.0).into()
        },
        // The phone's Library > Playlists section.
        card(
            app,
            s::tab_playlists(),
            setting_row(
                app,
                s::relative_paths(),
                s::relative_paths_body(),
                switch(
                    look,
                    app.settings.relative_playlist_paths,
                    Message::M3u(crate::app::m3u::M3::RelativePaths(
                        !app.settings.relative_playlist_paths
                    ))
                )
            )
        ),
    ]
    .spacing(12)
    .into()
}

/// The hidden tracks, each with Restore, and Restore all under them (`HiddenTracksSettings`).
fn hidden_list<'a>(app: &'a App) -> El<'a> {
    let p = app.look.p;
    let rows = &app.x.hidden_rows;
    let mut list = column![].spacing(4);
    for r in rows.iter().take(app.x.hidden_shown) {
        let mut words = column![clip(r.title.clone(), BODY).color(p.on)].width(Length::Fill);
        if !r.artist.is_empty() {
            words = words.push(clip(r.artist.clone(), SECONDARY).color(p.dim));
        }
        list = list.push(
            row![
                words,
                kind_button(
                    app.look,
                    Kind::Text,
                    s::restore(),
                    None,
                    32.0,
                    Some(Message::X(X::RestoreTrack(r.id.clone())))
                )
            ]
            .spacing(12)
            .align_y(Alignment::Center),
        );
    }
    let more = rows.len().saturating_sub(app.x.hidden_shown);
    let mut tools = vec![kind_button(
        app.look,
        Kind::Tonal,
        s::restore_all(),
        Some(Icon::VisibilityOff),
        36.0,
        Some(Message::X(X::AskRestoreHidden)),
    )];
    if more > 0 {
        let words = format!("+ {}", crate::i18n::count(more as u64));
        let press = Some(Message::X(X::HiddenMore));
        tools.push(kind_button(app.look, Kind::Text, &words, None, 36.0, press));
    }
    column![list, chips_row(tools)].spacing(12).into()
}

fn privacy<'a>(app: &'a App) -> El<'a> {
    let p = app.look.p;
    let look = app.look;
    let plays = &app.x.plays;
    let searches = app.x.stores.recent_total;
    column![
        card(
            app,
            s::on_device(),
            para(s::on_device_body(), SECONDARY, p.dim)
        ),
        card(
            app,
            s::listening_history(),
            column![
                setting_row(
                    app,
                    s::listening_history(),
                    s::history_body(),
                    switch(
                        look,
                        app.settings.save_history,
                        Message::X(X::HistorySwitch(!app.settings.save_history))
                    )
                ),
                para(
                    if !plays.known {
                        "\u{2026}".to_string()
                    } else if plays.events == 0 {
                        s::history_empty().to_string()
                    } else {
                        s::listens(plays.listens)
                    },
                    SECONDARY,
                    p.dim
                ),
                setting_row(
                    app,
                    s::clear_history(),
                    s::clear_history_body(),
                    kind_button(
                        look,
                        Kind::Text,
                        s::clear(),
                        None,
                        36.0,
                        app.can_clear_history()
                            .then_some(Message::X(X::AskClearHistory))
                    )
                ),
            ]
            .spacing(10)
            .into()
        ),
        card(
            app,
            s::remember_searches(),
            column![
                setting_row(
                    app,
                    s::remember_searches(),
                    s::remember_searches_body(),
                    switch(
                        look,
                        app.settings.remember_searches,
                        Message::X(X::RememberSearches(!app.settings.remember_searches))
                    )
                ),
                setting_row(
                    app,
                    s::clear_searches(),
                    s::clear_searches_body(),
                    row![
                        label(crate::i18n::count(searches as u64), SECONDARY, p.dim),
                        kind_button(
                            look,
                            Kind::Text,
                            s::clear(),
                            None,
                            36.0,
                            (searches > 0).then_some(Message::X(X::AskClearSearches))
                        )
                    ]
                    .spacing(4)
                    .align_y(Alignment::Center)
                    .into()
                ),
            ]
            .spacing(10)
            .into()
        ),
    ]
    .spacing(12)
    .into()
}

fn about<'a>(app: &'a App) -> El<'a> {
    let p = app.look.p;
    card(
        app,
        s::set_about(),
        column![
            label(s::APP, Type::new(18.0, 24.0, SEMIBOLD), p.on),
            label(s::version_line(env!("CARGO_PKG_VERSION")), SECONDARY, p.dim),
            para(s::about_body(), BODY, p.on),
            para(s::about_licenses(), SECONDARY, p.dim),
            docs(app),
            chips_row(vec![kind_button(
                app.look,
                Kind::Tonal,
                s::log_show(),
                None,
                36.0,
                Some(Message::X(X::ShowLog)),
            )]),
            para(s::log_hint(), SECONDARY, p.dim),
            chips_row(vec![
                kind_button(
                    app.look,
                    Kind::Tonal,
                    s::source_code(),
                    None,
                    36.0,
                    Some(Message::X(X::OpenWeb(s::SOURCE_PAGE))),
                ),
                kind_button(
                    app.look,
                    Kind::Tonal,
                    s::report_problem(),
                    None,
                    36.0,
                    Some(Message::X(X::OpenWeb(s::ISSUES_PAGE))),
                ),
            ]),
            text(s::source()).size(13).color(p.dim),
        ]
        .spacing(10)
        .into(),
    )
}

/// About's licence files: each button opens its file in the system's app for it; one this copy
/// does not have is shown off, with a tooltip saying so.
fn docs<'a>(app: &'a App) -> El<'a> {
    use iced::widget::tooltip::Position;
    let look = app.look;
    let names = [
        s::doc_license(),
        s::doc_third_party(),
        s::doc_texts(),
        s::doc_rust(),
        s::doc_model(),
    ];
    let buttons = names
        .into_iter()
        .enumerate()
        .map(|(i, name)| {
            let path = app.x.docs[i].as_ref();
            let words = match path.and_then(|p| p.file_name()) {
                Some(file) => file.to_string_lossy().into_owned(),
                None => s::doc_missing().to_string(),
            };
            let b = kind_button(
                look,
                Kind::Tonal,
                name,
                None,
                36.0,
                path.map(|_| Message::X(X::OpenDoc(i))),
            );
            tip(b, words, look.p, Position::Bottom)
        })
        .collect();
    chips_row(buttons)
}

/// SMART, as the phone's Intelligence settings: Use SMART, the queue length, artist variety,
/// Learn from my habits, the exclusions, then the analysis.
fn smart<'a>(app: &'a App, room: f32) -> El<'a> {
    let p = app.look.p;
    let look = app.look;
    let on = app.settings.smart_enabled;
    let mut col = column![card(
        app,
        s::set_smart(),
        column![
            row![
                icon(Icon::Mark, 24.0, alpha(p.smart, 0.6), true),
                para(s::set_smart_body(), BODY, p.dim)
            ]
            .spacing(14)
            .align_y(Alignment::Center),
            setting_row(
                app,
                s::use_smart(),
                s::use_smart_body(),
                switch(look, on, Message::X(X::SmartEnabled(!on)))
            ),
        ]
        .spacing(12)
        .into(),
    ),]
    .spacing(12);
    if on {
        let length = app.settings.smart_queue_length;
        let variety = app.x.variety.unwrap_or(app.settings.artist_variety);
        let habits = app.settings.learn_from_habits;
        let novelty = app.settings.include_novelty_mixes;
        col = col.push(card(
            app,
            "",
            column![
                label(s::queue_length(), BODY, p.on),
                para(s::queue_length_body(), SECONDARY, p.dim),
                chips_row(
                    lj_player::smart::SMART_QUEUE_LENGTH_OPTIONS
                        .into_iter()
                        .map(|n| chip(
                            look,
                            &n.to_string(),
                            length == n,
                            Message::Act(crate::app::Act::SmartQueueLength(n))
                        ))
                        .collect()
                ),
                Space::new().height(4),
                label(s::artist_variety(), BODY, p.on),
                para(s::artist_variety_body(), SECONDARY, p.dim),
                chips_row(
                    s::artist_variety_levels()
                        .iter()
                        .enumerate()
                        .map(|(i, words)| chip(
                            look,
                            words,
                            variety == i as i32,
                            Message::X(X::ArtistVariety(i as i32))
                        ))
                        .collect()
                ),
                Space::new().height(4),
                setting_row(
                    app,
                    s::learn_habits(),
                    s::learn_habits_body(),
                    switch(look, habits, Message::X(X::LearnHabits(!habits)))
                ),
                setting_row(
                    app,
                    s::novelty_mixes(),
                    s::novelty_mixes_body(),
                    switch(
                        look,
                        novelty,
                        Message::X(X::Smart(crate::app::smart_page::Sp::NoveltyMixes(!novelty)))
                    )
                ),
            ]
            .spacing(10)
            .into(),
        ));
        col = col.push(exclusions(app));
        // Off, the library is not analysed (as on the phone, whose switch hides all below it).
        col = col.push(smart_status(app, room));
        col = col.push(analysis(app));
        col = col.push(smart_tools(app, room));
    }
    col.into()
}

/// The phone's Status rows (SettingsScreens.kt:2010-2040): the engine, the library and the sound
/// fingerprints the engine holds, from the SMART service's status as last read.
fn smart_status<'a>(app: &'a App, room: f32) -> El<'a> {
    use lj_app_analysis::State as A;
    let p = app.look.p;
    let st = &app.x.smart.status;
    // With no folder nothing is being read.
    let loading = !app.x.scanned_once && !app.library.folders().is_empty();
    let target = app.lib.core.len();
    let syncing = !st.loaded
        && matches!(
            app.x.analysis.state,
            A::Syncing | A::Loading | A::Running | A::Finishing
        );
    let engine = if loading {
        s::smart_library_loading().to_string()
    } else if syncing {
        s::analysis_syncing().to_string()
    } else if st.loaded {
        s::smart_ready().to_string()
    } else {
        s::smart_not_started().to_string()
    };
    let library = if loading {
        s::smart_library_loading().to_string()
    } else {
        s::tracks(target)
    };
    let fingerprints = if loading {
        s::smart_library_loading().to_string()
    } else if target == 0 {
        "\u{2014}".to_string()
    } else if !st.loaded {
        s::analysis_syncing().to_string()
    } else {
        s::analysis_progress(st.audio_rows.min(target), target, None)
    };
    // The state beside its name, or under it where the two are too long for one line.
    let stat = |name: &'static str, value: String| {
        if width_of(name, BODY) + 16.0 + width_of(&value, BODY) + 2.0 <= room {
            El::from(
                row![
                    container(para(name, BODY, p.on)).width(Length::Fill),
                    label(value, BODY, p.dim)
                ]
                .spacing(16)
                .align_y(Alignment::Center),
            )
        } else {
            column![para(name, BODY, p.on), para(value, BODY, p.dim)].into()
        }
    };
    card(
        app,
        s::smart_status(),
        column![
            stat(s::smart_engine(), engine),
            stat(s::smart_library(), library),
            stat(s::smart_fingerprints(), fingerprints),
        ]
        .spacing(10)
        .into(),
    )
}

/// A setting whose button says its title again, in a card with `room` inside: the button beside
/// the words, or under them where the title would not stay on one line.
fn tool<'a>(
    app: &'a App,
    room: f32,
    (title, sub): (&'static str, &'static str),
    kind: Kind,
    which: Option<Icon>,
    press: Option<Message>,
) -> El<'a> {
    let button = kind_button(app.look, kind, title, which, 36.0, press);
    let button_w = kind_button_width(kind, title, which.is_some());
    if width_of(title, BODY) + 16.0 + button_w <= room {
        return setting_row(app, title, sub, button);
    }
    container(column![setting_words(app, title, sub), button].spacing(8))
        .padding(Padding::from([4.0, 0.0]))
        .into()
}

/// "Rebuild SMART analysis" (SettingsScreens.kt:2217-2227) and, in debug builds as on the phone,
/// "Export SMART log (test)" (SettingsScreens.kt:2167-2181).
fn smart_tools<'a>(app: &'a App, room: f32) -> El<'a> {
    let page = &app.x.smart;
    let running = crate::app::smart_page::rebuild_blocked(&app.x.analysis.state);
    let sub = if running {
        s::smart_pause_to_rebuild()
    } else {
        s::smart_rebuild_body()
    };
    let rebuild = Message::X(X::Smart(crate::app::smart_page::Sp::AskRebuild));
    let mut col = column![tool(
        app,
        room,
        (s::smart_rebuild(), sub),
        Kind::Tonal,
        None,
        (!running && !page.rebuilding).then_some(rebuild)
    )]
    .spacing(10);
    if crate::app::smart_page::LOG_EXPORT_SHOWN {
        let export = Message::X(X::Smart(crate::app::smart_page::Sp::Export));
        col = col.push(tool(
            app,
            room,
            (s::smart_log_export(), s::smart_log_export_body()),
            Kind::Text,
            Some(Icon::FileOpen),
            (!page.exporting).then_some(export),
        ));
    }
    card(app, "", col.into())
}

/// "Recommendation exclusions": each excluded track and artist with a way back, and Clear all.
fn exclusions<'a>(app: &'a App) -> El<'a> {
    let p = app.look.p;
    let look = app.look;
    let ex = &app.x.stores.exclusions;
    let mut list = column![].spacing(4);
    let back = |words: String, kind: Icon, tip_words: &'static str, m: Message| {
        row![
            icon(kind, 20.0, p.dim, false),
            clip(words, BODY).color(p.on),
            icon_button(
                Icon::Close,
                32.0,
                18.0,
                p.dim,
                None,
                true,
                Some(m),
                tip_words,
                p
            )
        ]
        .spacing(12)
        .align_y(Alignment::Center)
    };
    let of = Some((app.x.stores.exclusions_revision, app.lib.build));
    let mut rows = app.x.exclusion_rows.borrow_mut();
    if rows.0 != of {
        let ids: std::collections::BTreeSet<String> = (ex.track_ids.iter())
            .map(|id| id.as_str().to_string())
            .collect();
        *rows = (of, hidden_rows(&app.x.scanned, &ids));
    }
    for t in &rows.1 {
        let words = match t.artist.is_empty() {
            true => t.title.clone(),
            false => crate::i18n::join(&[&t.title, &t.artist], " \u{2014} "),
        };
        list = list.push(back(
            words,
            Icon::Block,
            s::include_track(),
            Message::X(X::IncludeTrackId(t.id.clone())),
        ));
    }
    // By the alphabet, as the songs above.
    let mut artists: Vec<&String> = ex.artists.iter().collect();
    artists.sort_by_cached_key(|a| lj_library::song_sorting::sort_key(Some(a.as_str())));
    for artist in artists {
        list = list.push(back(
            artist.clone(),
            Icon::PersonOff,
            s::include_artist(),
            Message::X(X::IncludeArtist(artist.clone())),
        ));
    }
    let empty = ex.track_ids.is_empty() && ex.artists.is_empty();
    card(
        app,
        s::exclusions(),
        column![
            para(s::exclusions_body(), SECONDARY, p.dim),
            if empty {
                El::from(para(s::exclusions_empty(), BODY, p.dim))
            } else {
                list.into()
            },
            kind_button(
                look,
                Kind::Text,
                s::exclusions_clear(),
                None,
                36.0,
                (!empty).then_some(Message::X(X::AskClearExclusions))
            ),
        ]
        .spacing(12)
        .into(),
    )
}

/// What the analysis is doing: a line (and a bar), a second line when there is more to say,
/// Pause or Continue, and the tracks it could not analyse.
fn analysis<'a>(app: &'a App) -> El<'a> {
    use lj_app_analysis::State as A;
    let p = app.look.p;
    let look = app.look;
    let st = &app.x.analysis;
    let (done, total) = (st.done, st.total);
    let (line, sub): (String, Option<String>) = match &st.state {
        A::NoModels => (s::analysis_no_models().to_string(), None),
        A::WaitingForLibrary if app.library.folders().is_empty() => {
            (s::analysis_no_tracks().to_string(), None)
        }
        A::WaitingForLibrary => (s::analysis_waiting_library().to_string(), None),
        A::Syncing => (s::analysis_syncing().to_string(), None),
        A::Loading => (
            s::analysis_progress(done, total, None),
            Some(s::analysis_starting().to_string()),
        ),
        A::Running => (s::analysis_progress(done, total, st.eta_minutes), None),
        A::Finishing => (s::analysis_progress(done, total, None), None),
        A::Paused => (s::analysis_paused(done, total), None),
        A::WaitingBattery => (
            s::analysis_progress(done, total, None),
            Some(s::analysis_waiting_battery().to_string()),
        ),
        A::Done if total == 0 => (s::analysis_no_tracks().to_string(), None),
        A::Done => (s::analysis_done(done, total), None),
        A::Stopped(why) => (
            s::analysis_stopped().to_string(),
            Some(s::analysis_stop_reason(*why).to_string()),
        ),
        // Not shown: the card goes with the switch.
        A::Off => (s::use_smart_body().to_string(), None),
    };
    let sub = sub.or_else(|| st.slower.map(|why| s::analysis_slower(why).to_string()));
    let control = match st.state {
        A::Syncing | A::Loading | A::Running | A::Finishing | A::WaitingBattery => Some((
            s::analysis_pause(),
            Some(Icon::Pause),
            Message::X(X::AnalysisPause(true)),
        )),
        A::Paused => Some((
            s::analysis_continue(),
            Some(Icon::PlayArrow),
            Message::X(X::AnalysisPause(false)),
        )),
        A::Stopped(why) if why.can_retry() => {
            Some((s::retry(), None, Message::X(X::AnalysisAgain)))
        }
        _ => None,
    };
    let mut words = column![para(line, BODY, p.on)].spacing(4);
    if let Some(sub) = sub {
        words = words.push(para(sub, SECONDARY, p.dim));
    }
    let mut head = row![words.width(Length::Fill)]
        .spacing(16)
        .align_y(Alignment::Center);
    if let Some((t, ic, m)) = control {
        head = head.push(kind_button(look, Kind::Tonal, t, ic, 36.0, Some(m)));
    }
    let mut col = column![head].spacing(12);
    let shows_bar = total > 0
        && !matches!(
            st.state,
            A::NoModels | A::WaitingForLibrary | A::Stopped(_) | A::Off
        );
    if shows_bar {
        col = col.push(bar(app, done as f32 / total as f32));
    }
    if !st.failures.is_empty() {
        col = col.push(setting_row(
            app,
            &s::analysis_failed(st.failures.len()),
            "",
            kind_button(
                look,
                Kind::Text,
                s::analysis_show(),
                None,
                36.0,
                Some(Message::X(X::AnalysisFailures)),
            ),
        ));
    }
    card(app, s::analysis(), col.into())
}

/// A bar 6 high, `share` 0..1 filled (as the Statistics page's).
pub(super) fn bar<'a>(app: &'a App, share: f32) -> El<'a> {
    let p = app.look.p;
    let fill = (share.clamp(0.0, 1.0) * 1000.0).round() as u16;
    let rest = 1000 - fill;
    let mut r = row![].height(Length::Fixed(6.0));
    if fill > 0 {
        r = r.push(
            container(Space::new())
                .width(Length::FillPortion(fill))
                .height(Length::Fill)
                .style(styles::rounded(p.primary, 3.0)),
        );
    }
    if rest > 0 {
        r = r.push(Space::new().width(Length::FillPortion(rest)));
    }
    container(r)
        .width(Length::Fill)
        .style(styles::rounded(alpha(p.on, 0.08), 3.0))
        .into()
}

/// The open section, in a column `width` wide whose cards have `room` inside.
fn section<'a>(app: &'a App, width: f32, room: f32) -> El<'a> {
    match app.x.section {
        Section::Appearance => appearance(app),
        Section::Pages => super::page_order::section(app),
        Section::Sound => sound(app, width, room),
        Section::Library => library(app, room),
        Section::Smart => smart(app, room),
        Section::Privacy => privacy(app),
        Section::Backup => super::backup::section(app),
        Section::About => about(app),
    }
}

fn scroll<'a>(app: &'a App, inner: El<'a>) -> El<'a> {
    bar_at_end(
        scrollable(container(inner).padding(Padding {
            top: 0.0,
            right: 16.0,
            bottom: 24.0,
            left: 16.0,
        }))
        .id(crate::app::MAIN_LIST)
        .on_scroll(Message::Scrolled)
        .style(styles::scrollbar(app.look.p))
        .height(Length::Fill),
    )
}

/// The sections and the open one have no room beside each other: one of them is shown.
fn is_narrow(f: &Frame) -> bool {
    f.mode == Mode::Narrow || f.list_width(false) < NAV + 360.0
}

/// Whether the open section is on screen, not the list of sections in its place.
pub fn section_shown(app: &App) -> bool {
    app.x.section_open || !is_narrow(&app.frame())
}

pub fn view<'a>(app: &'a App, f: &Frame) -> El<'a> {
    let p = app.look.p;
    let narrow = is_narrow(f);
    let name = meta(app.x.section).0;
    if narrow {
        if !app.x.section_open {
            let head = super::pages::header(app, Head::new(s::tab_settings()));
            return main_area(app, head, scroll(app, nav(app, Length::Fill, false)), false);
        }
        let mut h = Head::new(name);
        h.back = false;
        let head = container(
            row![
                icon_button(
                    Icon::ArrowBack,
                    36.0,
                    20.0,
                    p.on,
                    None,
                    true,
                    Some(Message::X(X::SectionBack)),
                    s::back(),
                    p
                ),
                clip(name, crate::theme::PAGE_TITLE).color(p.on)
            ]
            .spacing(14)
            .align_y(Alignment::Center),
        )
        .padding(Padding {
            top: 0.0,
            right: 20.0,
            bottom: 0.0,
            left: 12.0,
        })
        .height(Length::Fixed(crate::theme::size::HEADER))
        .center_y(Length::Fixed(crate::theme::size::HEADER));
        let _ = h;
        let width = f.list_width(false) - 32.0;
        let room = f.page_width() - 32.0 - 36.0;
        let body = section(app, width, room);
        return main_area(app, head.into(), scroll(app, body), false);
    }
    let head = super::pages::header(app, Head::new(s::tab_settings()));
    let width = (f.list_width(false) - NAV - 48.0).min(720.0);
    // The list and its line, the page's padding, the card's.
    let room = (f.page_width() - NAV - 9.0 - 32.0).min(720.0) - 36.0;
    let right = column![
        label(name, Type::new(22.0, 28.0, SEMIBOLD), p.on),
        container(section(app, width, room)).max_width(720)
    ]
    .spacing(14);
    let body = row![
        container(bar_at_end(
            scrollable(nav(app, Length::Fixed(NAV), true)).style(styles::scrollbar(p))
        ))
        .height(Length::Fill),
        container(Space::new())
            .width(Length::Fixed(1.0))
            .height(Length::Fill)
            .style(styles::line(p.line)),
        container(scroll(app, right.into())).padding(Padding {
            top: 0.0,
            right: 0.0,
            bottom: 0.0,
            left: 8.0
        }),
    ];
    main_area(app, head, body.into(), false)
}
