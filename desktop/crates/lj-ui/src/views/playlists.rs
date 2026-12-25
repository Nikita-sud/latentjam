// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Playlists: the four automatic cards, the listener's playlists, and a playlist's page (rows
//! dragged into a new place while it is in Custom order).

use std::collections::HashMap;
use std::sync::{Arc, Weak};

use iced::widget::{button, column, container, row, scrollable, tooltip, Space};
use iced::{Alignment, Length, Padding};
use lj_library::{AutoPlaylistKind, Playlist};

use super::pages::{
    hero, hero_buttons, hero_picture, hero_side, list_body, main_area, selection_header,
    sort_pill_dir, Head,
};
use super::rows::{item, song_row, virtual_list};
use super::El;
use crate::app::cover_edit::PICTURE_WALK;
use crate::app::extra::{auto_name, playlist_sort_label, PlDrag, PlRef, X};
use crate::app::library::Lib;
use crate::app::m3u::M3;
use crate::app::{App, Message, Page, HERO_COVER, MAIN_LIST, TILE_COVER};
use crate::strings as s;
use crate::theme::styles;
use crate::theme::{size, Type, ALBUM_TITLE, BODY, CAPTION, MEDIUM, SECONDARY};
use crate::ui::components::{cover, empty_state, icon_button, icon_button_under, label, tip};
use crate::ui::icons::{icon, Icon};
use crate::ui::layout::{Frame, Mode};
use crate::ui::vlist;
use crate::ui::widgets::clip::clip;
use crate::ui::widgets::mirror::bar_at_end;
use crate::ui::widgets::reorder::reorder;
use crate::ui::widgets::row::{anchor, row as row_area};

const CARD: f32 = 150.0;
const CARD_NARROW: f32 = 112.0;

/// The playlists' rows start at most this far below the top of their page (the cards wrap onto
/// more lines in a narrow window): that much more of them is built than the window shows.
const ABOVE_ROWS: f32 = 1000.0;

fn total_ms(app: &App, songs: &[usize]) -> i64 {
    songs.iter().map(|&i| app.lib.songs[i].duration_ms).sum()
}

fn tracks_and_time(count: usize, ms: i64) -> String {
    if count == 0 {
        return s::tracks(0);
    }
    format!("{} \u{2022} {}", s::tracks(count), s::duration_words(ms))
}

/// What a playlist's row says of its songs that are in the library.
#[derive(Clone, Default)]
struct Summary {
    count: usize,
    ms: i64,
    /// The songs its picture is looked for in, from its first.
    first: Arc<[usize]>,
}

/// The rows' summaries, kept from one redraw to the next: a long playlist is many look-ups.
#[derive(Default)]
pub struct Summaries {
    /// The library and the lists ([`crate::app::data::Stores::lists_revision`]) they are of.
    of: (Weak<Lib>, u64),
    by_id: HashMap<String, Summary>,
    /// How many were made.
    #[cfg(test)]
    pub made: usize,
}

fn summary(app: &App, playlist: &Playlist) -> Summary {
    let mut kept = app.x.playlist_summaries.borrow_mut();
    let revision = app.x.stores.lists_revision;
    if kept.of.1 != revision || !std::ptr::eq(kept.of.0.as_ptr(), Arc::as_ptr(&app.lib)) {
        kept.of = (Arc::downgrade(&app.lib), revision);
        kept.by_id.clear();
    }
    if let Some(summary) = kept.by_id.get(&playlist.id) {
        return summary.clone();
    }
    let songs: Vec<usize> = (playlist.track_ids.iter())
        .filter_map(|t| app.lib.by_id.get(t).copied())
        .collect();
    let summary = Summary {
        count: songs.len(),
        ms: total_ms(app, &songs),
        first: songs.iter().take(PICTURE_WALK).copied().collect(),
    };
    #[cfg(test)]
    {
        kept.made += 1;
    }
    kept.by_id.insert(playlist.id.clone(), summary.clone());
    summary
}

