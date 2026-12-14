// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The page area: the accent cloud, the header, and each page's body.

use iced::widget::{button, column, container, row, scrollable, stack, text, tooltip, Space};
use iced::{gradient, Alignment, Background, Color, Length, Padding, Radians, Rectangle};

use super::rows::{current_letter, group_row, item, song_row, virtual_list};
use super::sidebar::{page_name, search_field};
use super::El;
use crate::app::library::Item;
use crate::app::{App, MenuKind, Message, Page, HERO_COVER};
use crate::settings::ThemePref;
use crate::strings as s;
use crate::theme::styles::{self, Kind};
use crate::theme::{
    alpha, size, Shape, Type, ALBUM_TITLE, BODY, CAPTION, MEDIUM, PAGE_TITLE, SECONDARY,
};
use crate::ui::components::{
    alphabet, chip, cover, empty_state, icon_button, kbd, kind_button, label, letter_header,
    primary_key, switch, tip,
};
use crate::ui::icons::{icon, Icon};
use crate::ui::layout::{Frame, Mode};
use crate::ui::vlist::Offsets;
use crate::ui::widgets::clip::clip;
use crate::ui::widgets::row::{anchor, row as row_area};

/// The cloud: the accent fading down from the top of the page.
pub fn wash<'a>(color: Color, height: f32) -> El<'a> {
    let g = gradient::Linear::new(Radians(std::f32::consts::PI))
        .add_stop(0.0, color)
        .add_stop(1.0, alpha(color, 0.0));
    container(Space::new())
        .width(Length::Fill)
        .height(Length::Fixed(height))
        .style(move |_| container::Style {
            background: Some(Background::Gradient(g.into())),
            ..Default::default()
        })
        .into()
}

pub struct Head<'a> {
    pub title: Option<String>,
    pub back: bool,
    pub mid: Option<El<'a>>,
    pub right: Vec<El<'a>>,
    pub count: Option<String>,
    pub shuffle: bool,
}

impl<'a> Head<'a> {
    fn new(title: impl Into<String>) -> Head<'a> {
        Head {
            title: Some(title.into()),
            back: false,
            mid: None,
            right: Vec::new(),
            count: None,
            shuffle: false,
        }
    }
}

/// The page header: 64 high, title 22/28 600, then the page's controls, the count and Shuffle all.
pub fn header<'a>(app: &'a App, h: Head<'a>) -> El<'a> {
    let p = app.look.p;
    let mut r = row![].spacing(14).align_y(Alignment::Center);
    if h.back {
        r = r.push(icon_button(
            Icon::ArrowBack,
            36.0,
            20.0,
            p.on,
            None,
            true,
            Some(Message::Back),
            s::BACK,
            p,
        ));
    }
    if let Some(t) = h.title {
        r = r.push(clip(t, PAGE_TITLE).color(p.on).width(Length::Shrink));
    }
    if let Some(m) = h.mid {
        r = r.push(m);
    }
    r = r.push(Space::new().width(Length::Fill));
    for e in h.right {
        r = r.push(e);
    }
    if let Some(c) = h.count {
        r = r.push(label(c, SECONDARY, p.dim));
    }
    if h.shuffle {
        r = r.push(icon_button(
            Icon::Shuffle,
            40.0,
            20.0,
            p.on_primary,
            Some(p.primary),
            true,
            Some(Message::ShuffleAll),
            s::SHUFFLE_ALL,
            p,
        ));
    }
    container(r)
        .padding(Padding {
            top: 0.0,
            right: 20.0,
            bottom: 0.0,
            left: if h.back { 12.0 } else { 24.0 },
        })
        .height(Length::Fixed(size::HEADER))
        .center_y(Length::Fixed(size::HEADER))
        .width(Length::Fill)
        .into()
}

