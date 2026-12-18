// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Statistics: "You lately" and "Your numbers" on the left, when, what and how on the right; one
//! column in a narrow window.

use iced::widget::{column, container, row, scrollable, Space};
use iced::{Alignment, Length, Padding};

use super::pages::{main_area, Head};
use super::El;
use crate::app::extra::X;
use crate::app::stats::{day_parts, Period, StatsData};
use crate::app::{App, Message};
use crate::strings as s;
use crate::theme::styles;
use crate::theme::{alpha, Type, BODY, CAPTION, MEDIUM, SECONDARY, SEMIBOLD};
use crate::ui::components::{chip, kind_button, label, para};
use crate::ui::icons::{icon, Icon};
use crate::ui::layout::{Frame, Mode};
use crate::ui::widgets::clip::clip;

fn h2<'a>(app: &'a App, t: &str) -> El<'a> {
    container(label(
        t.to_string(),
        Type::new(18.0, 24.0, SEMIBOLD),
        app.look.p.on,
    ))
    .padding(Padding {
        top: 8.0,
        right: 0.0,
        bottom: 0.0,
        left: 4.0,
    })
    .into()
}

fn card<'a>(app: &'a App, title: &str, inner: El<'a>) -> El<'a> {
    let p = app.look.p;
    let mut col = column![].spacing(12);
    if !title.is_empty() {
        col = col.push(label(
            title.to_string(),
            Type::new(16.0, 22.0, MEDIUM),
            p.on,
        ));
    }
    container(col.push(inner))
        .padding(18)
        .width(Length::Fill)
        .style(styles::rounded(p.cont, app.look.r(16.0)))
        .into()
}

fn note<'a>(app: &'a App, t: &str) -> El<'a> {
    para(t.to_string(), SECONDARY, app.look.p.dim).into()
}

/// A bar 6 high, `share` 0..1 filled.
fn meter_bar<'a>(app: &'a App, share: f32, color: iced::Color) -> El<'a> {
    let p = app.look.p;
    let share = share.clamp(0.0, 1.0);
    let fill = (share * 1000.0).round() as u16;
    let rest = 1000 - fill;
    let mut r = row![].height(Length::Fixed(6.0));
    if fill > 0 {
        r = r.push(
            container(Space::new())
                .width(Length::FillPortion(fill))
                .height(Length::Fill)
                .style(styles::rounded(color, 3.0)),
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

fn meter<'a>(app: &'a App, words: &str, share: f32, color: iced::Color) -> El<'a> {
    let p = app.look.p;
    column![
        row![
            label(words.to_string(), BODY, p.on),
            Space::new().width(Length::Fill),
            label(
                crate::i18n::percent((share * 100.0).round() as i32),
                SECONDARY,
                p.dim
            )
        ],
        meter_bar(app, share, color)
    ]
    .spacing(6)
    .into()
}

/// Vertical bars, `values` as heights; the highest drawn at full ink.
fn bars<'a>(app: &'a App, values: &[i64], height: f32) -> El<'a> {
    let ink = app.paints().ink;
    let max = values.iter().copied().max().unwrap_or(0).max(1);
    let mut r = row![]
        .spacing(2)
        .align_y(Alignment::End)
        .height(Length::Fixed(height));
    for &v in values {
        let h = if v > 0 {
            (v as f32 / max as f32 * height).max(2.0)
        } else {
            1.0
        };
        let a = if v == max { 1.0 } else { 0.55 };
        r = r.push(
            container(Space::new())
                .width(Length::Fill)
                .height(Length::Fixed(h))
                .style(styles::rounded(
                    alpha(ink, if v > 0 { a } else { 0.15 }),
                    2.0,
                )),
        );
    }
    r.width(Length::Fill).into()
}

