// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The Map page (MapTab.kt): the map and, beside it in a wide window or under it in a narrow
//! one, the sentence for the lens, the lenses, their key, and the selected region's card with
//! its actions. Until there is a map, what the page waits for and why.

mod canvas;

use iced::widget::{column, container, row, scrollable, stack, Space};
use iced::{Alignment, Color, Length, Padding};
use lj_smart_service::map::MapPhase;

use super::pages::{header, main_area, Head};
use super::settings::bar;
use super::El;
use crate::app::map::lens::{self, MapInk, MapLegend, MapLens, RAMP_STEPS};
use crate::app::map::present::{self, indexing_help, IndexingHelp};
use crate::app::map::view::{portrait_plot_height, side_panel_width, uses_side_panel};
use crate::app::map::{mp, Mp, MAP_MAX_TRACKS};
use crate::app::{App, Message};
use crate::strings as s;
use crate::theme::styles::{self, Kind};
use crate::theme::{alpha, Type, BODY, CAPTION, MEDIUM, PAGE_TITLE, SECONDARY, SEMIBOLD};
use crate::ui::components::{
    chip, cover, empty_state, icon_button_under, kind_button, kind_button_width, label, para, tip,
};
use crate::ui::icons::{icon, Icon};
use crate::ui::layout::Frame;
use crate::ui::widgets::clip::{clip, width_of};
use crate::ui::widgets::mirror::bar_at_end;
use crate::ui::widgets::row::anchor;

pub use canvas::Canvas;

/// The panel's room around its content, and the gap between the map and it.
const PANEL_PAD: f32 = 20.0;
const GAP: f32 = 12.0;
/// The Building bar shows once a layout has taken this long (the phone's second).
const BAR_AFTER_MS: i64 = 1000;
/// The hovered track's card.
const HOVER_COVER: f32 = 44.0;
const HOVER_W: f32 = 300.0;

/// The Map page.
pub fn view<'a>(app: &'a App, f: &Frame) -> El<'a> {
    let p = app.look.p;
    let phase = app.map_phase();
    let showing = app.map_shown();
    let mut h = Head::new(s::tab_map());
    if showing {
        let updating = !matches!(phase, MapPhase::Ready { rebuilding: false });
        let mut right: Vec<(El<'a>, f32)> = Vec::new();
        // What the name, the padding and the zoom leave: "Updating" goes first, then the words
        // of "Reset view".
        let zoom_w = |glyph: &str| kind_button_width(Kind::Text, glyph, false);
        let (closer, away) = (s::MAP_ZOOM_IN_GLYPH, s::MAP_ZOOM_OUT_GLYPH);
        let zooms = 14.0 + zoom_w(closer) + 14.0 + zoom_w(away);
        let name = width_of(s::tab_map(), PAGE_TITLE);
        let room = f.page_width() - 24.0 - 20.0 - 14.0 - 2.0 - name - zooms;
        let updating_w = width_of(s::map_updating(), CAPTION);
        let reset_w = kind_button_width(Kind::Text, s::map_reset_view(), false);
        if updating && 14.0 + updating_w + 14.0 + reset_w <= room {
            right.push((label(s::map_updating(), CAPTION, p.dim), updating_w));
        }
        let view = app.map.view;
        let zoom = |words: &'static str, glyph: &'static str, f: f32, on: bool| {
            let button = tip(
                kind_button(
                    app.look,
                    Kind::Text,
                    glyph,
                    None,
                    36.0,
                    on.then(|| mp(Mp::ZoomBy(f))),
                ),
                words,
                p,
                iced::widget::tooltip::Position::Bottom,
            );
            (button, zoom_w(glyph))
        };
        right.push(zoom(
            s::map_zoom_out(),
            s::MAP_ZOOM_OUT_GLYPH,
            1.0 / 1.5,
            view.zoom > crate::app::map::page::MIN_ZOOM,
        ));
        right.push(zoom(
            s::map_zoom_in(),
            s::MAP_ZOOM_IN_GLYPH,
            1.5,
            view.zoom < crate::app::map::page::MAX_ZOOM,
        ));
        let reset = (view != crate::app::map::view::Viewport::HOME).then(|| mp(Mp::Reset));
        right.push(if 14.0 + reset_w <= room {
            let button = kind_button(app.look, Kind::Text, s::map_reset_view(), None, 36.0, reset);
            (button, reset_w)
        } else {
            let button = icon_button_under(
                Icon::Map,
                36.0,
                20.0,
                p.on,
                None,
                false,
                reset,
                s::map_reset_view(),
                p,
            );
            (button, 36.0)
        });
        h.right = right;
    }
    let head = header(app, h);
    let body = if showing {
        map_body(app, f)
    } else {
        waiting(app, &phase)
    };
    main_area(app, head, body, false)
}