/// The header shown while several rows are selected.
fn selection_header<'a>(app: &'a App) -> El<'a> {
    let p = app.look.p;
    let n = app.list.sel.len();
    let more = anchor(
        icon_button(
            Icon::MoreVert,
            36.0,
            20.0,
            p.on,
            None,
            true,
            Some(Message::Nothing),
            s::MORE,
            p,
        ),
        |r| Message::Menu(MenuKind::Selection, r),
    );
    let songs = app.page_songs();
    let selected: std::sync::Arc<[usize]> = app
        .list
        .sel
        .rows()
        .filter_map(|i| songs.get(i).copied())
        .collect();
    container(
        row![
            icon_button(
                Icon::Close,
                36.0,
                20.0,
                p.on,
                None,
                true,
                Some(Message::ClearSelection),
                s::CLOSE,
                p
            ),
            container(label(
                s::tracks(n),
                Type::new(18.0, 24.0, crate::theme::SEMIBOLD),
                p.on
            ))
            .padding(Padding {
                top: 0.0,
                right: 12.0,
                bottom: 0.0,
                left: 4.0
            }),
            kind_button(
                app.look,
                Kind::Filled,
                s::PLAY,
                Some(Icon::PlayArrow),
                36.0,
                Some(Message::Act(crate::app::Act::Play(selected.clone(), 0)))
            ),
            kind_button(
                app.look,
                Kind::Tonal,
                s::ADD_TO_QUEUE,
                Some(Icon::QueueMusic),
                36.0,
                Some(Message::Act(crate::app::Act::AddToQueue(selected)))
            ),
            tip(
                kind_button::<Message>(
                    app.look,
                    Kind::Tonal,
                    s::FAVORITE,
                    Some(Icon::Favorite),
                    36.0,
                    None
                ),
                s::NOT_YET,
                p,
                tooltip::Position::Bottom
            ),
            tip(
                kind_button::<Message>(
                    app.look,
                    Kind::Tonal,
                    s::EDIT_TAGS,
                    Some(Icon::Edit),
                    36.0,
                    None
                ),
                s::NOT_YET,
                p,
                tooltip::Position::Bottom
            ),
            Space::new().width(Length::Fill),
            kind_button(
                app.look,
                Kind::Text,
                s::SELECT_ALL,
                Some(Icon::SelectAll),
                36.0,
                Some(Message::Act(crate::app::Act::SelectAll))
            ),
            more,
        ]
        .spacing(6)
        .align_y(Alignment::Center),
    )
    .padding(Padding {
        top: 0.0,
        right: 20.0,
        bottom: 0.0,
        left: 12.0,
    })
    .height(Length::Fixed(size::HEADER))
    .center_y(Length::Fixed(size::HEADER))
    .width(Length::Fill)
    .into()
}

/// The sort control: [sort icon + field] | [arrow].
fn sort_pill<'a>(app: &'a App, field: &str, descending: bool) -> El<'a> {
    let p = app.look.p;
    let open = anchor(
        button(
            container(
                row![
                    icon(Icon::Sort, 16.0, p.dim, false),
                    label(field.to_string(), Type::new(13.0, 18.0, MEDIUM), p.on)
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .center_y(Length::Fixed(32.0)),
        )
        .padding(Padding {
            top: 0.0,
            right: 10.0,
            bottom: 0.0,
            left: 12.0,
        })
        .height(Length::Fixed(32.0))
        .style(styles::row_button(app.look, p.on, false, 16.0))
        .on_press(Message::Nothing),
        |r: Rectangle| Message::Menu(MenuKind::Sort, r),
    );
    let arrow = button(
        container(icon(
            if descending {
                Icon::ArrowDownward
            } else {
                Icon::ArrowUpward
            },
            16.0,
            p.on,
            false,
        ))
        .center_x(Length::Fixed(34.0))
        .center_y(Length::Fixed(32.0)),
    )
    .padding(0)
    .style(styles::row_button(app.look, p.on, false, 16.0))
    .on_press(Message::ToggleSortDir);
    let divider = container(Space::new())
        .width(Length::Fixed(1.0))
        .height(Length::Fixed(16.0))
        .style(styles::line(p.line));
    container(
        row![
            open,
            divider,
            tip(arrow, s::REVERSE_ORDER, p, tooltip::Position::Bottom)
        ]
        .align_y(Alignment::Center),
    )
    .height(Length::Fixed(34.0))
    .center_y(Length::Fixed(34.0))
    .style(styles::outlined_box(Color::TRANSPARENT, p.line, 17.0))
    .into()
}

/// The page with its cloud behind the header.
fn main_area<'a>(app: &'a App, head: El<'a>, body: El<'a>, wash_on: bool) -> El<'a> {
    let col = column![head, body].width(Length::Fill).height(Length::Fill);
    if !wash_on {
        return col.into();
    }
    let paints = app.paints();
    stack![wash(paints.cloud, size::CLOUD), col]
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

