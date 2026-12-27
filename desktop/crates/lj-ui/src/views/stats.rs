// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Statistics: "You lately" and "Your numbers" on the left, when, what and how on the right, and
//! "Over time" in two columns below them; one column in a narrow window.

use iced::widget::{column, container, row, scrollable, Space};
use iced::{Alignment, Length, Padding};

use super::pages::{main_area, Head};
use super::El;
use crate::app::extra::X;
use crate::app::stats::{
    chart, day_parts, decade_shares, listening_shares, percent_of, ChartBar, Period, StatsData,
    DAY_MS,
};
use crate::app::{App, Message};
use crate::i18n::{dots, join, rtl};
use crate::strings as s;
use crate::theme::styles;
use crate::theme::{alpha, Type, BODY, CAPTION, MEDIUM, SECONDARY, SEMIBOLD};
use crate::ui::components::{chip, cover, kind_button, label, para, tip};
use crate::ui::icons::{icon, Icon};
use crate::ui::layout::{Frame, Mode};
use crate::ui::widgets::clip::clip;
use crate::ui::widgets::mirror::bar_at_end;
use crate::ui::widgets::row::row as row_area;
use lj_history::insights::{ActivityScale, RankedName, MIN_NEW_PLAYS_BASE};
use lj_history::types::TrackId;
use std::sync::Arc;

fn h2<'a>(app: &'a App, t: &str) -> El<'a> {
    container(para(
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
        col = col.push(para(title.to_string(), Type::new(16.0, 22.0, MEDIUM), p.on));
    }
    container(col.push(inner))
        .padding(18)
        .width(Length::Fill)
        .style(styles::rounded(p.cont, app.look.r(16.0)))
        .into()
}

fn note<'a>(app: &'a App, t: &str) -> El<'a> {
    para(t.to_string(), SECONDARY, app.look.p.dim)
}

/// A heading inside a card.
fn sub<'a>(app: &'a App, t: &str) -> El<'a> {
    para(t.to_string(), BODY.weight(MEDIUM), app.look.p.on)
}

/// Songs named by the page that are in the library now, in its order; a row plays them all from
/// its own (as on the phone).
struct Songs(Arc<[usize]>);

impl Songs {
    fn of<'t>(app: &App, ids: impl Iterator<Item = &'t TrackId>) -> Songs {
        let songs = ids.filter_map(|id| app.lib.by_id.get(id.as_str()).copied());
        Songs(songs.collect())
    }

    /// `inner`, pressed to play from `song`.
    fn row<'a>(&self, app: &App, song: usize, inner: El<'a>) -> El<'a> {
        let songs = self.0.clone();
        let index = songs.iter().position(|&s| s == song).unwrap_or(0);
        row_area(container(inner).padding(Padding::from([4.0, 6.0])))
            .hover(app.look.p.hover)
            .radius(app.look.r(10.0))
            .on_press(move |_| Message::X(X::StatsPlay(songs.clone(), index)))
            .into()
    }
}

/// A picture with two lines, and a strength bar under them.
fn pictured<'a>(
    app: &'a App,
    picture: Option<iced::widget::image::Handle>,
    title: String,
    detail: String,
    share: Option<f32>,
) -> El<'a> {
    let p = app.look.p;
    let words = column![
        clip(title, BODY).color(p.on),
        clip(detail, SECONDARY).color(p.dim),
    ]
    .push(share.map(|s| meter_bar(app, s, app.paints().ink)))
    .spacing(2)
    .width(Length::Fill);
    row![cover(p, picture, 40.0, app.look.r(10.0), 1.0), words]
        .spacing(12)
        .align_y(Alignment::Center)
        .into()
}