/// What the page says until there is a map.
fn waiting<'a>(app: &'a App, phase: &MapPhase) -> El<'a> {
    let p = app.look.p;
    match phase {
        MapPhase::SmartOff => empty_state(p, s::map_smart_off(), "", None),
        MapPhase::NoLibrary => empty_state(p, s::map_empty_indexing(), "", None),
        MapPhase::Indexing { .. } => indexing(app),
        MapPhase::Building { fraction, since_ms } => {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_millis() as i64);
            let action = (now - since_ms >= BAR_AFTER_MS).then(|| {
                container(bar(app, *fraction))
                    .width(Length::Fixed(280.0))
                    .into()
            });
            empty_state(p, s::map_empty_building(), "", action)
        }
        // Ready, the page not built yet: a moment; the frame where the map will be.
        MapPhase::Ready { .. } => container(Space::new())
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(GAP)
            .into(),
        MapPhase::TooLarge { tracks } => empty_state(
            p,
            &s::map_too_large(&s::tracks(*tracks), &s::tracks(MAP_MAX_TRACKS)),
            "",
            None,
        ),
        MapPhase::MemoryLimited => empty_state(p, s::map_memory_limited(), "", None),
        MapPhase::Unavailable { .. } => empty_state(p, s::map_unavailable(), "", None),
    }
}

/// `MapIndexingHelp`: how far the analysis has got, with its Pause or Continue.
fn indexing<'a>(app: &'a App) -> El<'a> {
    let p = app.look.p;
    let look = app.look;
    match indexing_help(&app.x.analysis) {
        IndexingHelp::Progress {
            done,
            total,
            eta_minutes,
        } => {
            let action = column![
                container(bar(app, done as f32 / total.max(1) as f32)).width(Length::Fixed(280.0)),
                label(
                    s::analysis_progress(done, total, eta_minutes),
                    SECONDARY,
                    p.dim
                ),
                kind_button(
                    look,
                    Kind::Tonal,
                    s::analysis_pause(),
                    Some(Icon::Pause),
                    36.0,
                    Some(mp(Mp::Analysis(true))),
                ),
            ]
            .spacing(12)
            .align_x(Alignment::Center);
            empty_state(p, s::map_empty_indexing(), "", Some(action.into()))
        }
        IndexingHelp::Paused { done, total } => {
            let action = kind_button(
                look,
                Kind::Tonal,
                s::analysis_continue(),
                Some(Icon::PlayArrow),
                36.0,
                Some(mp(Mp::Analysis(false))),
            );
            empty_state(
                p,
                s::map_empty_indexing(),
                &s::analysis_paused(done, total),
                Some(action),
            )
        }
        IndexingHelp::Stopped(why, retry) => {
            let action = retry.then(|| {
                kind_button(
                    look,
                    Kind::Tonal,
                    s::retry(),
                    None,
                    36.0,
                    Some(mp(Mp::AnalysisAgain)),
                )
            });
            empty_state(p, s::analysis_stopped(), why, action)
        }
        IndexingHelp::Waiting => empty_state(p, s::map_empty_indexing(), "", None),
    }
}

/// The map and its panel.
fn map_body<'a>(app: &'a App, f: &Frame) -> El<'a> {
    let width = f.content;
    let height = app.list_height();
    let p = app.look.p;
    let model = app.map.model.as_ref();
    let playing = app
        .ps
        .track
        .as_ref()
        .and_then(|t| model.and_then(|m| m.dot_of(&t.id.0)));
    let canvas: El<'a> = Canvas {
        map: &app.map,
        p,
        accent: app.map_accent(),
        radius: app.look.r(24.0),
        playing,
    }
    .into();
    let mut plot = stack![canvas].width(Length::Fill).height(Length::Fill);
    if let Some(card) = hover_card(app) {
        plot = plot.push(
            container(card)
                .width(Length::Fill)
                .height(Length::Fill)
                .align_left(Length::Fill)
                .align_bottom(Length::Fill)
                .padding(GAP),
        );
    }
    if uses_side_panel(width, height) {
        let side = side_panel_width(width, 1.0).max(300.0);
        let panel = bar_at_end(
            scrollable(
                container(panel(app))
                    .padding(Padding {
                        top: 4.0,
                        right: PANEL_PAD,
                        bottom: PANEL_PAD,
                        left: 8.0,
                    })
                    .width(Length::Fill),
            )
            .style(styles::scrollbar(p))
            .width(Length::Fixed(side))
            .height(Length::Fill),
        );
        row![
            container(plot)
                .padding(Padding {
                    top: 0.0,
                    right: GAP,
                    bottom: GAP,
                    left: GAP,
                })
                .width(Length::Fill)
                .height(Length::Fill),
            panel
        ]
        .height(Length::Fill)
        .into()
    } else {
        let tall = portrait_plot_height(width).min((height - 2.0 * GAP).max(200.0));
        bar_at_end(
            scrollable(
                column![
                    container(plot)
                        .padding(Padding::from([0.0, GAP]))
                        .width(Length::Fill)
                        .height(Length::Fixed(tall)),
                    container(panel(app)).padding(Padding {
                        top: PANEL_PAD,
                        right: PANEL_PAD,
                        bottom: PANEL_PAD,
                        left: PANEL_PAD,
                    }),
                ]
                .width(Length::Fill),
            )
            .style(styles::scrollbar(p))
            .height(Length::Fill),
        )
    }
}