/// A list body: rows with the list padding and, when there are letters, the alphabet strip.
fn list_body<'a>(app: &'a App, list: El<'a>, rail: bool, offsets: &Offsets) -> El<'a> {
    let mut r = row![container(list)
        .padding(Padding {
            top: 0.0,
            right: 4.0,
            bottom: 0.0,
            left: 12.0
        })
        .width(Length::Fill)];
    if rail && !app.list.sections.letters.is_empty() {
        let letters = &app.list.sections.letters;
        let cur = current_letter(app, offsets);
        r = r.push(
            container(alphabet(
                app.look.p,
                letters,
                cur,
                app.list_height(),
                Message::Jump,
            ))
            .width(Length::Fixed(size::ALPHABET))
            .height(Length::Fill)
            .center_y(Length::Fill),
        );
    }
    r.height(Length::Fill).into()
}

pub fn view<'a>(app: &'a App, f: &Frame) -> El<'a> {
    let empty_library = app.lib.songs.is_empty();
    let body = match &app.page {
        Page::Tracks | Page::Albums | Page::Artists | Page::Genres if empty_library => {
            library_empty(app, f)
        }
        Page::Tracks => tracks(app, f),
        Page::Albums => albums(app, f),
        Page::Artists | Page::Genres => groups(app),
        Page::Album(key) => album_page(app, f, key),
        Page::Artist(_) | Page::Genre(_) => group_page(app, f),
        Page::Search => search(app, f),
        Page::Settings => settings(app),
        other => placeholder(app, other),
    };
    container(body)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

fn track_head<'a>(app: &'a App, title: String, count: String, back: bool, sort: bool) -> El<'a> {
    if app.list.sel.len() > 1 {
        return selection_header(app);
    }
    let mut h = Head::new(title);
    h.back = back;
    h.count = Some(count);
    h.shuffle = app.list.sections.count() > 0;
    if sort {
        let label = match app.track_sort.0 {
            lj_library::SongSort::Title => s::SORT_TITLE,
            lj_library::SongSort::Artist => s::SORT_ARTIST,
            lj_library::SongSort::Recent => s::SORT_DATE_ADDED,
            lj_library::SongSort::Modified => s::SORT_DATE_MODIFIED,
        };
        h.mid = Some(sort_pill(
            app,
            label,
            app.track_sort.1 == lj_library::SongSortDirection::Descending,
        ));
    }
    header(app, h)
}

fn tracks<'a>(app: &'a App, f: &Frame) -> El<'a> {
    let head = track_head(
        app,
        s::TAB_TRACKS.to_string(),
        s::tracks(app.lib.songs.len()),
        false,
        true,
    );
    let rail = true;
    let album_w = f
        .album_column(rail)
        .then(|| (f.list_width(rail) * 0.3).round());
    let offsets = app.item_offsets();
    let list = virtual_list(app, &offsets, None, |i| {
        item(app, i, |n, song| song_row(app, n, song, album_w, true))
    });
    main_area(app, head, list_body(app, list, rail, &offsets), true)
}

/// The Albums grid: rows of cards under letter dividers.
pub enum GridItem {
    Header(String),
    Row(Vec<usize>),
}