fn chips<'a>(app: &'a App) -> El<'a> {
    let look = app.look;
    let cur = app.x.period;
    row![
        chip(
            look,
            s::stats_week(),
            cur == Period::Week,
            Message::X(X::Period(Period::Week))
        ),
        chip(
            look,
            s::stats_month(),
            cur == Period::Month,
            Message::X(X::Period(Period::Month))
        ),
        chip(
            look,
            s::stats_all(),
            cur == Period::All,
            Message::X(X::Period(Period::All))
        ),
    ]
    .spacing(8)
    .into()
}

/// "On repeat now", as the phone draws it: tracks and playlists on repeat; failing those, the
/// artists on repeat; failing those too, only the streak line (no heading). `None` when there is
/// neither anything on repeat nor a record to state (a log of skips only).
fn on_repeat<'a>(app: &'a App, d: &'a StatsData) -> Option<El<'a>> {
    use lj_history::insights::RepeatRow;
    let p = app.look.p;
    let h = &d.habits;
    if h.on_repeat.is_empty() && h.on_repeat_artists.is_empty() && h.longest_streak_days <= 0 {
        return None;
    }
    let ink = app.paints().ink;
    let mut col = column![].spacing(10);
    let line = |title: String, detail: String, share: f32, picture| -> El<'a> {
        row![
            crate::ui::components::cover(p, picture, 40.0, app.look.r(10.0), 1.0),
            column![
                clip(title, BODY).color(p.on),
                clip(detail, SECONDARY).color(p.dim),
                meter_bar(app, share, ink),
            ]
            .spacing(2)
            .width(Length::Fill)
        ]
        .spacing(12)
        .align_y(Alignment::Center)
        .into()
    };
    let title = if !h.on_repeat.is_empty() {
        let top = h.on_repeat.first().map_or(1.0, |r| match r {
            RepeatRow::Track { weight, .. } | RepeatRow::Playlist { weight, .. } => *weight,
        });
        let top = top.max(f32::EPSILON);
        for r in &h.on_repeat {
            match r {
                RepeatRow::Track {
                    track_id,
                    days,
                    plays,
                    weight,
                } => {
                    // A track no longer in the library is left out, as on the phone.
                    let Some(&song) = app.lib.by_id.get(track_id.as_str()) else {
                        continue;
                    };
                    let (title, artist) =
                        d.names.get(track_id.as_str()).cloned().unwrap_or_default();
                    col = col.push(line(
                        title,
                        format!("{artist} \u{b7} {}", s::on_days(*days, *plays)),
                        *weight / top,
                        app.thumb(song, crate::app::ROW_COVER),
                    ));
                }
                RepeatRow::Playlist {
                    playlist_id,
                    days,
                    plays,
                    weight,
                } => {
                    let name = app
                        .x
                        .stores
                        .playlist(playlist_id)
                        .map(|pl| pl.name.clone())
                        .filter(|n| !n.trim().is_empty())
                        .unwrap_or_else(|| s::untitled_playlist().to_string());
                    col = col.push(line(
                        name,
                        format!(
                            "{} \u{b7} {}",
                            s::stats_playlist(),
                            s::on_days(*days, *plays)
                        ),
                        *weight / top,
                        playlist_picture(app, playlist_id),
                    ));
                }
            }
        }
        s::stats_on_repeat()
    } else if !h.on_repeat_artists.is_empty() {
        let top = h.on_repeat_artists[0].weight.max(f32::EPSILON);
        for a in &h.on_repeat_artists {
            let name = if a.artist.trim().is_empty() {
                s::unknown_artist().to_string()
            } else {
                a.artist.clone()
            };
            col = col.push(
                column![
                    clip(name, BODY).color(p.on),
                    clip(s::on_days(a.days, a.plays), SECONDARY).color(p.dim),
                    meter_bar(app, a.weight / top, ink),
                ]
                .spacing(2),
            );
        }
        s::stats_artists_on_repeat()
    } else {
        ""
    };
    col = col.push(label(streak_line(h), SECONDARY, p.dim));
    Some(card(app, title, col.into()))
}

