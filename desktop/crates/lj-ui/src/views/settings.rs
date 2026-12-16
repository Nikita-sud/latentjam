// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Settings: the sections on the left (300 px), the open one on the right; in a narrow window
//! the list first, a section opening with a back arrow. Only what works on the desktop is here.

use std::cell::RefCell;

use iced::widget::{
    button, column, container, image, row, scrollable, slider, text, vertical_slider, Space,
};
use iced::{Alignment, Background, Color, Length, Padding};

use super::pages::{card, main_area, setting_row, Head};
use super::El;
use crate::app::extra::{Section, X};
use crate::app::{App, Message};
use crate::settings::ThemePref;
use crate::strings as s;
use crate::theme::styles::{self, Kind};
use crate::theme::{alpha, Shape, Type, BODY, CAPTION, MEDIUM, SECONDARY, SEMIBOLD};
use crate::ui::components::{chip, icon_button, kind_button, label, para, switch, tip};
use crate::ui::icons::{icon, Icon};
use crate::ui::layout::{Frame, Mode};
use crate::ui::widgets::clip::clip;

const NAV: f32 = 300.0;

fn meta(sec: Section) -> (&'static str, &'static str, Icon) {
    match sec {
        Section::Appearance => (s::APPEARANCE, s::SET_APPEARANCE_SUB, Icon::Settings),
        Section::Sound => (s::SET_SOUND, s::SET_SOUND_SUB, Icon::VolumeUp),
        Section::Library => (s::LIBRARY, s::SET_LIBRARY_SUB, Icon::Folder),
        Section::Smart => (s::SET_SMART, s::SET_SMART_SUB, Icon::Mark),
        Section::Privacy => (s::SET_PRIVACY, s::SET_PRIVACY_SUB, Icon::VisibilityOff),
        Section::About => (s::SET_ABOUT, s::SET_ABOUT_SUB, Icon::Info),
    }
}

fn group_of(sec: Section) -> &'static str {
    match sec {
        Section::Appearance | Section::Sound => s::SET_PREFERENCES,
        Section::Library | Section::Smart => s::SET_MUSIC,
        Section::Privacy | Section::About => s::SET_DATA,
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
                clip(sub, SECONDARY).color(p.dim)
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

fn chips_row<'a>(items: Vec<El<'a>>) -> El<'a> {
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
        label(s::THEME, SECONDARY, p.on),
        chips_row(vec![
            chip(
                look,
                s::THEME_SYSTEM,
                theme == ThemePref::System,
                Message::SetTheme(ThemePref::System)
            ),
            chip(
                look,
                s::THEME_LIGHT,
                theme == ThemePref::Light,
                Message::SetTheme(ThemePref::Light)
            ),
            chip(
                look,
                s::THEME_DARK,
                theme == ThemePref::Dark,
                Message::SetTheme(ThemePref::Dark)
            ),
        ])
    ]
    .spacing(10);
    if theme == ThemePref::System && app.system_dark.is_none() {
        theme_col = theme_col.push(para(s::THEME_SYSTEM_UNKNOWN, SECONDARY, p.dim));
    }
    column![
        card(app, s::APPEARANCE, theme_col.into()),
        card(
            app,
            s::SHAPE,
            column![
                chips_row(vec![
                    chip(
                        look,
                        s::SHAPE_ROUND,
                        shape == Shape::Round,
                        Message::SetShape(Shape::Round)
                    ),
                    chip(
                        look,
                        s::SHAPE_SOFT,
                        shape == Shape::Soft,
                        Message::SetShape(Shape::Soft)
                    ),
                    chip(
                        look,
                        s::SHAPE_SHARP,
                        shape == Shape::Sharp,
                        Message::SetShape(Shape::Sharp)
                    ),
                ]),
                para(s::SHAPE_NOTE, SECONDARY, p.dim)
            ]
            .spacing(10)
            .into()
        ),
        card(
            app,
            "",
            setting_row(
                app,
                s::REMAINING_TIME,
                "",
                switch(look, app.settings.time_remaining, Message::ToggleRemaining)
            )
        ),
    ]
    .spacing(12)
    .into()
}