fn auto_card<'a>(app: &'a App, kind: AutoPlaylistKind, side: f32) -> El<'a> {
    let p = app.look.p;
    let tracks = app.auto(kind).map(|a| a.tracks.as_slice()).unwrap_or(&[]);
    let first = app.first_with_picture(tracks.iter().filter_map(|t| app.lib.index_of(t)));
    let picture = first.and_then(|i| {
        let k = app.lib.songs[i].key;
        app.thumb_of(k, &app.lib.core[i].path, side, 16.0, false)
    });
    let body = column![
        cover(p, picture, side, app.look.r(16.0), 1.0),
        clip(auto_name(kind), BODY.weight(MEDIUM))
            .color(p.on)
            .width(Length::Fixed(side)),
        label(s::tracks(tracks.len()), SECONDARY, p.dim),
    ]
    .spacing(6)
    .width(Length::Fixed(side));
    let go = Message::Go(Page::Playlist(PlRef::Auto(kind)));
    row_area(container(body).padding(8))
        .hover(p.hover)
        .radius(app.look.r(20.0))
        .on_press(move |_| go.clone())
        .into()
}

fn playlist_row<'a>(app: &'a App, n: usize) -> El<'a> {
    let p = app.look.p;
    let Some(pl) = app.x.stores.playlist_list.get(n) else {
        return Space::new().into();
    };
    let songs = summary(app, pl);
    let picture = app.playlist_picture(&pl.id, &songs.first, TILE_COVER);
    let mut name = row![clip(pl.name.clone(), BODY).color(p.on)]
        .spacing(6)
        .align_y(Alignment::Center);
    if pl.include_in_smart {
        name = name.push(tip(
            icon(Icon::Mark, 15.0, p.smart, true),
            s::keep_together(),
            p,
            tooltip::Position::Bottom,
        ));
    }
    let base = container(
        row![
            cover(p, picture, TILE_COVER.0, app.look.r(TILE_COVER.1), 1.0),
            column![
                name,
                clip(tracks_and_time(songs.count, songs.ms), SECONDARY).color(p.dim)
            ]
            .width(Length::Fill),
            icon(Icon::ChevronRight, 20.0, p.dim, true),
        ]
        .spacing(12)
        .align_y(Alignment::Center),
    )
    .padding(Padding::from([0.0, 12.0]))
    .height(Length::Fixed(size::GROUP_ROW))
    .center_y(Length::Fixed(size::GROUP_ROW));
    let go = Message::Go(Page::Playlist(PlRef::User(pl.id.clone())));
    row_area(base)
        .hover(p.hover)
        .radius(app.look.r(12.0))
        .on_click(go)
        .on_context(move |at| Message::X(X::PlaylistMenu(n, at)))
        .into()
}

/// Rows of one height that are dragged into a new place.
fn draggable<'a>(
    app: &'a App,
    rows: Vec<El<'a>>,
    first: usize,
    count: usize,
    height: f32,
    ghost: Option<El<'a>>,
) -> El<'a> {
    let p = app.look.p;
    reorder(
        rows,
        first,
        count,
        height,
        |i| Message::X(X::PlDrag(PlDrag::Start(i))),
        |from, to| Message::X(X::PlDrag(PlDrag::Drop(from, to))),
        |dy| Message::X(X::PlDrag(PlDrag::Scroll(dy))),
        Message::X(X::PlDrag(PlDrag::Cancel)),
    )
    .ghost(ghost)
    .locked(app.menu.is_some())
    .lift(p.highest, p.line, app.look.r(12.0))
    .into()
}