pub struct Grid {
    pub items: Vec<GridItem>,
    pub offsets: Offsets,
    pub letters: Vec<(String, usize)>,
    pub cell: f32,
}

pub fn album_grid(app: &App) -> Grid {
    let f = app.frame();
    let cols = f.album_columns(true).max(1);
    let width = f.list_width(true);
    let cell = ((width - 4.0 * (cols as f32 - 1.0)) / cols as f32).max(80.0);
    let card_h = cell + 8.0 + 18.0 + 20.0;
    let mut items = Vec::new();
    let mut letters = Vec::new();
    let mut buf: Vec<usize> = Vec::new();
    let flush = |buf: &mut Vec<usize>, items: &mut Vec<GridItem>| {
        if !buf.is_empty() {
            items.push(GridItem::Row(std::mem::take(buf)));
        }
    };
    for it in &app.list.sections.items {
        match it {
            Item::Header(l) => {
                flush(&mut buf, &mut items);
                letters.push((l.clone(), items.len()));
                items.push(GridItem::Header(l.clone()));
            }
            Item::Row(_, a) => {
                buf.push(*a);
                if buf.len() == cols {
                    flush(&mut buf, &mut items);
                }
            }
        }
    }
    flush(&mut buf, &mut items);
    let offsets = Offsets::new(items.iter().map(|i| match i {
        GridItem::Header(_) => size::LETTER,
        GridItem::Row(_) => card_h + 4.0,
    }));
    Grid {
        items,
        offsets,
        letters,
        cell,
    }
}

fn album_sub(app: &App, a: usize) -> String {
    let album = &app.lib.catalog.albums[a];
    let artist = album
        .artist
        .clone()
        .unwrap_or_else(|| s::UNKNOWN_ARTIST.to_string());
    match lj_library::catalog::release_year(&album.tracks) {
        Some(y) => format!("{artist} \u{b7} {y}"),
        None => artist,
    }
}

fn albums<'a>(app: &'a App, f: &Frame) -> El<'a> {
    let p = app.look.p;
    let label_s = match app.album_sort.0 {
        lj_library::AlbumSort::Title => s::SORT_TITLE,
        lj_library::AlbumSort::Artist => s::SORT_ARTIST,
        lj_library::AlbumSort::Year => s::SORT_YEAR,
        lj_library::AlbumSort::Recent => s::SORT_RECENT,
    };
    let mut h = Head::new(s::TAB_ALBUMS);
    h.mid = Some(sort_pill(
        app,
        label_s,
        app.album_sort.1 == lj_library::SongSortDirection::Descending,
    ));
    h.count = Some(s::albums(app.lib.catalog.albums.len()));
    h.shuffle = true;
    let head = header(app, h);
    let grid = album_grid(app);
    let cell = grid.cell;
    let side = (cell - 16.0).max(40.0);
    // Covers come in steps of 32 px so a window being resized does not decode every width.
    let thumb_side = ((side / 32.0).ceil() * 32.0).min(512.0);
    let list = virtual_list(app, &grid.offsets, None, |i| match &grid.items[i] {
        GridItem::Header(l) => letter_header(p, l),
        GridItem::Row(albums) => {
            let mut r = row![].spacing(4);
            for &a in albums {
                let album = &app.lib.catalog.albums[a];
                let first = album.tracks.first().and_then(|t| app.lib.index_of(t));
                let picture = first.and_then(|song| {
                    let key = app.lib.songs[song].key;
                    app.thumb_of(key, &app.lib.core[song].path, thumb_side, 16.0, false)
                });
                let title = album
                    .title
                    .clone()
                    .unwrap_or_else(|| s::UNKNOWN_ALBUM.to_string());
                let card = container(
                    column![
                        cover(p, picture, side, app.look.r(16.0), 1.0),
                        Space::new().height(8),
                        clip(title, BODY).color(p.on),
                        clip(album_sub(app, a), SECONDARY).color(p.dim),
                    ]
                    .width(Length::Fixed(side)),
                )
                .padding(8);
                let key = album.key.clone();
                r = r.push(
                    row_area(card)
                        .hover(p.hover)
                        .radius(app.look.r(16.0))
                        .on_press(move |_| Message::Go(Page::Album(key.clone()))),
                );
            }
            container(r)
                .padding(Padding {
                    top: 0.0,
                    right: 0.0,
                    bottom: 4.0,
                    left: 0.0,
                })
                .into()
        }
    });
    let _ = f;
    // The alphabet strip for the grid jumps to grid items.
    let mut body = row![container(list)
        .padding(Padding {
            top: 0.0,
            right: 4.0,
            bottom: 0.0,
            left: 12.0
        })
        .width(Length::Fill)];
    if !grid.letters.is_empty() {
        let at = grid.offsets.at(app.list.scroll + 1.0);
        let cur = grid
            .letters
            .iter()
            .rev()
            .find(|(_, i)| *i <= at)
            .map(|(l, _)| l.as_str());
        body = body.push(
            container(alphabet(
                p,
                &grid.letters,
                cur,
                app.list_height(),
                Message::Jump,
            ))
            .width(Length::Fixed(size::ALPHABET))
            .height(Length::Fill)
            .center_y(Length::Fill),
        );
    }
    main_area(app, head, body.height(Length::Fill).into(), true)
}