thread_local! {
    static CURVE: RefCell<Option<(CurveKey, image::Handle, f32)>> = const { RefCell::new(None) };
}

type CurveKey = ([i32; 10], i32, bool, u32, u32, [u8; 4]);

/// The equalizer's frequency response drawn into a picture (iced here has no canvas), and the
/// level reserve in dB. Drawn again only when the curve or its size changes.
fn curve(eq: &lj_dsp::EqSettings, w: u32, h: u32, ink: Color, line: Color) -> (image::Handle, f32) {
    let rgba = |c: Color| {
        [
            (c.r * 255.0) as u8,
            (c.g * 255.0) as u8,
            (c.b * 255.0) as u8,
            (c.a * 255.0) as u8,
        ]
    };
    let key: CurveKey = (eq.levels, eq.bass, eq.enabled, w, h, rgba(ink));
    if let Some(hit) = CURVE.with(|c| {
        c.borrow()
            .as_ref()
            .filter(|(k, _, _)| *k == key)
            .map(|(_, img, hr)| (img.clone(), *hr))
    }) {
        return hit;
    }
    const N: usize = 96;
    let freqs: Vec<f32> = (0..N)
        .map(|i| 20.0 * (1000.0f32).powf(i as f32 / (N - 1) as f32))
        .collect();
    let mut db = vec![0.0f32; N];
    let headroom =
        lj_dsp::frequency_response(48_000, eq.enabled, &eq.levels, eq.bass, &freqs, &mut db);
    let mut pix = tiny_skia::Pixmap::new(w.max(1), h.max(1)).expect("size");
    let y = |d: f32| h as f32 / 2.0 - d.clamp(-15.0, 15.0) / 15.0 * (h as f32 / 2.0 - 6.0);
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
        let x = i as f32 / (N - 1) as f32 * (w as f32 - 4.0) + 2.0;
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
    CURVE.with(|c| *c.borrow_mut() = Some((key, img.clone(), headroom)));
    (img, headroom)
}

fn band_label(hz: i32) -> String {
    if hz >= 1000 {
        format!("{}k", hz / 1000)
    } else {
        hz.to_string()
    }
}

fn gain_words(mb: i32) -> String {
    let db = mb as f32 / 100.0;
    if db == 0.0 {
        "0".into()
    } else if db > 0.0 {
        format!("+{}", trim(db))
    } else {
        format!("\u{2212}{}", trim(-db))
    }
}

fn trim(v: f32) -> String {
    let s = format!("{v:.1}");
    s.strip_suffix(".0").map(str::to_string).unwrap_or(s)
}