/// Desktop: the track under the pointer, in the map's corner.
fn hover_card<'a>(app: &'a App) -> Option<El<'a>> {
    let p = app.look.p;
    let m = app.map.model.as_ref()?;
    let dot = m.dots.get(app.map.hover? as usize)?;
    let song = app.map_song(dot)?;
    let artist = app.lib.artist(song);
    let artist = if artist.is_empty() {
        s::unknown_artist()
    } else {
        artist
    };
    let region = if dot.claimed() {
        m.name(dot.region)
    } else {
        ""
    };
    let mut words = column![
        clip(app.lib.title(song), Type::new(14.0, 20.0, MEDIUM)).color(p.on),
        clip(artist, SECONDARY).color(p.dim),
    ]
    .spacing(2)
    .width(Length::Fill);
    if !region.is_empty() {
        words = words.push(clip(region, CAPTION).color(p.dim));
    }
    let radius = app.look.r(8.0);
    let card = container(
        row![
            cover(
                p,
                app.thumb(song, (HOVER_COVER, 8.0)),
                HOVER_COVER,
                radius,
                1.0
            ),
            words
        ]
        .spacing(12)
        .align_y(Alignment::Center),
    )
    .padding(Padding::from([10.0, 12.0]))
    .width(Length::Fixed(HOVER_W))
    .style(styles::outlined_box(
        alpha(p.high, 0.97),
        p.line,
        app.look.r(16.0),
    ));
    Some(card.into())
}

/// The sentence, the lenses, their key, the region's card and the hint.
fn panel<'a>(app: &'a App) -> El<'a> {
    let p = app.look.p;
    let look = app.look;
    let Some(m) = app.map.model.as_ref() else {
        return Space::new().into();
    };
    let current = app.map.lens();
    let mut col = column![para(present::headline(current, m), BODY, p.on)]
        .spacing(16)
        .width(Length::Fill);
    // Every available lens, Worlds alone included before any listen: the phone's MapTab shows
    // the row whatever its length, so the lenses do not appear from nowhere after a first play.
    let lenses = lens::available_lenses(&m.listening, lens::MIN_EVENTS_FOR_STATS);
    let chips = lenses
        .iter()
        .map(|&l| chip(look, present::lens_label(l), l == current, mp(Mp::Lens(l))));
    col = col.push(row(chips).spacing(8).wrap());
    col = col.push(legend(app, current));
    col = col.push(region_card(app));
    col = col.push(para(s::map_hint(), CAPTION, p.dim));
    col.into()
}

/// A dot of the key.
fn swatch<'a>(c: Color, side: f32) -> El<'a> {
    container(Space::new())
        .width(Length::Fixed(side))
        .height(Length::Fixed(side))
        .style(styles::rounded(c, side / 2.0))
        .into()
}