fn groups<'a>(app: &'a App) -> El<'a> {
    let artists = app.page == Page::Artists;
    let mut h = Head::new(if artists {
        s::TAB_ARTISTS
    } else {
        s::TAB_GENRES
    });
    let p = app.look.p;
    h.mid = Some(
        container(
            row![
                icon(Icon::Sort, 16.0, p.dim, false),
                label(s::NAME, Type::new(13.0, 18.0, MEDIUM), p.on),
                icon(Icon::ArrowUpward, 16.0, p.on, false)
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        )
        .padding(Padding::from([0.0, 12.0]))
        .height(Length::Fixed(34.0))
        .center_y(Length::Fixed(34.0))
        .style(styles::outlined_box(Color::TRANSPARENT, p.line, 17.0))
        .into(),
    );
    h.count = Some(if artists {
        s::artists(app.lib.catalog.artists.len())
    } else {
        s::genres(app.lib.catalog.genres.len())
    });
    h.shuffle = true;
    let head = header(app, h);
    let offsets = app.item_offsets();
    let list = virtual_list(app, &offsets, None, |i| {
        item(app, i, |n, g| {
            if artists {
                let a = &app.lib.catalog.artists[g];
                let name = a
                    .name
                    .clone()
                    .unwrap_or_else(|| s::UNKNOWN_ARTIST.to_string());
                let sub = format!(
                    "{} \u{2022} {}",
                    s::tracks(a.tracks.len()),
                    s::albums(a.album_count)
                );
                let first = a.tracks.first().and_then(|t| app.lib.index_of(t));
                group_row(app, n, name, sub, first, Message::Go(Page::Artist(g)))
            } else {
                let x = &app.lib.catalog.genres[g];
                let name = x
                    .name
                    .clone()
                    .unwrap_or_else(|| s::UNKNOWN_GENRE.to_string());
                let first = x.tracks.first().and_then(|t| app.lib.index_of(t));
                group_row(
                    app,
                    n,
                    name,
                    s::tracks(x.tracks.len()),
                    first,
                    Message::Go(Page::Genre(g)),
                )
            }
        })
    });
    main_area(app, head, list_body(app, list, true, &offsets), true)
}