fn sound<'a>(app: &'a App, width: f32) -> El<'a> {
    let p = app.look.p;
    let look = app.look;
    let eq = app.ps.equalizer;
    let presets = lj_playback::software_equalizer::SoftwareEqualizerSettings::PRESETS;
    let current = presets.iter().position(|l| *l == eq.levels && eq.enabled);
    let mut chips = Vec::new();
    for (i, name) in s::PRESET_NAMES.iter().enumerate() {
        chips.push(chip(
            look,
            name,
            current == Some(i),
            Message::X(X::EqPreset(i)),
        ));
    }
    let curve_w = (width - 36.0).clamp(200.0, 620.0);
    let scale = crate::ui::icons::scale().max(1.0);
    let (img, headroom) = curve(
        &eq,
        (curve_w * scale) as u32,
        (90.0 * scale) as u32,
        if eq.enabled { p.on } else { p.dim },
        p.line,
    );
    let eq_head = container(
        column![
            setting_row(
                app,
                s::EQUALIZER,
                "",
                switch(look, eq.enabled, Message::X(X::EqEnabled(!eq.enabled)))
            ),
            para(s::EQ_NOTE, SECONDARY, p.dim)
        ]
        .spacing(4),
    )
    .padding(18)
    .width(Length::Fill)
    .style(styles::rounded(p.chip, app.look.r(16.0)));
    let handle = move |on: bool| {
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
    };
    let mut bands = row![].spacing(4).align_y(Alignment::Center);
    for (i, hz) in lj_dsp::equalizer::BAND_FREQUENCIES.iter().enumerate() {
        let v = eq.levels[i];
        bands = bands.push(
            column![
                label(gain_words(v), CAPTION, p.dim),
                vertical_slider(-1500.0..=1500.0, v as f32, move |x: f32| {
                    Message::X(X::EqBand(i, ((x / 50.0).round() * 50.0) as i32))
                })
                .step(50.0_f32)
                .height(Length::Fixed(150.0))
                .width(24.0)
                .style(handle(eq.enabled)),
                label(band_label(*hz), CAPTION, p.dim),
            ]
            .spacing(6)
            .align_x(Alignment::Center)
            .width(Length::Fill),
        );
    }
    let bass = column![
        row![
            label(s::BASS, BODY, p.on),
            Space::new().width(Length::Fill),
            label(format!("{}%", eq.bass / 10), SECONDARY, p.dim)
        ],
        slider(0.0..=1000.0, eq.bass as f32, |x: f32| {
            Message::X(X::EqBass(((x / 10.0).round() * 10.0) as i32))
        })
        .step(10.0_f32)
        .style(handle(eq.enabled))
    ]
    .spacing(6);
    let presets_card = card(
        app,
        s::PRESETS,
        column![
            chips_row(chips),
            row![
                label(s::FREQ_RESPONSE, BODY, p.on),
                Space::new().width(Length::Fill),
                label(s::level_reserve(-headroom), SECONDARY, p.dim)
            ],
            image(img)
                .width(Length::Fixed(curve_w))
                .height(Length::Fixed(90.0)),
            bands,
            para(s::FREQ_NOTE, CAPTION, p.dim),
            bass,
        ]
        .spacing(12)
        .into(),
    );
    let pre = eq.preamp;
    let level = card(
        app,
        s::OUTPUT_LEVEL,
        column![
            row![
                para(s::OUTPUT_LEVEL_NOTE, SECONDARY, p.dim).width(Length::Fill),
                label(s::db_words(pre as f32 / 100.0), BODY.weight(SEMIBOLD), p.on)
            ]
            .spacing(12),
            row![
                kind_button(
                    look,
                    Kind::Tonal,
                    "\u{2212}0.5",
                    None,
                    32.0,
                    (pre > -3000).then_some(Message::X(X::Preamp(pre - 50)))
                ),
                slider(-3000.0..=0.0, pre as f32, |x: f32| Message::X(X::Preamp(
                    x as i32
                )))
                .step(50.0_f32)
                .style(handle(true)),
                kind_button(
                    look,
                    Kind::Tonal,
                    "+0.5",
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
    );
    let xf = app.ps.crossfade_seconds;
    let transitions = card(
        app,
        s::TRANSITIONS,
        column![
            row![
                para(s::TRANSITIONS_NOTE, SECONDARY, p.dim).width(Length::Fill),
                label(
                    if xf == 0 {
                        s::TRANSITIONS_OFF.to_string()
                    } else {
                        s::seconds(xf)
                    },
                    BODY.weight(SEMIBOLD),
                    p.on
                )
            ]
            .spacing(12),
            slider(0.0..=12.0, xf as f32, |x: f32| {
                Message::X(X::Crossfade(x.round() as i32))
            })
            .step(1.0_f32)
            .style(handle(true)),
            para(s::GAPLESS_NOTE, CAPTION, p.dim),
        ]
        .spacing(12)
        .into(),
    );
    column![eq_head, presets_card, level, transitions]
        .spacing(12)
        .into()
}

fn library<'a>(app: &'a App) -> El<'a> {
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
                    s::REMOVE_FOLDER,
                    p
                )
            ]
            .spacing(12)
            .align_y(Alignment::Center),
        );
    }
    let scan_words = match &app.scanning {
        Some(pr) => s::scan_progress(pr.done, pr.found),
        None => s::tracks(app.lib.songs.len()),
    };
    let hidden = app.x.stores.hidden_set.len();
    column![
        card(
            app,
            s::FOLDERS_IN_LIBRARY,
            column![
                folders,
                label(scan_words, SECONDARY, p.dim),
                row![
                    kind_button(
                        look,
                        Kind::Tonal,
                        s::ADD_FOLDER,
                        Some(Icon::CreateNewFolder),
                        36.0,
                        Some(Message::AddFolder)
                    ),
                    kind_button(
                        look,
                        Kind::Text,
                        if app.scanning.is_some() {
                            s::REFRESHING
                        } else {
                            s::REFRESH
                        },
                        None,
                        36.0,
                        (app.scanning.is_none() && !app.library.folders().is_empty())
                            .then_some(Message::Refresh)
                    ),
                ]
                .spacing(8),
                para(s::FOLDER_REMOVE_NOTE, CAPTION, p.dim),
            ]
            .spacing(12)
            .into()
        ),
        card(
            app,
            s::HIDDEN_TRACKS,
            column![
                para(s::HIDDEN_TRACKS_BODY, SECONDARY, p.dim),
                label(
                    if hidden == 0 {
                        s::HIDDEN_TRACKS_EMPTY.to_string()
                    } else {
                        s::hidden_count(hidden)
                    },
                    BODY,
                    p.on
                ),
                kind_button(
                    look,
                    Kind::Tonal,
                    s::RESTORE_HIDDEN,
                    Some(Icon::VisibilityOff),
                    36.0,
                    (hidden > 0).then_some(Message::X(X::RestoreHidden))
                ),
            ]
            .spacing(12)
            .into()
        ),
    ]
    .spacing(12)
    .into()
}