/// A playlist the statistics name (`playlist:<id>`, `auto:<kind>`): its name and picture.
fn playlist_label(app: &App, id: &str) -> (String, Option<iced::widget::image::Handle>) {
    if let Some(id) = id.strip_prefix("playlist:") {
        let name = (app.x.stores.playlist(id))
            .map(|pl| pl.name.clone())
            .filter(|n| !n.trim().is_empty())
            .unwrap_or_else(|| s::untitled_playlist().to_string());
        return (name, playlist_picture(app, id));
    }
    let kind = (lj_library::AutoPlaylistKind::ALL.into_iter())
        .find(|k| id.strip_prefix("auto:") == Some(k.name()));
    let name = kind.map_or(s::untitled_playlist(), crate::app::extra::auto_name);
    let first = (kind == Some(lj_library::AutoPlaylistKind::Favorites))
        .then(|| (app.x.stores.favorite_list.iter()).find_map(|t| app.lib.by_id.get(t).copied()))
        .flatten();
    let picture = first.and_then(|song| app.thumb(song, crate::app::ROW_COVER));
    (name.to_string(), picture)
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

fn meter<'a>(app: &'a App, words: &str, percent: u32, color: iced::Color) -> El<'a> {
    let p = app.look.p;
    column![
        row![
            container(para(words.to_string(), BODY, p.on)).width(Length::Fill),
            label(crate::i18n::percent(percent as i32), SECONDARY, p.dim)
        ]
        .spacing(8),
        meter_bar(app, percent as f32 / 100.0, color)
    ]
    .spacing(6)
    .into()
}