fn album_page<'a>(app: &'a App, f: &Frame, key: &str) -> El<'a> {
    let p = app.look.p;
    let Some(&a) = app.lib.album_index.get(key) else {
        return placeholder(app, &Page::Albums);
    };
    let album = &app.lib.catalog.albums[a];
    let head: El<'a> = if app.list.sel.len() > 1 {
        selection_header(app)
    } else {
        let more = anchor(
            icon_button(
                Icon::MoreVert,
                36.0,
                20.0,
                p.on,
                None,
                true,
                Some(Message::Nothing),
                s::MORE,
                p,
            ),
            |r| Message::Menu(MenuKind::Album, r),
        );
        let mut h = Head::new(String::new());
        h.title = None;
        h.back = true;
        h.right = vec![more.into()];
        header(app, h)
    };
    let narrow = f.mode == Mode::Narrow;
    let side = if narrow { 132.0 } else { HERO_COVER.0 };
    let first = album.tracks.first().and_then(|t| app.lib.index_of(t));
    let picture = first.and_then(|song| {
        let k = app.lib.songs[song].key;
        app.thumb_of(k, &app.lib.core[song].path, side, HERO_COVER.1, false)
    });
    let title = album
        .title
        .clone()
        .unwrap_or_else(|| s::UNKNOWN_ALBUM.to_string());
    let artist = album
        .artist
        .clone()
        .unwrap_or_else(|| s::UNKNOWN_ARTIST.to_string());
    let artist_index = album
        .artist
        .as_ref()
        .and_then(|n| app.lib.artist_index.get(n).copied());
    let artist_link: El<'a> = match artist_index {
        Some(i) => button(
            text(artist)
                .size(14)
                .line_height(text::LineHeight::Absolute(20.0.into()))
                .color(p.dim),
        )
        .padding(0)
        .style(styles::bare(p.dim))
        .on_press(Message::Go(Page::Artist(i)))
        .into(),
        None => label(artist, BODY, p.dim),
    };
    let mut facts = String::new();
    if let Some(y) = lj_library::catalog::release_year(&album.tracks) {
        facts.push_str(&format!(" \u{b7} {y}"));
    }
    facts.push_str(&format!(" \u{b7} {}", s::tracks(album.tracks.len())));
    let songs = app.page_songs();
    let hero = container(
        row![
            cover(p, picture, side, app.look.r(HERO_COVER.1), 1.0),
            column![
                clip(title, ALBUM_TITLE).color(p.on),
                row![artist_link, label(facts, BODY, p.dim)].align_y(Alignment::Center),
                Space::new().height(8),
                hero_buttons(app, songs),
            ]
            .spacing(6)
            .width(Length::Fill),
        ]
        .spacing(24)
        .align_y(Alignment::End),
    )
    .padding(Padding {
        top: 4.0,
        right: 12.0,
        bottom: 20.0,
        left: 12.0,
    })
    .height(Length::Fixed(side + 24.0));
    let offsets = app.item_offsets();
    let list = virtual_list(app, &offsets, Some((hero.into(), side + 24.0)), |i| {
        item(app, i, |n, song| song_row(app, n, song, None, false))
    });
    main_area(
        app,
        head,
        container(list).padding(Padding::from([0.0, 12.0])).into(),
        true,
    )
}

fn hero_buttons<'a>(app: &'a App, songs: std::sync::Arc<[usize]>) -> El<'a> {
    let p = app.look.p;
    let smart = tip(
        container(icon(Icon::Mark, 24.0, alpha(p.smart, 0.38), true))
            .center_x(Length::Fixed(44.0))
            .center_y(Length::Fixed(44.0))
            .style(styles::rounded(p.highest, 22.0)),
        s::MODE_SMART_SOON,
        p,
        tooltip::Position::Bottom,
    );
    row![
        icon_button(
            Icon::Shuffle,
            44.0,
            22.0,
            p.on,
            Some(p.highest),
            true,
            Some(Message::Act(crate::app::Act::Shuffle(songs.clone()))),
            s::SHUFFLE,
            p
        ),
        icon_button(
            Icon::PlayArrow,
            52.0,
            28.0,
            p.on_primary,
            Some(p.primary),
            true,
            Some(Message::Act(crate::app::Act::Play(songs, 0))),
            s::PLAY,
            p
        ),
        smart,
    ]
    .spacing(12)
    .align_y(Alignment::Center)
    .into()
}