/// The phone's streak line: the current streak from two days on; otherwise, for someone who
/// listens on some days of the week, on how many of the last 7; and the record.
fn streak_line(h: &lj_history::insights::HabitInsights) -> String {
    let record = format!(
        "{} \u{b7} {}",
        s::stats_record(),
        s::days(i64::from(h.longest_streak_days))
    );
    if h.current_streak_days >= 2 {
        format!(
            "{} \u{b7} {}   {record}",
            s::stats_streak(),
            s::days(i64::from(h.current_streak_days))
        )
    } else if h.play_days_last_week > 0 {
        format!("{}   {record}", s::week_days(h.play_days_last_week))
    } else {
        record
    }
}

/// The phone's "More appears as you listen", while "On repeat now" waits for a week of history.
fn more_appears<'a>(app: &'a App, d: &'a StatsData) -> Option<El<'a>> {
    let h = &d.habits;
    let repeat_shown = !h.on_repeat.is_empty() || !h.on_repeat_artists.is_empty();
    (!repeat_shown && h.on_repeat_locked).then(|| {
        card(
            app,
            s::stats_more_appears(),
            note(app, s::stats_unlock_on_repeat()),
        )
    })
}

fn hero<'a>(app: &'a App, d: &'a StatsData) -> El<'a> {
    let p = app.look.p;
    let o = &d.overview;
    let period_words = match d.period {
        Period::Week => s::stats_week(),
        Period::Month => s::stats_month(),
        Period::All => s::stats_all(),
    };
    let compare = match (d.period.days(), o.previous_period) {
        (Some(days), Some(prev)) if prev.played_ms > 0 => {
            s::comparison(o.played_ms - prev.played_ms, days)
        }
        (Some(days), _) => s::comparison_first(days),
        (None, _) => String::new(),
    };
    let tile = |v: String, l: &str| -> El<'a> {
        container(
            column![
                label(v, Type::new(22.0, 28.0, SEMIBOLD), p.on),
                label(l.to_string(), SECONDARY, p.dim)
            ]
            .spacing(2),
        )
        .padding(14)
        .width(Length::Fill)
        .style(styles::rounded(p.cont, app.look.r(16.0)))
        .into()
    };
    let mut col = column![
        label(s::listened_caption(period_words), CAPTION, p.dim),
        label(
            s::duration_words(o.played_ms),
            Type::new(34.0, 42.0, SEMIBOLD),
            p.on
        ),
    ]
    .spacing(4);
    if !compare.is_empty() {
        col = col.push(label(compare, SECONDARY, p.dim));
    }
    col = col.push(Space::new().height(8));
    col = col.push(
        row![
            tile(crate::i18n::count(o.plays as u64), s::stats_plays()),
            tile(
                crate::i18n::count(o.distinct_tracks as u64),
                s::stats_tracks()
            ),
            tile(
                crate::i18n::count(o.distinct_artists as u64),
                s::stats_artists()
            ),
        ]
        .spacing(10),
    );
    container(col).padding(Padding::from([4.0, 4.0])).into()
}

fn rhythm<'a>(app: &'a App, d: &'a StatsData) -> El<'a> {
    let p = app.look.p;
    let days: Vec<i64> = d
        .overview
        .daily_listening
        .iter()
        .map(|x| x.played_ms)
        .collect();
    let n = days.len() as i64;
    let first = s::days_ago((n - 1).max(0));
    card(
        app,
        s::stats_rhythm(),
        column![
            bars(app, &days, 90.0),
            row![
                label(first, CAPTION, p.dim),
                Space::new().width(Length::Fill),
                label(s::stats_today(), CAPTION, p.dim)
            ]
        ]
        .spacing(8)
        .into(),
    )
}