/// Too little room beside a panel for several figures in a row.
fn tight(app: &App) -> bool {
    app.frame().content < 480.0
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
    .wrap()
    .vertical_spacing(8)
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
    let songs = Songs::of(
        app,
        h.on_repeat.iter().filter_map(|r| match r {
            RepeatRow::Track { track_id, .. } => Some(track_id),
            RepeatRow::Playlist { .. } => None,
        }),
    );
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
                    let (title, artist) = d.song_name(track_id.as_str());
                    let detail = dots(&[artist, s::on_days(*days, *plays)]);
                    let picture = app.thumb(song, crate::app::ROW_COVER);
                    let row = pictured(app, picture, title, detail, Some(*weight / top));
                    col = col.push(songs.row(app, song, row));
                }
                RepeatRow::Playlist {
                    playlist_id,
                    days,
                    plays,
                    weight,
                } => {
                    let (name, picture) = playlist_label(app, playlist_id);
                    let detail = format!(
                        "{} \u{b7} {}",
                        s::stats_playlist(),
                        s::on_days(*days, *plays)
                    );
                    let row = pictured(app, picture, name, detail, Some(*weight / top));
                    col = col.push(container(row).padding(Padding::from([4.0, 6.0])));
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

/// The phone's "More appears as you listen": what waits for a longer history. In "You lately"
/// while "On repeat now" waits, else at the end of "Over time".
fn more_appears<'a>(app: &'a App, d: &'a StatsData, lately: bool) -> Option<El<'a>> {
    let h = &d.habits;
    let repeat_shown = !h.on_repeat.is_empty() || !h.on_repeat_artists.is_empty();
    let repeat_waits = !repeat_shown && h.on_repeat_locked;
    let shown = repeat_waits == lately && (repeat_waits || h.slipping_away_locked);
    shown.then(|| {
        let col = column![]
            .push(repeat_waits.then(|| note(app, s::stats_unlock_on_repeat())))
            .push((h.slipping_away_locked).then(|| note(app, s::stats_unlock_slipping())))
            .spacing(6);
        card(app, s::stats_more_appears(), col.into())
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
        (None, _) => {
            let days = o.played_ms / DAY_MS;
            (days >= 1).then(|| s::stats_days_of_music(days))
        }
        // A log younger than the window before has no honest comparison.
        (Some(_), None) => None,
        (Some(_), _) if !d.period_insights.burned_in => None,
        (Some(days), Some(prev)) if prev.played_ms == 0 => Some(s::comparison_first(days)),
        (Some(days), Some(prev)) => Some(s::comparison(o.played_ms - prev.played_ms, days)),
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
    if let Some(compare) = compare {
        col = col.push(para(compare, SECONDARY, p.dim));
    }
    col = col.push(Space::new().height(8));
    let tiles = [
        tile(crate::i18n::count(o.plays as u64), s::stats_plays()),
        tile(
            crate::i18n::count(d.period_insights.played_tracks.max(0) as u64),
            s::stats_tracks(),
        ),
        tile(
            crate::i18n::count(d.period_insights.played_artists.max(0) as u64),
            s::stats_artists(),
        ),
    ];
    col = col.push(match tight(app) {
        true => El::from(column(tiles).spacing(10)),
        false => row(tiles).spacing(10).into(),
    });
    container(col).padding(Padding::from([4.0, 4.0])).into()
}

/// The height of the listening chart.
const CHART_H: f32 = 90.0;

/// The listening chart: a bar a day, a month or a year. A bar's numbers show in its tooltip, and
/// under the chart once it is pressed.
fn rhythm<'a>(app: &'a App, d: &'a StatsData) -> El<'a> {
    let p = app.look.p;
    let ink = app.paints().ink;
    let scale = d.period_insights.activity_scale;
    let bars = chart(d);
    let when = |b: &ChartBar| match (scale, b.ago) {
        (ActivityScale::Day, n) => s::days_ago(n),
        (ActivityScale::Month, 0) => s::stats_this_month().to_string(),
        (ActivityScale::Month, n) => s::stats_months_ago(n),
        (ActivityScale::Year, 0) => s::stats_this_year().to_string(),
        (ActivityScale::Year, n) => s::stats_years_ago(n),
    };
    let summary = |b: &ChartBar| s::stats_bar_summary(&when(b), b.plays, b.played_ms);
    let (title, unit) = match scale {
        ActivityScale::Day => (s::stats_rhythm(), s::stats_calendar_days(bars.len())),
        ActivityScale::Month => (
            s::stats_activity_over_time(),
            s::stats_last_months(bars.len()),
        ),
        ActivityScale::Year => (
            s::stats_activity_over_time(),
            s::stats_activity_years().to_string(),
        ),
    };
    let max = bars.iter().map(|b| b.played_ms).max().unwrap_or(0).max(1);
    let chosen = app.x.stats_bar;
    let mut r = row![]
        .spacing(if bars.len() <= 12 { 8.0 } else { 2.0 })
        .height(Length::Fixed(CHART_H));
    for b in &bars {
        let on = chosen == Some(b.key);
        let (h, color) = match b.played_ms {
            // No listening is a line at the foot, never an amount.
            0 => (2.0, alpha(ink, 0.15)),
            ms => {
                let h = (ms as f64 / max as f64) as f32 * (CHART_H - 4.0);
                (h.max(3.0), alpha(ink, if on { 1.0 } else { 0.62 }))
            }
        };
        let foot = container(Space::new())
            .width(Length::Fill)
            .height(Length::Fixed(h))
            .style(styles::rounded(color, 2.0));
        let key = b.key;
        let bar = row_area(
            container(foot)
                .width(Length::Fill)
                .height(Length::Fill)
                .align_y(Alignment::End),
        )
        .hover(p.hover)
        .background(on.then_some(p.sel))
        .radius(4.0)
        .on_press(move |_| Message::X(X::StatsBar(key)));
        let bar = tip(bar, summary(b), p, iced::widget::tooltip::Position::Top);
        r = r.push(container(bar).width(Length::Fill));
    }
    let end = |b: Option<&ChartBar>| label(b.map(when).unwrap_or_default(), CAPTION, p.dim);
    let mut feet = row![end(bars.first()), Space::new().width(Length::Fill)];
    if bars.len() > 1 {
        feet = feet.push(end(bars.last()));
    }
    let mut col = column![note(app, &unit), r.width(Length::Fill), feet].spacing(8);
    if let Some(b) = bars.iter().find(|b| chosen == Some(b.key)) {
        col = col.push(note(app, &summary(b)));
    }
    if scale == ActivityScale::Day && bars.iter().all(|b| b.plays == 0) {
        col = col.push(note(app, s::stats_recent_empty()));
    }
    card(app, title, col.into())
}

/// "New and familiar": how much of the listening was new, and the new artists that stayed.
fn new_and_familiar<'a>(app: &'a App, d: &'a StatsData) -> El<'a> {
    let p = app.look.p;
    let i = &d.period_insights;
    let title = s::stats_new_and_familiar();
    if d.overview.plays < MIN_NEW_PLAYS_BASE as _ {
        return card(
            app,
            title,
            note(app, &s::stats_locked_plays(MIN_NEW_PLAYS_BASE)),
        );
    }
    let plays = (i.new_plays + i.familiar_plays).max(1);
    let familiar = percent_of(i.familiar_plays as f32 / plays as f32);
    let share = |words: &str, n: u32| format!("{words} {}", crate::i18n::percent(n as i32));
    let mut col = column![
        row![
            container(para(share(s::stats_familiar(), familiar), BODY, p.on)).width(Length::Fill),
            container(para(
                share(s::stats_new_tracks(), 100 - familiar),
                BODY,
                p.dim
            ))
            .width(Length::Fill)
            .align_x(Alignment::End),
        ]
        .spacing(8),
        meter_bar(app, familiar as f32 / 100.0, app.paints().ink),
    ]
    .spacing(8);
    if let Some(days) = d.period.days() {
        col = col.push(note(app, &s::stats_new_counts(i.new_tracks, i.new_artists)));
        if let Some(previous) = i.previous_new_share {
            let words = s::stats_new_previous(days, percent_of(previous));
            col = col.push(note(app, &words));
        }
    }
    if !i.stuck_artists.is_empty() {
        col = col.push(sub(
            app,
            match d.period {
                Period::All => s::stats_stuck_recent(),
                _ => s::stats_stuck(),
            },
        ));
        for a in &i.stuck_artists {
            col = col.push(row![
                clip(a.name.clone(), BODY).color(p.on),
                label(s::listens(a.plays.max(0) as usize), SECONDARY, p.dim)
            ]);
        }
    }
    if let Some(days) = i.log_days_inside_period {
        col = col.push(note(app, &s::stats_log_age(days)));
    }
    card(app, title, col.push(note(app, s::stats_new_note())).into())
}

fn when<'a>(app: &'a App, d: &'a StatsData) -> El<'a> {
    let p = app.look.p;
    let Some(sess) = &d.period_insights.sessions else {
        return card(app, s::stats_when(), note(app, s::stats_locked_sessions()));
    };
    let hours = &d.period_insights.listened_ms_by_hour;
    let parts = day_parts(hours);
    let names = [
        s::stats_night(),
        s::stats_morning(),
        s::stats_afternoon(),
        s::stats_evening(),
    ];
    let top = parts.iter().copied().max().unwrap_or(0);
    // Four in a row, or two and two.
    let mut rows = column![].spacing(8);
    let mut prow = row![].spacing(8);
    for (i, (n, v)) in names.iter().zip(parts).enumerate() {
        if i == 2 && tight(app) {
            rows = rows.push(std::mem::replace(&mut prow, row![].spacing(8)));
        }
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
    let mut col = column![bars(app, hours, 70.0), rows.push(prow)].spacing(12);
    {
        col = col.push(
            row![
                column![
                    label(
                        s::duration_words(sess.median_listened_ms),
                        BODY.weight(SEMIBOLD),
                        p.on
                    ),
                    para(
                        format!(
                            "{} \u{b7} {}",
                            s::stats_typical(),
                            s::listens(sess.median_plays.max(0) as usize)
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
                    para(
                        match d.longest_session_day {
                            Some(day) => {
                                let when = s::days_ago((d.today - day).max(0));
                                format!("{} \u{b7} {when}", s::stats_longest())
                            }
                            None => s::stats_longest().to_string(),
                        },
                        SECONDARY,
                        p.dim
                    )
                ]
                .width(Length::Fill),
            ]
            .spacing(12),
        );
    }
    card(app, s::stats_when(), col.into())
}

/// The tabs of "Your top", by their number in [`crate::app::extra::Extra::top_tab`].
const ARTISTS: u8 = 0;
const ALBUMS: u8 = 1;
const GENRES: u8 = 2;
const TRACKS: u8 = 3;
const PLAYLISTS: u8 = 4;

fn top<'a>(app: &'a App, d: &'a StatsData) -> El<'a> {
    let p = app.look.p;
    let look = app.look;
    let pi = &d.period_insights;
    // A tab with too little behind it in this period is left out; a choice of it is kept for
    // later, and the artists show meanwhile.
    let tabs: Vec<(u8, &'static str, &[RankedName])> = [
        (ARTISTS, s::stats_artists(), Some(pi.top_artists.as_slice())),
        (ALBUMS, s::stats_albums(), pi.top_albums.as_deref()),
        (GENRES, s::stats_genres(), pi.top_genres.as_deref()),
        (PLAYLISTS, s::tab_playlists(), pi.top_playlists.as_deref()),
        (TRACKS, s::tab_tracks(), Some(&[][..])),
    ]
    .into_iter()
    .filter_map(|(tab, words, rows)| Some((tab, words, rows?)))
    .collect();
    let (tab, _, named) = (tabs.iter())
        .find(|(t, ..)| *t == app.x.top_tab)
        .copied()
        .unwrap_or(tabs[0]);
    let mut chips = row![].spacing(8);
    for (t, words, _) in &tabs {
        chips = chips.push(chip(look, words, *t == tab, Message::X(X::TopTab(*t))));
    }
    let limit = if app.x.top_more { 10 } else { 5 };
    let mut col = column![chips.wrap()].spacing(6);
    let line = |i: usize, picture: Option<_>, title: String, under: String, plays: i32| -> El<'a> {
        let mut r = row![
            container(label((i + 1).to_string(), SECONDARY, p.dim)).width(Length::Fixed(22.0))
        ]
        .spacing(8)
        .align_y(Alignment::Center);
        if let Some(picture) = picture {
            r = r.push(cover(p, picture, 40.0, look.r(10.0), 1.0));
        }
        let mut words = column![clip(title, BODY).color(p.on)].width(Length::Fill);
        if !under.is_empty() {
            words = words.push(clip(under, SECONDARY).color(p.dim));
        }
        r.push(words)
            .push(label(
                crate::i18n::count(plays.max(0) as u64),
                SECONDARY,
                p.dim,
            ))
            .into()
    };
    let count = if tab == TRACKS {
        let rows: Vec<_> = (d.overview.top_tracks.iter())
            .filter_map(|t| Some((t, *app.lib.by_id.get(t.track_id.as_str())?)))
            .collect();
        let songs = Songs::of(app, rows.iter().map(|(t, _)| &t.track_id));
        for (i, (t, song)) in rows.iter().take(limit).enumerate() {
            let (title, artist) = d.song_name(t.track_id.as_str());
            let picture = app.thumb(*song, crate::app::ROW_COVER);
            let inner = line(i, Some(picture), title, artist, t.plays);
            col = col.push(songs.row(app, *song, inner));
        }
        rows.len()
    } else {
        for (i, r) in named.iter().take(limit).enumerate() {
            let (title, picture) = match tab {
                PLAYLISTS => {
                    let (name, picture) = playlist_label(app, &r.name);
                    (name, Some(picture))
                }
                ALBUMS => {
                    let song = (r.track_id.as_ref())
                        .and_then(|id| app.lib.by_id.get(id.as_str()).copied());
                    let picture = song.and_then(|s| app.thumb(s, crate::app::ROW_COVER));
                    (r.name.clone(), Some(picture))
                }
                _ if r.name.trim().is_empty() => (s::unknown_artist().to_string(), None),
                _ => (r.name.clone(), None),
            };
            let inner = line(
                i,
                picture,
                title,
                r.subtitle.clone().unwrap_or_default(),
                r.plays,
            );
            col = col.push(container(inner).padding(Padding::from([4.0, 6.0])));
        }
        named.len()
    };
    if tab == PLAYLISTS {
        col = col.push(note(app, s::stats_playlists_note()));
    }
    if count > 5 {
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
    let [finished, partly, skipped] = listening_shares(o.completion_rate, o.skip_rate);
    let ink = app.paints().ink;
    let mut col = column![
        meter(app, s::stats_finished(), finished, ink),
        meter(app, s::stats_partly(), partly, ink),
        meter(app, s::stats_skipped(), skipped, ink),
        note(app, s::stats_finish_note()),
    ]
    .spacing(12);
    // With SMART off and never used in the period there is nothing to say about it.
    if app.settings.smart_enabled || o.smart_plays > 0 {
        let smart = percent_of(o.smart_plays as f32 / o.plays.max(1) as f32);
        col = col.extend([
            container(Space::new())
                .height(Length::Fixed(1.0))
                .width(Length::Fill)
                .style(styles::line(p.line))
                .into(),
            meter(app, s::stats_smart_mode(), smart, p.smart),
            note(app, s::stats_smart_detail()),
        ]);
    }
    card(app, s::stats_how(), col.into())
}

/// A card of songs that play when pressed: each with its words.
fn song_card<'a, 't>(
    app: &'a App,
    d: &'a StatsData,
    title: &str,
    rows: impl Iterator<Item = (&'t TrackId, String)>,
    under: Option<&str>,
) -> Option<El<'a>> {
    let rows: Vec<_> = rows
        .filter_map(|(id, words)| Some((id, *app.lib.by_id.get(id.as_str())?, words)))
        .collect();
    if rows.is_empty() {
        return None;
    }
    let songs = Songs::of(app, rows.iter().map(|(id, ..)| *id));
    let mut col = column![].spacing(6);
    for (id, song, words) in rows {
        let (title, artist) = d.song_name(id.as_str());
        let picture = app.thumb(song, crate::app::ROW_COVER);
        let detail = dots(&[artist, words]);
        let inner = pictured(app, picture, title, detail, None);
        col = col.push(songs.row(app, song, inner));
    }
    let col = col.push(under.map(|t| note(app, t)));
    Some(card(app, title, col.into()))
}

fn slipping_away<'a>(app: &'a App, d: &'a StatsData) -> Option<El<'a>> {
    let rows = d.habits.slipping_away.iter().map(|t| {
        let months = ((d.now_ms - t.last_start_ms) / (30 * DAY_MS)).max(2);
        let plays = s::listens(t.chosen_plays.max(0) as usize);
        let words = format!("{plays} \u{b7} {}", s::stats_months_ago(months));
        (&t.track_id, words)
    });
    let under = Some(s::stats_slipping_note());
    song_card(app, d, s::stats_slipping_away(), rows, under)
}

fn year_ago<'a>(app: &'a App, d: &'a StatsData) -> Option<El<'a>> {
    let rows =
        (d.habits.year_ago.iter()).map(|t| (&t.track_id, s::listens(t.plays.max(0) as usize)));
    song_card(app, d, s::stats_year_ago(), rows, None)
}

/// "→ Title": what is heard after the song above, the arrow along the reading direction.
fn then(title: &str) -> String {
    let arrow = if rtl() { "\u{2190}" } else { "\u{2192}" };
    join(&[arrow, title], " ")
}

/// "Your patterns": staying with an artist, and what often follows what.
fn patterns<'a>(app: &'a App, d: &'a StatsData) -> Option<El<'a>> {
    let p = app.look.p;
    let h = &d.habits;
    let links: Vec<_> = (h.sequences.iter())
        .filter_map(|q| {
            let song = |id: &TrackId| app.lib.by_id.get(id.as_str()).copied();
            Some((q, song(&q.from)?, song(&q.to)?))
        })
        .collect();
    if !h.same_artist_shown() && links.is_empty() {
        return None;
    }
    let mut col = column![].spacing(10);
    if h.same_artist_shown() {
        let share = percent_of(h.same_artist_picks as f32 / h.pick_steps.max(1) as f32);
        col = col.extend([
            row![
                container(para(s::stats_same_artist(), BODY, p.on)).width(Length::Fill),
                label(s::stats_of_100(share), SECONDARY, p.dim)
            ]
            .spacing(12)
            .into(),
            meter_bar(app, share as f32 / 100.0, app.paints().ink),
            note(app, s::stats_same_artist_note()),
        ]);
    }
    if !links.is_empty() {
        col = col.push(sub(app, s::stats_heard_next()));
        for (q, from, to) in links {
            let title = |id: &TrackId| {
                let names = d.names.get(id.as_str());
                names.map(|n| n.0.clone()).unwrap_or_default()
            };
            let picture = |song| {
                let handle = app.thumb(song, crate::app::ROW_COVER);
                cover(p, handle, 32.0, app.look.r(8.0), 1.0)
            };
            let mut count = column![label(s::stats_sessions(q.sessions), SECONDARY, p.dim)]
                .align_x(Alignment::End);
            if q.smart_placed {
                count = count.push(label(s::stats_smart_placed(), CAPTION, p.dim));
            }
            col = col.push(
                row![
                    row![picture(from), picture(to)].spacing(4),
                    column![
                        clip(title(&q.from), BODY).color(p.on),
                        clip(then(&title(&q.to)), BODY).color(p.on),
                    ]
                    .width(Length::Fill),
                    count
                ]
                .spacing(12)
                .align_y(Alignment::Center),
            );
        }
        col = col.push(note(app, s::stats_heard_next_note()));
    }
    Some(card(app, s::stats_patterns(), col.into()))
}

/// "Your library": how much of it was ever played, and from which decades.
fn library<'a>(app: &'a App, d: &'a StatsData) -> Option<El<'a>> {
    let p = app.look.p;
    let h = &d.habits;
    if h.library_size <= 0 {
        return None;
    }
    let mut col = column![column![
        label(
            s::stats_x_of_y(h.library_tracks_played, h.library_size),
            Type::new(22.0, 28.0, SEMIBOLD),
            p.on
        ),
        label(s::stats_played_once(), SECONDARY, p.dim)
    ]]
    .spacing(10);
    if !h.decades.is_empty() {
        col = col.push(sub(app, s::stats_decades()));
        let ink = alpha(app.paints().ink, 0.62);
        for (decade, percent) in decade_shares(&h.decades) {
            col = col.push(meter(app, &s::stats_decade(decade), percent, ink));
        }
    }
    Some(card(app, s::stats_library(), col.into()))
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
            let one = f.mode == Mode::Narrow || f.list_width(false) < 760.0;
            let side_by_side = |left: iced::widget::Column<'a, Message>,
                                right: iced::widget::Column<'a, Message>|
             -> El<'a> {
                let (left, right) = (left.spacing(12), right.spacing(12));
                if one {
                    column![left, right].spacing(12).into()
                } else {
                    row![left.width(Length::Fill), right.width(Length::Fill)]
                        .spacing(16)
                        .into()
                }
            };
            let mut left = column![h2(app, s::stats_lately())]
                .push(more_appears(app, d, true))
                .push(on_repeat(app, d))
                .push(h2(app, s::stats_numbers()))
                .push(chips(app));
            let mut right = column![];
            if d.overview.plays == 0 {
                let words = if app.first_reading() {
                    s::reading_library()
                } else {
                    s::stats_empty()
                };
                left = left.push(card(app, "", note(app, words)));
            } else {
                left = left.extend([hero(app, d), rhythm(app, d), new_and_familiar(app, d)]);
                right = right.extend([when(app, d), top(app, d), how(app, d)]);
            }
            let over_left = column![]
                .push(slipping_away(app, d))
                .push(year_ago(app, d))
                .push(library(app, d));
            let over_right = column![]
                .push(patterns(app, d))
                .push(more_appears(app, d, false));
            column![
                top_notes,
                side_by_side(left, right),
                h2(app, s::stats_over_time()),
                side_by_side(over_left, over_right),
                footer(Some(d))
            ]
            .spacing(12)
            .into()
        }
    };
    let body = bar_at_end(
        scrollable(container(body).padding(Padding {
            top: 0.0,
            right: 16.0,
            bottom: 24.0,
            left: 16.0,
        }))
        .id(crate::app::MAIN_LIST)
        .on_scroll(Message::Scrolled)
        .style(styles::scrollbar(p))
        .height(Length::Fill),
    );
    main_area(app, head, body, false)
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