fn group_page<'a>(app: &'a App, f: &Frame) -> El<'a> {
    let (name, count) = match &app.page {
        Page::Artist(i) => app
            .lib
            .catalog
            .artists
            .get(*i)
            .map(|a| {
                (
                    a.name
                        .clone()
                        .unwrap_or_else(|| s::UNKNOWN_ARTIST.to_string()),
                    a.tracks.len(),
                )
            })
            .unwrap_or_default(),
        Page::Genre(i) => app
            .lib
            .catalog
            .genres
            .get(*i)
            .map(|g| {
                (
                    g.name
                        .clone()
                        .unwrap_or_else(|| s::UNKNOWN_GENRE.to_string()),
                    g.tracks.len(),
                )
            })
            .unwrap_or_default(),
        _ => Default::default(),
    };
    let head = track_head(app, name, s::tracks(count), true, false);
    let album_w = f
        .album_column(false)
        .then(|| (f.list_width(false) * 0.3).round());
    let offsets = app.item_offsets();
    let list = virtual_list(app, &offsets, None, |i| {
        item(app, i, |n, song| song_row(app, n, song, album_w, true))
    });
    main_area(app, head, list_body(app, list, false, &offsets), true)
}

fn search<'a>(app: &'a App, f: &Frame) -> El<'a> {
    let p = app.look.p;
    let head: El<'a> = if app.list.sel.len() > 1 {
        selection_header(app)
    } else if f.mode == Mode::Narrow {
        container(search_field(app))
            .padding(Padding::from([0.0, 16.0]))
            .height(Length::Fixed(size::HEADER))
            .center_y(Length::Fixed(size::HEADER))
            .into()
    } else {
        header(app, Head::new(s::SEARCH))
    };
    let q = app.search.trim();
    if q.is_empty() {
        let body =
            container(label(s::search_hint(app.lib.songs.len()), BODY, p.dim)).padding(Padding {
                top: 4.0,
                right: 12.0,
                bottom: 0.0,
                left: 24.0,
            });
        return main_area(app, head, body.into(), false);
    }
    if app.list.sections.count() == 0 {
        return main_area(
            app,
            head,
            empty_state(p, &s::search_none(q), "", None),
            false,
        );
    }
    let caption = container(label(
        s::search_count(app.list.sections.count()),
        CAPTION,
        p.dim,
    ))
    .padding(Padding::from([0.0, 14.0]))
    .height(Length::Fixed(28.0))
    .center_y(Length::Fixed(28.0));
    let album_w = f
        .album_column(false)
        .then(|| (f.list_width(false) * 0.3).round());
    let offsets = app.item_offsets();
    let list = virtual_list(app, &offsets, Some((caption.into(), 28.0)), |i| {
        item(app, i, |n, song| song_row(app, n, song, album_w, true))
    });
    main_area(app, head, list_body(app, list, false, &offsets), true)
}

fn library_empty<'a>(app: &'a App, f: &Frame) -> El<'a> {
    let p = app.look.p;
    let head = header(app, Head::new(page_name(&app.page)));
    let _ = f;
    let body: El<'a> = match &app.scanning {
        Some(progress) => empty_state(
            p,
            s::READING_LIBRARY,
            &s::scan_progress(progress.done, progress.found),
            None,
        ),
        None => {
            let action = row![
                kind_button(
                    app.look,
                    Kind::Filled,
                    s::ADD_FOLDER,
                    Some(Icon::CreateNewFolder),
                    40.0,
                    Some(Message::AddFolder)
                ),
                kbd(p, &format!("{} O", primary_key())),
            ]
            .spacing(10)
            .align_y(Alignment::Center);
            empty_state(p, s::LIBRARY_EMPTY, s::ADD_FOLDER_HINT, Some(action.into()))
        }
    };
    main_area(app, head, body, false)
}