/// The Playlists page.
pub fn page<'a>(app: &'a App, f: &Frame) -> El<'a> {
    let p = app.look.p;
    let head = super::pages::header(app, Head::new(s::tab_playlists()));
    // Four cards on one line where they fit: smaller ones in a narrow window.
    let side = if f.mode == Mode::Narrow {
        CARD_NARROW
    } else {
        CARD
    };
    let mut cards = row![].spacing(4);
    for k in AutoPlaylistKind::ALL {
        cards = cards.push(auto_card(app, k, side));
    }
    // The cards wrap onto a second line in a narrow window rather than hide off the edge.
    let cards = container(cards.wrap().vertical_spacing(4.0))
        .padding(Padding::from([4.0, 4.0]))
        .width(Length::Fill);
    let section = container(
        row![
            label(s::your_playlists(), Type::new(12.0, 16.0, MEDIUM), p.dim),
            Space::new().width(Length::Fill),
            // The phone's icon for it (FileOpen), and not the "new playlist" row's own just below.
            icon_button::<Message>(
                Icon::FileOpen,
                36.0,
                20.0,
                p.dim,
                None,
                true,
                Some(Message::M3u(M3::Import)),
                s::import_m3u(),
                p
            ),
        ]
        .align_y(Alignment::Center),
    )
    .padding(Padding {
        top: 16.0,
        right: 4.0,
        bottom: 4.0,
        left: 12.0,
    });
    let new_row = row_area(
        container(
            row![
                container(icon(Icon::PlaylistAdd, 22.0, p.on, false))
                    .center_x(Length::Fixed(TILE_COVER.0))
                    .center_y(Length::Fixed(TILE_COVER.0))
                    .style(styles::rounded(
                        if p.dark { p.cont } else { p.highest },
                        app.look.r(12.0)
                    )),
                label(s::new_playlist(), BODY, p.on),
            ]
            .spacing(12)
            .align_y(Alignment::Center),
        )
        .padding(Padding::from([0.0, 12.0]))
        .height(Length::Fixed(size::GROUP_ROW))
        .center_y(Length::Fixed(size::GROUP_ROW)),
    )
    .hover(p.hover)
    .radius(app.look.r(12.0))
    .on_press(|_| Message::X(X::NewPlaylist(Arc::from([]))));
    let mut col = column![cards, section, new_row].spacing(0);
    if app.x.stores.playlist_list.is_empty() {
        col = col.push(
            container(empty_state(p, s::playlists_empty(), "", None))
                .height(Length::Fixed(200.0))
                .width(Length::Fill),
        );
    }
    let count = app.x.stores.playlist_list.len();
    let range = vlist::uniform(
        count,
        size::GROUP_ROW,
        (app.list.scroll - ABOVE_ROWS).max(0.0),
        app.list_height().max(200.0) + ABOVE_ROWS,
        size::GROUP_ROW * 4.0,
    );
    let rows: Vec<El<'a>> = range.clone().map(|n| playlist_row(app, n)).collect();
    if count > 1 {
        let ghost = app.x.pl_drag.filter(|&d| d < count);
        let ghost = ghost.map(|d| playlist_row(app, d));
        col = col.push(draggable(
            app,
            rows,
            range.start,
            count,
            size::GROUP_ROW,
            ghost,
        ));
    } else {
        col = col.extend(rows);
    }
    let body = bar_at_end(
        scrollable(container(col).padding(Padding {
            top: 0.0,
            right: 12.0,
            bottom: 16.0,
            left: 12.0,
        }))
        .id(MAIN_LIST)
        .on_scroll(Message::Scrolled)
        .style(styles::scrollbar(p))
        .height(Length::Fill),
    );
    main_area(app, head, body, true)
}