fn privacy<'a>(app: &'a App) -> El<'a> {
    let p = app.look.p;
    let look = app.look;
    let n = app.x.plays.events;
    column![
        card(
            app,
            s::ON_DEVICE,
            para(s::ON_DEVICE_BODY, SECONDARY, p.dim).into()
        ),
        card(
            app,
            s::LISTENING_HISTORY,
            column![
                setting_row(
                    app,
                    s::LISTENING_HISTORY,
                    s::HISTORY_BODY,
                    switch(
                        look,
                        app.settings.save_history,
                        Message::X(X::HistorySwitch(!app.settings.save_history))
                    )
                ),
                label(
                    if n == 0 {
                        s::HISTORY_EMPTY.to_string()
                    } else {
                        s::listens(n)
                    },
                    SECONDARY,
                    p.dim
                ),
                setting_row(
                    app,
                    s::CLEAR_HISTORY,
                    s::CLEAR_HISTORY_BODY,
                    kind_button(
                        look,
                        Kind::Text,
                        s::CLEAR,
                        None,
                        36.0,
                        (n > 0).then_some(Message::X(X::AskClearHistory))
                    )
                ),
            ]
            .spacing(10)
            .into()
        ),
        card(
            app,
            s::REMEMBER_SEARCHES,
            setting_row(
                app,
                s::REMEMBER_SEARCHES,
                s::REMEMBER_SEARCHES_BODY,
                switch(
                    look,
                    app.settings.remember_searches,
                    Message::X(X::RememberSearches(!app.settings.remember_searches))
                )
            )
        ),
    ]
    .spacing(12)
    .into()
}