/// `MapLegend`: what the colours mean under the lens.
fn legend<'a>(app: &'a App, l: MapLens) -> El<'a> {
    let p = app.look.p;
    let pal = app.map_palette();
    let ink = |i: MapInk| {
        let c = pal[match i {
            MapInk::Neutral => 0,
            MapInk::Accent => 1,
            MapInk::Ramp(s) => 2 + s as usize,
            MapInk::WarmRamp(s) => 2 + (RAMP_STEPS + s) as usize,
        }];
        Color::from_rgba(c[0], c[1], c[2], c[3])
    };
    let pair = |a: MapInk, aw: &'static str, b: MapInk, bw: &'static str| -> El<'a> {
        row![
            swatch(ink(a), 10.0),
            label(aw, CAPTION, p.dim),
            Space::new().width(10),
            swatch(ink(b), 10.0),
            label(bw, CAPTION, p.dim),
        ]
        .spacing(6)
        .align_y(Alignment::Center)
        .into()
    };
    let ramp = |warm: bool, lo: &'static str, hi: &'static str| -> El<'a> {
        let steps = (0..RAMP_STEPS).map(|s| {
            swatch(
                ink(if warm {
                    MapInk::WarmRamp(s)
                } else {
                    MapInk::Ramp(s)
                }),
                10.0,
            )
        });
        row![
            label(lo, CAPTION, p.dim),
            row(steps).spacing(3),
            label(hi, CAPTION, p.dim),
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .into()
    };
    match lens::legend(l) {
        MapLegend::RegionSelection => pair(
            MapInk::Accent,
            s::map_legend_selected(),
            MapInk::Neutral,
            s::map_legend_rest(),
        ),
        MapLegend::NeverPlayedKey => pair(
            MapInk::Accent,
            s::map_legend_never(),
            MapInk::Neutral,
            s::map_legend_played(),
        ),
        MapLegend::PlayRamp => ramp(false, s::map_legend_few_plays(), s::map_legend_many_plays()),
        MapLegend::SkipRamp => ramp(
            true,
            s::map_legend_never_skips(),
            s::map_legend_always_skips(),
        ),
    }
}

/// How many tracks a region has, and how many of them were never played, if any.
fn size(tracks: i32, never_played: i32) -> String {
    let mut line = vec![s::tracks(tracks.max(0) as usize)];
    if never_played > 0 {
        line.push(s::map_region_unplayed(never_played));
    }
    crate::i18n::dots(&line)
}

/// The selected region: its name (the region list under it), its size, and what to do with it.
fn region_card<'a>(app: &'a App) -> El<'a> {
    let p = app.look.p;
    let look = app.look;
    let Some(m) = app.map.model.as_ref() else {
        return Space::new().into();
    };
    let region = app.map.selected();
    let name = m.name(region).to_string();
    let facts = m.region(region);
    let picker = anchor(
        iced::widget::button(
            row![
                clip(name, Type::new(18.0, 24.0, SEMIBOLD))
                    .color(p.on)
                    .width(Length::Shrink),
                icon(Icon::KeyboardArrowDown, 20.0, p.dim, true),
            ]
            .spacing(4)
            .align_y(Alignment::Center),
        )
        .padding(Padding::from([4.0, 8.0]))
        .style(styles::row_button(look, p.on, false, look.r(10.0)))
        .on_press(Message::Nothing),
        |r| mp(Mp::RegionMenu(r)),
    );
    let picker = tip(
        picker,
        s::map_select_region(),
        p,
        iced::widget::tooltip::Position::Top,
    );
    let lens = app.map.lens();
    let facts_line = facts.map_or_else(String::new, |r| size(r.track_count, r.never_played));
    let mut col = column![picker, label(facts_line, SECONDARY, p.dim),]
        .spacing(4)
        .width(Length::Fill);
    if let Some(near) = app.map.outside_hint.filter(|r| *r == region) {
        col = col.push(para(s::map_dot_outside_hint(m.name(near)), CAPTION, p.dim));
    }
    let play: El<'a> = if lens == MapLens::NeverPlayed {
        let unheard = facts.is_some_and(|r| r.never_played > 0);
        kind_button(
            look,
            Kind::Filled,
            s::map_play_unheard(),
            Some(Icon::PlayArrow),
            40.0,
            unheard.then(|| mp(Mp::PlayUnheard)),
        )
    } else {
        kind_button(
            look,
            Kind::Filled,
            s::map_play_region(),
            Some(Icon::PlayArrow),
            40.0,
            Some(mp(Mp::PlayRegion)),
        )
    };
    let actions = column![
        play,
        row![
            kind_button(
                look,
                Kind::Tonal,
                s::for_you_show_tracks(),
                None,
                36.0,
                Some(mp(Mp::OpenRegion)),
            ),
            kind_button(
                look,
                Kind::Tonal,
                s::smart_from_here(),
                Some(Icon::Mark),
                36.0,
                app.smart_available().then(|| mp(Mp::SmartRegion)),
            ),
        ]
        .spacing(8)
        .wrap(),
    ]
    .spacing(10);
    col = col.push(Space::new().height(6)).push(actions);
    container(col)
        .padding(16)
        .width(Length::Fill)
        .style(styles::rounded(p.cont, look.r(16.0)))
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_region_says_how_much_of_it_was_never_played_when_some_was_not() {
        assert_eq!(size(12, 0), s::tracks(12));
        let line = size(12, 3);
        assert!(line.contains(&s::tracks(12)) && line.contains(&s::map_region_unplayed(3)));
    }
}