/// A playlist's page.
pub fn playlist<'a>(app: &'a App, f: &Frame, r: &PlRef) -> El<'a> {
    let p = app.look.p;
    let songs = app.page_songs();
    let user = matches!(r, PlRef::User(_));
    let head: El<'a> = if app.picking() {
        selection_header(app)
    } else {
        let mut h = Head::new(String::new());
        h.title = None;
        h.back = true;
        if let Some((by, dir)) = app.playlist_sort() {
            h.mid = Some(sort_pill_dir(
                app,
                playlist_sort_label(by),
                by.has_direction()
                    .then_some(dir == lj_library::SongSortDirection::Descending),
            ));
        }
        h.right = vec![anchor(
            icon_button_under(
                Icon::MoreVert,
                36.0,
                20.0,
                p.on,
                None,
                true,
                Some(Message::Nothing),
                s::more(),
                p,
            ),
            App::page_menu_message,
        )
        .into()];
        super::pages::header(app, h)
    };
    let title = match r {
        PlRef::User(id) => app
            .x
            .stores
            .playlist(id)
            .map(|p| p.name.clone())
            .unwrap_or_default(),
        PlRef::Auto(k) => auto_name(*k).to_string(),
    };
    let picture = match r {
        PlRef::User(id) => app.playlist_picture(id, &songs, (hero_side(f), HERO_COVER.1)),
        PlRef::Auto(_) => hero_picture(app, f, app.first_with_picture(songs.iter().copied())),
    };
    let mut info = column![
        clip(title, ALBUM_TITLE).color(p.on),
        label(
            tracks_and_time(songs.len(), total_ms(app, &songs)),
            BODY,
            p.dim
        ),
    ];
    if !app.x.pl_gone.is_empty() {
        let remove = button(label(
            s::remove_from_playlist(),
            CAPTION.weight(MEDIUM),
            p.on,
        ))
        .padding(Padding::from([2.0, 8.0]))
        .style(styles::row_button(app.look, p.on, false, 10.0))
        .on_press(Message::X(X::RemoveGone));
        let words = label(s::playlist_missing(app.x.pl_gone.len()), CAPTION, p.dim);
        info = info.push(
            row![words, remove]
                .spacing(4)
                .align_y(Alignment::Center)
                .wrap(),
        );
    }
    if let PlRef::User(id) = r {
        if app
            .x
            .stores
            .playlist(id)
            .is_some_and(|p| p.include_in_smart)
        {
            info = info.push(
                row![
                    icon(Icon::Mark, 15.0, p.smart, true),
                    label(s::keep_together_note(), CAPTION, p.dim)
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            );
        }
    }
    info = info.push(Space::new().height(8));
    if !songs.is_empty() {
        info = info.push(hero_buttons(app, songs.clone()));
    }
    let (hero, hero_h) = hero(app, f, picture, info);
    if songs.is_empty() {
        let body = column![
            hero,
            container(empty_state(p, s::playlist_empty(), "", None)).height(Length::Fixed(160.0))
        ];
        return main_area(
            app,
            head,
            container(body).padding(Padding::from([0.0, 12.0])).into(),
            true,
        );
    }
    let rail = !app.list.sections.letters.is_empty();
    let album_w = f
        .album_column(rail)
        .then(|| (f.list_width(rail) * 0.3).round());
    // Custom order of one's own playlist: rows can be dragged (no other order has places to
    // move them between).
    if user && !app.x.pl_positions.is_empty() {
        let count = app.list.sections.count();
        let view_h = app.list_height().max(200.0);
        let range = vlist::uniform(
            count,
            size::ROW,
            (app.list.scroll - hero_h).max(0.0),
            view_h,
            size::ROW * 4.0,
        );
        let rows: Vec<El<'a>> = range
            .clone()
            .map(|n| song_row(app, n, songs[n], album_w, true))
            .collect();
        let ghost = app
            .x
            .pl_drag
            .filter(|&d| d < count)
            .map(|d| song_row(app, d, songs[d], album_w, true));
        let list = draggable(app, rows, range.start, count, size::ROW, ghost);
        let body = bar_at_end(
            scrollable(
                column![hero, list, Space::new().height(8)]
                    .width(Length::Fill)
                    .padding(Padding::from([0.0, 12.0])),
            )
            .id(MAIN_LIST)
            .on_scroll(Message::Scrolled)
            .direction(scrollable::Direction::Vertical(
                scrollable::Scrollbar::new()
                    .width(6)
                    .scroller_width(6)
                    .margin(2),
            ))
            .style(styles::scrollbar(p))
            .width(Length::Fill)
            .height(Length::Fill),
        );
        return main_area(app, head, body, true);
    }
    let offsets = app.item_offsets();
    let list = virtual_list(app, &offsets, Some((hero, hero_h)), |i| {
        item(app, i, |n, song| song_row(app, n, song, album_w, true))
    });
    // Shown A to Z it has letters to jump to.
    let body = if rail {
        list_body(app, list, true, &offsets)
    } else {
        container(list).padding(Padding::from([0.0, 12.0])).into()
    };
    main_area(app, head, body, true)
}