fn about<'a>(app: &'a App) -> El<'a> {
    let p = app.look.p;
    card(
        app,
        s::SET_ABOUT,
        column![
            label(s::APP, Type::new(18.0, 24.0, SEMIBOLD), p.on),
            label(s::version_line(env!("CARGO_PKG_VERSION")), SECONDARY, p.dim),
            para(s::ABOUT_BODY, BODY, p.on),
            para(s::ABOUT_LICENSES, SECONDARY, p.dim),
            docs(app),
            text(s::SOURCE).size(13).color(p.dim),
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
        s::DOC_LICENSE,
        s::DOC_THIRD_PARTY,
        s::DOC_TEXTS,
        s::DOC_RUST,
        s::DOC_MODEL,
    ];
    let buttons = names
        .into_iter()
        .enumerate()
        .map(|(i, name)| {
            let path = app.x.docs[i].as_ref();
            let words = match path.and_then(|p| p.file_name()) {
                Some(file) => file.to_string_lossy().into_owned(),
                None => s::DOC_MISSING.to_string(),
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
fn smart<'a>(app: &'a App) -> El<'a> {
    let p = app.look.p;
    let look = app.look;
    let on = app.settings.smart_enabled;
    let mut col = column![card(
        app,
        s::SET_SMART,
        column![
            row![
                icon(Icon::Mark, 24.0, alpha(p.smart, 0.6), true),
                para(s::SET_SMART_BODY, BODY, p.dim)
            ]
            .spacing(14)
            .align_y(Alignment::Center),
            setting_row(
                app,
                s::USE_SMART,
                s::USE_SMART_BODY,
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
        col = col.push(card(
            app,
            "",
            column![
                label(s::QUEUE_LENGTH, BODY, p.on),
                para(s::QUEUE_LENGTH_BODY, SECONDARY, p.dim),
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
                label(s::ARTIST_VARIETY, BODY, p.on),
                para(s::ARTIST_VARIETY_BODY, SECONDARY, p.dim),
                chips_row(
                    s::ARTIST_VARIETY_LEVELS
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
                    s::LEARN_HABITS,
                    s::LEARN_HABITS_BODY,
                    switch(look, habits, Message::X(X::LearnHabits(!habits)))
                ),
            ]
            .spacing(10)
            .into(),
        ));
        col = col.push(exclusions(app));
        // Off, the library is not analysed (as on the phone, whose switch hides all below it).
        col = col.push(analysis(app));
    }
    col.into()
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
    for id in ex.track_ids.iter() {
        let words = app
            .lib
            .by_id
            .get(id.as_str())
            .and_then(|&i| app.lib.core.get(i))
            .map_or_else(
                || id.as_str().to_string(),
                |t| match t.artists.is_empty() {
                    true => t.title.clone(),
                    false => format!("{} \u{2014} {}", t.title, t.artists.join(", ")),
                },
            );
        list = list.push(back(
            words,
            Icon::Block,
            s::INCLUDE_TRACK,
            Message::X(X::IncludeTrackId(id.as_str().to_string())),
        ));
    }
    for artist in ex.artists.iter() {
        list = list.push(back(
            artist.clone(),
            Icon::PersonOff,
            s::INCLUDE_ARTIST,
            Message::X(X::IncludeArtist(artist.clone())),
        ));
    }
    let empty = ex.track_ids.is_empty() && ex.artists.is_empty();
    card(
        app,
        s::EXCLUSIONS,
        column![
            para(s::EXCLUSIONS_BODY, SECONDARY, p.dim),
            if empty {
                El::from(label(s::EXCLUSIONS_EMPTY, BODY, p.dim))
            } else {
                list.into()
            },
            kind_button(
                look,
                Kind::Text,
                s::EXCLUSIONS_CLEAR,
                None,
                36.0,
                (!empty).then_some(Message::X(X::ClearExclusions))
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
        A::NoModels => (s::ANALYSIS_NO_MODELS.to_string(), None),
        A::WaitingForLibrary => (s::ANALYSIS_WAITING_LIBRARY.to_string(), None),
        A::Syncing => (s::ANALYSIS_SYNCING.to_string(), None),
        A::Loading => (
            s::analysis_progress(done, total, None),
            Some(s::ANALYSIS_STARTING.to_string()),
        ),
        A::Running => (s::analysis_progress(done, total, st.eta_minutes), None),
        A::Finishing => (s::analysis_progress(done, total, None), None),
        A::Paused => (s::analysis_paused(done, total), None),
        A::WaitingBattery => (
            s::analysis_progress(done, total, None),
            Some(s::ANALYSIS_WAITING_BATTERY.to_string()),
        ),
        A::Done if total == 0 => (s::ANALYSIS_NO_TRACKS.to_string(), None),
        A::Done => (s::analysis_done(done, total), None),
        A::Stopped(why) => (s::ANALYSIS_STOPPED.to_string(), Some(why.clone())),
        // Not shown: the card goes with the switch.
        A::Off => (s::USE_SMART_BODY.to_string(), None),
    };
    let sub = sub.or_else(|| st.slower.map(|why| s::analysis_slower(why).to_string()));
    let control = match st.state {
        A::Syncing | A::Loading | A::Running | A::Finishing | A::WaitingBattery => Some((
            s::ANALYSIS_PAUSE,
            Icon::Pause,
            Message::X(X::AnalysisPause(true)),
        )),
        A::Paused => Some((
            s::ANALYSIS_CONTINUE,
            Icon::PlayArrow,
            Message::X(X::AnalysisPause(false)),
        )),
        _ => None,
    };
    let mut words = column![label(line, BODY, p.on)].spacing(4);
    if let Some(sub) = sub {
        words = words.push(para(sub, SECONDARY, p.dim));
    }
    let mut head = row![words.width(Length::Fill)]
        .spacing(16)
        .align_y(Alignment::Center);
    if let Some((t, ic, m)) = control {
        head = head.push(kind_button(look, Kind::Tonal, t, Some(ic), 36.0, Some(m)));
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
                s::ANALYSIS_SHOW,
                None,
                36.0,
                Some(Message::X(X::AnalysisFailures)),
            ),
        ));
    }
    card(app, s::ANALYSIS, col.into())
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

fn section<'a>(app: &'a App, width: f32) -> El<'a> {
    match app.x.section {
        Section::Appearance => appearance(app),
        Section::Sound => sound(app, width),
        Section::Library => library(app),
        Section::Smart => smart(app),
        Section::Privacy => privacy(app),
        Section::About => about(app),
    }
}

fn scroll<'a>(app: &'a App, inner: El<'a>) -> El<'a> {
    scrollable(container(inner).padding(Padding {
        top: 0.0,
        right: 16.0,
        bottom: 24.0,
        left: 16.0,
    }))
    .id(crate::app::MAIN_LIST)
    .on_scroll(Message::Scrolled)
    .style(styles::scrollbar(app.look.p))
    .height(Length::Fill)
    .into()
}

pub fn view<'a>(app: &'a App, f: &Frame) -> El<'a> {
    let p = app.look.p;
    let narrow = f.mode == Mode::Narrow || f.list_width(false) < NAV + 360.0;
    let name = meta(app.x.section).0;
    if narrow {
        if !app.x.section_open {
            let head = super::pages::header(app, Head::new(s::TAB_SETTINGS));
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
                    s::BACK,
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
        return main_area(app, head.into(), scroll(app, section(app, width)), false);
    }
    let head = super::pages::header(app, Head::new(s::TAB_SETTINGS));
    let width = (f.list_width(false) - NAV - 48.0).min(720.0);
    let right = column![
        label(name, Type::new(22.0, 28.0, SEMIBOLD), p.on),
        container(section(app, width)).max_width(720)
    ]
    .spacing(14);
    let body = row![
        container(scrollable(nav(app, Length::Fixed(NAV), true)).style(styles::scrollbar(p)))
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