fn placeholder<'a>(app: &'a App, page: &Page) -> El<'a> {
    let p = app.look.p;
    let head = header(app, Head::new(page_name(page)));
    let line = match page {
        Page::ForYou => s::FOR_YOU_SOON,
        Page::Map => s::MAP_SOON,
        Page::Playlists => s::PLAYLISTS_SOON,
        Page::Folders => s::FOLDERS_SOON,
        Page::Statistics => s::STATISTICS_SOON,
        _ => "",
    };
    let body = column![
        Space::new().height(Length::Fill),
        container(icon(
            crate::views::sidebar::page_icon(page),
            40.0,
            p.dim,
            false
        ))
        .center_x(Length::Fill),
        Space::new().height(16),
        container(empty_state(p, line, s::SOON, None))
            .height(Length::Shrink)
            .center_x(Length::Fill),
        Space::new().height(Length::FillPortion(2)),
    ];
    main_area(app, head, body.into(), false)
}

fn card<'a>(app: &'a App, title: &str, inner: El<'a>) -> El<'a> {
    let p = app.look.p;
    container(
        column![
            label(title.to_uppercase(), Type::new(12.0, 16.0, MEDIUM), p.dim),
            inner
        ]
        .spacing(12),
    )
    .padding(18)
    .width(Length::Fill)
    .style(styles::rounded(p.cont, app.look.r(16.0)))
    .into()
}

fn setting_row<'a>(app: &'a App, title: &str, sub: &str, control: El<'a>) -> El<'a> {
    let p = app.look.p;
    let mut words = column![label(title.to_string(), BODY, p.on)];
    if !sub.is_empty() {
        words = words.push(
            text(sub.to_string())
                .size(13)
                .line_height(text::LineHeight::Absolute(18.0.into()))
                .color(p.dim),
        );
    }
    container(
        row![words.width(Length::Fill), control]
            .spacing(16)
            .align_y(Alignment::Center),
    )
    .height(Length::Shrink)
    .padding(Padding::from([4.0, 0.0]))
    .into()
}

fn settings<'a>(app: &'a App) -> El<'a> {
    let p = app.look.p;
    let look = app.look;
    let theme = app.settings.theme;
    let shape = Shape::from_name(&app.settings.shape).unwrap_or_default();
    let theme_chips = row![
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
    ]
    .spacing(8);
    let shape_chips = row![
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
    ]
    .spacing(8);
    let mut theme_col = column![label(s::THEME, SECONDARY, p.on), theme_chips].spacing(10);
    if theme == ThemePref::System && app.system_dark.is_none() {
        theme_col = theme_col.push(text(s::THEME_SYSTEM_UNKNOWN).size(13).color(p.dim));
    }
    let appearance = card(
        app,
        s::APPEARANCE,
        column![
            theme_col,
            column![
                label(s::SHAPE, SECONDARY, p.on),
                shape_chips,
                text(s::SHAPE_NOTE).size(13).color(p.dim)
            ]
            .spacing(10),
            setting_row(
                app,
                s::REMAINING_TIME,
                "",
                switch(look, app.settings.time_remaining, Message::ToggleRemaining)
            ),
        ]
        .spacing(16)
        .into(),
    );
    let mut folders = column![].spacing(4);
    for folder in app.library.folders() {
        folders = folders.push(
            row![
                icon(Icon::Folder, 20.0, p.dim, false),
                clip(folder.display().to_string(), BODY).color(p.on)
            ]
            .spacing(12)
            .align_y(Alignment::Center),
        );
    }
    let scan_words = match &app.scanning {
        Some(pr) => s::scan_progress(pr.done, pr.found),
        None => s::tracks(app.lib.songs.len()),
    };
    let library = card(
        app,
        s::LIBRARY,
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
        ]
        .spacing(12)
        .into(),
    );
    let head = header(app, Head::new(s::TAB_SETTINGS));
    let body = scrollable(
        container(column![appearance, library].spacing(12).max_width(640)).padding(Padding {
            top: 4.0,
            right: 16.0,
            bottom: 24.0,
            left: 24.0,
        }),
    )
    .style(styles::scrollbar(p))
    .height(Length::Fill);
    main_area(app, head, body.into(), false)
}