fn when<'a>(app: &'a App, d: &'a StatsData) -> El<'a> {
    let p = app.look.p;
    let hours = &d.period_insights.listened_ms_by_hour;
    let parts = day_parts(hours);
    let names = [
        s::stats_night(),
        s::stats_morning(),
        s::stats_afternoon(),
        s::stats_evening(),
    ];
    let top = parts.iter().copied().max().unwrap_or(0);
    let mut prow = row![].spacing(8);
    for (n, v) in names.iter().zip(parts) {
        prow = prow.push(
            column![
                label(n.to_string(), CAPTION, p.dim),
                label(
                    crate::i18n::percent(v as i32),
                    BODY.weight(SEMIBOLD),
                    if v == top && v > 0 { p.on } else { p.dim }
                )
            ]
            .width(Length::Fill),
        );
    }
    let mut col = column![bars(app, hours, 70.0), prow].spacing(12);
    if let Some(sess) = &d.period_insights.sessions {
        col = col.push(
            row![
                column![
                    label(
                        s::duration_words(sess.median_listened_ms),
                        BODY.weight(SEMIBOLD),
                        p.on
                    ),
                    label(
                        format!(
                            "{} \u{b7} {}",
                            s::stats_typical(),
                            s::tracks(sess.median_plays.max(0) as usize)
                        ),
                        SECONDARY,
                        p.dim
                    )
                ]
                .width(Length::Fill),
                column![
                    label(
                        s::duration_words(sess.longest_listened_ms),
                        BODY.weight(SEMIBOLD),
                        p.on
                    ),
                    label(s::stats_longest(), SECONDARY, p.dim)
                ]
                .width(Length::Fill),
            ]
            .spacing(12),
        );
    }
    card(app, s::stats_when(), col.into())
}

fn top<'a>(app: &'a App, d: &'a StatsData) -> El<'a> {
    let p = app.look.p;
    let look = app.look;
    let tab = app.x.top_tab;
    let tabs = row![
        chip(look, s::stats_artists(), tab == 0, Message::X(X::TopTab(0))),
        chip(look, s::stats_albums(), tab == 1, Message::X(X::TopTab(1))),
        chip(look, s::stats_genres(), tab == 2, Message::X(X::TopTab(2))),
        chip(look, s::tab_tracks(), tab == 3, Message::X(X::TopTab(3))),
    ]
    .spacing(8)
    .wrap();
    let pi = &d.period_insights;
    let names: Vec<(String, i32)> = match tab {
        1 => pi
            .top_albums
            .clone()
            .unwrap_or_default()
            .into_iter()
            .map(|r| (r.name, r.plays))
            .collect(),
        2 => pi
            .top_genres
            .clone()
            .unwrap_or_default()
            .into_iter()
            .map(|r| (r.name, r.plays))
            .collect(),
        3 => d
            .overview
            .top_tracks
            .iter()
            .map(|t| {
                (
                    d.names
                        .get(t.track_id.as_str())
                        .map(|n| n.0.clone())
                        .unwrap_or_default(),
                    t.plays,
                )
            })
            .collect(),
        _ => pi
            .top_artists
            .iter()
            .map(|r| (r.name.clone(), r.plays))
            .collect(),
    };
    let limit = if app.x.top_more { 10 } else { 5 };
    let mut col = column![tabs].spacing(10);
    for (i, (n, c)) in names.iter().take(limit).enumerate() {
        col = col.push(
            row![
                container(label((i + 1).to_string(), SECONDARY, p.dim)).width(Length::Fixed(22.0)),
                clip(n.clone(), BODY).color(p.on),
                label(c.to_string(), SECONDARY, p.dim)
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        );
    }
    if names.len() > 5 {
        col = col.push(kind_button(
            look,
            crate::theme::styles::Kind::Text,
            if app.x.top_more {
                s::stats_show_5()
            } else {
                s::stats_show_10()
            },
            None,
            32.0,
            Some(Message::X(X::TopMore)),
        ));
    }
    card(app, s::stats_top(), col.into())
}

fn how<'a>(app: &'a App, d: &'a StatsData) -> El<'a> {
    let p = app.look.p;
    let o = &d.overview;
    let finished = o.completion_rate;
    let skipped = o.skip_rate;
    let partly = (1.0 - finished - skipped).max(0.0);
    let ink = app.paints().ink;
    let plays = o.plays.max(1) as f32;
    let smart = o.smart_plays as f32 / plays;
    column![
        meter(app, s::stats_finished(), finished, ink),
        meter(app, s::stats_partly(), partly, ink),
        meter(app, s::stats_skipped(), skipped, ink),
        note(app, s::stats_finish_note()),
        container(Space::new())
            .height(Length::Fixed(1.0))
            .width(Length::Fill)
            .style(styles::line(p.line)),
        meter(app, s::stats_smart_mode(), smart, p.smart),
    ]
    .spacing(12)
    .into()
}

pub fn view<'a>(app: &'a App, f: &Frame) -> El<'a> {
    let p = app.look.p;
    let head = super::pages::header(app, Head::new(s::tab_statistics()));
    let footer = |d: Option<&StatsData>| -> El<'a> {
        let utc = d.is_some_and(|d| d.utc);
        note(
            app,
            if utc {
                s::stats_note_utc()
            } else {
                s::stats_note()
            },
        )
    };
    let mut top_notes = column![].spacing(8);
    if !app.settings.save_history {
        top_notes = top_notes.push(card(app, "", note(app, s::stats_paused())));
    }
    let body: El<'a> = match &app.x.stats {
        None => container(label(s::stats_loading(), BODY, p.dim))
            .padding(24)
            .into(),
        Some(Err(_)) => container(label(s::stats_load_failed(), BODY, p.dim))
            .padding(24)
            .into(),
        Some(Ok(d)) if d.is_empty() => column![
            top_notes,
            chips(app),
            container(card(
                app,
                "",
                row![
                    icon(Icon::BarChart, 32.0, p.dim, false),
                    para(s::stats_empty(), BODY, p.dim)
                ]
                .spacing(14)
                .align_y(Alignment::Center)
                .into()
            ))
            .max_width(520),
            footer(Some(d)),
        ]
        .spacing(12)
        .into(),
        Some(Ok(d)) => {
            let left = column![h2(app, s::stats_lately()),]
                .push(more_appears(app, d))
                .push(on_repeat(app, d))
                .extend([
                    h2(app, s::stats_numbers()),
                    chips(app),
                    hero(app, d),
                    rhythm(app, d),
                ])
                .spacing(12);
            let right = column![
                when(app, d),
                top(app, d),
                card(app, s::stats_how(), how(app, d))
            ]
            .spacing(12);
            let cols: El<'a> = if f.mode == Mode::Narrow || f.list_width(false) < 760.0 {
                column![left, right].spacing(12).into()
            } else {
                row![left.width(Length::Fill), right.width(Length::Fill)]
                    .spacing(16)
                    .into()
            };
            column![top_notes, cols, footer(Some(d))].spacing(12).into()
        }
    };
    let body = scrollable(container(body).padding(Padding {
        top: 0.0,
        right: 16.0,
        bottom: 24.0,
        left: 16.0,
    }))
    .id(crate::app::MAIN_LIST)
    .on_scroll(Message::Scrolled)
    .style(styles::scrollbar(p))
    .height(Length::Fill);
    main_area(app, head, body.into(), false)
}

/// A playlist's picture in a statistics row: its own cover, else its first track's that is in
/// the library (StatsScreen.kt `PlaylistLabel.artworkUri`).
fn playlist_picture(app: &App, id: &str) -> Option<iced::widget::image::Handle> {
    let songs: Vec<usize> = app
        .x
        .stores
        .playlist(id)
        .and_then(|p| {
            p.track_ids
                .iter()
                .find_map(|t| app.lib.by_id.get(t).copied())
        })
        .into_iter()
        .collect();
    app.playlist_picture(id, &songs, crate::app::ROW_COVER)
}
