// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The page area: the accent cloud, the header, and each page's body.

use iced::widget::{button, column, container, row, scrollable, text, tooltip, Space};
use iced::{Alignment, Color, Length, Padding, Rectangle};

use super::rows::{current_letter, group_row, item, song_row, virtual_list};
use super::sidebar::{page_name, search_field};
use super::El;
use crate::app::extra::X;
use crate::app::library::Item;
use crate::app::{App, MenuKind, Message, Page, HERO_COVER};
use crate::strings as s;
use crate::theme::styles::{self, Kind};
use crate::theme::{alpha, size, Type, ALBUM_TITLE, BODY, CAPTION, MEDIUM, PAGE_TITLE, SECONDARY};
use crate::ui::components::{
    alphabet, cover, empty_state, icon_button, icon_button_under, kbd, kind_button,
    kind_button_width, label, letter_header, para, primary_key, tip,
};
use crate::ui::icons::{icon, Icon};
use crate::ui::layout::{Frame, Mode};
use crate::ui::vlist::Offsets;
use crate::ui::widgets::clip::{clip, width_of};
use crate::ui::widgets::mirror::bar_at_end;
use crate::ui::widgets::row::{anchor, row as row_area};
use crate::ui::widgets::wash::wash;

pub struct Head<'a> {
    pub title: Option<String>,
    pub back: bool,
    pub mid: Option<Sort<'a>>,
    /// The controls at the end, each with its width.
    pub right: Vec<(El<'a>, f32)>,
    pub count: Option<String>,
    pub shuffle: bool,
}

/// A list's sort control, each form with its width.
pub struct Sort<'a> {
    whole: (El<'a>, f32),
    /// Without the field's words, for a header with no room for them.
    short: Option<(El<'a>, f32)>,
}

/// A page's name cut to less than this says nothing: it is left out.
const LEAST_TITLE: f32 = 32.0;

impl<'a> Head<'a> {
    pub(super) fn new(title: impl Into<String>) -> Head<'a> {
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
    let content = app.frame().page_width();
    let left = if h.back { 12.0 } else { 24.0 };
    let back = if h.back { 36.0 + 14.0 } else { 0.0 };
    let shuffle = if h.shuffle { 14.0 + 40.0 } else { 0.0 };
    let right: f32 = h.right.iter().map(|(_, w)| 14.0 + w).sum();
    // What the name, the sort control and the count have between them, each part 14 from the next;
    // lines take whole pixels, which is what the last 2 are for.
    let mut room = content - left - 20.0 - back - shuffle - right - 14.0 - 2.0;
    // Where even the name's going leaves the sort control too little, its field is in the tooltip.
    let mid = h.mid.map(|m| match m.short {
        Some(short) if room < m.whole.1 => short,
        _ => m.whole,
    });
    if let Some((_, w)) = &mid {
        room -= w + 14.0;
    }
    let mut count = h.count;
    let mut most = 0.0;
    // Too little for the name and the count: the count goes first, then the name, and never a
    // control.
    let title = h.title.filter(|t| {
        let whole = width_of(t, PAGE_TITLE);
        let mut beside = (count.as_ref()).map_or(0.0, |c| 14.0 + width_of(c, SECONDARY));
        if room - beside < whole {
            count = None;
            beside = 0.0;
        }
        most = room - beside;
        most >= whole.min(LEAST_TITLE)
    });
    let mut r = row![].spacing(14).align_y(Alignment::Center);
    if h.back {
        r = r.push(icon_button_under(
            Icon::ArrowBack,
            36.0,
            20.0,
            p.on,
            None,
            true,
            Some(Message::Back),
            s::back(),
            p,
        ));
    }
    if let Some(t) = title {
        r = r
            .push(container(clip(t, PAGE_TITLE).color(p.on).width(Length::Shrink)).max_width(most));
    }
    if let Some((m, _)) = mid {
        r = r.push(m);
    }
    r = r.push(Space::new().width(Length::Fill));
    for (e, _) in h.right {
        r = r.push(e);
    }
    if let Some(c) = count {
        r = r.push(label(c, SECONDARY, p.dim));
    }
    if h.shuffle {
        r = r.push(icon_button_under(
            Icon::Shuffle,
            40.0,
            20.0,
            p.on_control,
            Some(p.control),
            true,
            Some(Message::ShuffleAll),
            s::shuffle_all(),
            p,
        ));
    }
    container(r)
        .padding(Padding {
            top: 0.0,
            right: 20.0,
            bottom: 0.0,
            left,
        })
        .height(Length::Fixed(size::HEADER))
        .center_y(Length::Fixed(size::HEADER))
        .width(Length::Fill)
        .into()
}

/// The header shown while several rows, or whole albums and the like, are selected.
pub(super) fn selection_header<'a>(app: &'a App) -> El<'a> {
    let p = app.look.p;
    let more = anchor(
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
        |r| Message::Menu(MenuKind::Selection, r),
    );
    let selected = app.list.picked.1.clone();
    let title = Type::new(18.0, 24.0, crate::theme::SEMIBOLD);
    // Close, the words' own padding, the menu, the header's padding and the gaps.
    let page = app.frame().page_width();
    let fixed = 12.0 + 36.0 + 16.0 + 36.0 + 20.0 + 4.0 * 6.0;
    let all = kind_button_width(Kind::Text, s::select_all(), true);
    let fits = |words: &str| fixed + width_of(words, title) + all + 2.0 <= page;
    // With too little room the groups are not counted, then "Select all" is its icon alone.
    let mut words = app.picked_words();
    if !fits(&words) {
        words = s::tracks(selected.len());
    }
    let named = fits(&words);
    let most = (page - fixed - if named { all } else { 36.0 }).max(0.0);
    let hearted = !selected.is_empty()
        && (selected.iter()).all(|&i| app.x.stores.is_favorite(&app.lib.core[i].id.0));
    let heart = if hearted {
        s::unfavorite()
    } else {
        s::favorite()
    };
    let songs = || selected.clone();
    let buttons = [
        (
            s::play(),
            Icon::PlayArrow,
            Message::Act(crate::app::Act::Play(songs(), 0)),
        ),
        (
            s::add_to_queue(),
            Icon::QueueMusic,
            Message::Act(crate::app::Act::AddToQueue(songs())),
        ),
        (heart, Icon::Favorite, Message::X(X::Favorite(songs()))),
        (s::edit_tags(), Icon::Edit, Message::X(X::EditTags(songs()))),
    ];
    // The buttons there is room for; the menu has them all.
    let wide = |words: &str| 58.0 + 6.0 + width_of(words, Type::new(13.0, 18.0, MEDIUM));
    let mut room = app.frame().content
        - (12.0 + 36.0 + 6.0 + 16.0 + width_of(&words, title) + 6.0)
        - (wide(s::select_all()) + 36.0 + 20.0);
    let shown: El<'a> = if width_of(&words, title) <= most {
        label(words, title, p.on)
    } else {
        clip(words, title).color(p.on).width(Length::Shrink).into()
    };
    let mut row = row![
        icon_button_under(
            Icon::Close,
            36.0,
            20.0,
            p.on,
            None,
            true,
            Some(Message::ClearSelection),
            s::close(),
            p
        ),
        container(shown).max_width(most + 16.0).padding(Padding {
            top: 0.0,
            right: 12.0,
            bottom: 0.0,
            left: 4.0
        }),
    ];
    for (n, (words, glyph, press)) in buttons.into_iter().enumerate() {
        room -= wide(words);
        if room < 0.0 {
            break;
        }
        let kind = if n == 0 { Kind::Filled } else { Kind::Tonal };
        row = row.push(kind_button(
            app.look,
            kind,
            words,
            Some(glyph),
            36.0,
            Some(press),
        ));
    }
    let press = Some(Message::Act(crate::app::Act::SelectAll));
    let select_all = if named {
        kind_button(
            app.look,
            Kind::Text,
            s::select_all(),
            Some(Icon::SelectAll),
            36.0,
            press,
        )
    } else {
        icon_button_under(
            Icon::SelectAll,
            36.0,
            20.0,
            p.on,
            None,
            true,
            press,
            s::select_all(),
            p,
        )
    };
    container(
        row.push(Space::new().width(Length::Fill))
            .push(select_all)
            .push(more)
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

/// The letters of the sort control.
const PILL: Type = Type::new(13.0, 18.0, MEDIUM);

/// The sort control: [sort icon + field] | [arrow].
pub(super) fn sort_pill<'a>(app: &'a App, field: &str, descending: bool) -> Sort<'a> {
    sort_pill_dir(app, field, Some(descending))
}

/// The sort control of a list that only names order: a press turns it round.
fn name_pill<'a>(app: &'a App, descending: bool) -> Sort<'a> {
    let p = app.look.p;
    let arrow = if descending {
        Icon::ArrowDownward
    } else {
        Icon::ArrowUpward
    };
    let inside = row![
        icon(Icon::Sort, 16.0, p.dim, false),
        label(s::name(), PILL, p.on),
        icon(arrow, 16.0, p.on, false)
    ]
    .spacing(6)
    .align_y(Alignment::Center);
    let press = button(container(inside).center_y(Length::Fixed(32.0)))
        .padding(Padding::from([0.0, 12.0]))
        .height(Length::Fixed(32.0))
        .style(styles::row_button(app.look, p.on, false, 16.0))
        .on_press(Message::ToggleSortDir);
    let press = tip(press, s::reverse_order(), p, tooltip::Position::Bottom);
    let pill = container(press)
        .height(Length::Fixed(34.0))
        .center_y(Length::Fixed(34.0))
        .style(styles::outlined_box(Color::TRANSPARENT, p.line, 17.0));
    let icons = 2.0 * (12.0 + 16.0 + 6.0);
    Sort {
        whole: (pill.into(), icons + width_of(s::name(), PILL)),
        short: None,
    }
}

/// The sort control; without a direction (`None`: Custom order) there is no arrow to press.
pub(super) fn sort_pill_dir<'a>(app: &'a App, field: &str, descending: Option<bool>) -> Sort<'a> {
    Sort {
        whole: field_pill(app, field, descending, true),
        short: Some(field_pill(app, field, descending, false)),
    }
}

/// The sort control and its width, with the field's words or with them in a tooltip.
fn field_pill<'a>(
    app: &'a App,
    field: &str,
    descending: Option<bool>,
    words: bool,
) -> (El<'a>, f32) {
    let p = app.look.p;
    let mut inside = row![icon(Icon::Sort, 16.0, p.dim, false)]
        .spacing(6)
        .align_y(Alignment::Center);
    let mut width = 12.0 + 16.0 + 10.0;
    if words {
        inside = inside.push(label(field.to_string(), PILL, p.on));
        width += 6.0 + width_of(field, PILL);
    }
    let open = anchor(
        button(container(inside).center_y(Length::Fixed(32.0)))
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
    let open: El<'a> = if words {
        open.into()
    } else {
        tip(open, field, p, tooltip::Position::Bottom)
    };
    let Some(descending) = descending else {
        let pill = container(open)
            .height(Length::Fixed(34.0))
            .center_y(Length::Fixed(34.0))
            .style(styles::outlined_box(Color::TRANSPARENT, p.line, 17.0));
        return (pill.into(), width);
    };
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
    let pill = container(
        row![
            open,
            divider,
            tip(arrow, s::reverse_order(), p, tooltip::Position::Bottom)
        ]
        .align_y(Alignment::Center),
    )
    .height(Length::Fixed(34.0))
    .center_y(Length::Fixed(34.0))
    .style(styles::outlined_box(Color::TRANSPARENT, p.line, 17.0));
    (pill.into(), width + 1.0 + 34.0)
}

/// The page with its cloud behind the header.
pub(super) fn main_area<'a>(app: &'a App, head: El<'a>, body: El<'a>, wash_on: bool) -> El<'a> {
    // The cloud starts at the window's top, under the title bar where one lies over the window.
    let col = super::below_bar(app.frame().top, column![head, body])
        .width(Length::Fill)
        .height(Length::Fill);
    if !wash_on {
        return col.into();
    }
    wash(app.paints().cloud, size::CLOUD, app.scale, col).into()
}

/// A list body: rows with the list padding and, when there are letters, the alphabet strip.
pub(super) fn list_body<'a>(app: &'a App, list: El<'a>, rail: bool, offsets: &Offsets) -> El<'a> {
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
        Page::Settings => super::settings::view(app, f),
        Page::Playlists => super::playlists::page(app, f),
        Page::Playlist(r) => super::playlists::playlist(app, f, r),
        Page::Folders | Page::Folder(_) if empty_library => library_empty(app, f),
        Page::Folders | Page::Folder(_) => super::folders::view(app, f),
        Page::Statistics => super::stats::view(app, f),
        Page::ForYou if empty_library => library_empty(app, f),
        Page::ForYou => super::foryou::view(app, f),
        Page::Mix(_) => super::foryou::mix(app, f),
        Page::Map if empty_library => library_empty(app, f),
        Page::Map => super::map::view(app, f),
    };
    container(body)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

pub(super) fn track_head<'a>(
    app: &'a App,
    title: String,
    count: String,
    back: bool,
    sort: bool,
) -> El<'a> {
    if app.picking() {
        return selection_header(app);
    }
    let mut h = Head::new(title);
    h.back = back;
    h.count = Some(count);
    h.shuffle = app.list.sections.count() > 0;
    if sort {
        let label = match app.track_sort.0 {
            lj_library::SongSort::Title => s::sort_title(),
            lj_library::SongSort::Artist => s::sort_artist(),
            lj_library::SongSort::Recent => s::sort_date_added(),
            lj_library::SongSort::Modified => s::sort_date_modified(),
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
        s::tab_tracks().to_string(),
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
    /// Albums, each with its place on the page.
    Row(Vec<(usize, usize)>),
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
    let mut buf: Vec<(usize, usize)> = Vec::new();
    let flush = |buf: &mut Vec<(usize, usize)>, items: &mut Vec<GridItem>| {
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
            Item::Folder(_) | Item::Chapter(_) => {}
            Item::Row(n, a) => {
                buf.push((*n, *a));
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
        .unwrap_or_else(|| s::unknown_artist().to_string());
    match lj_library::catalog::album_year(&album.tracks) {
        Some(y) => crate::i18n::dots(&[artist, y.to_string()]),
        None => artist,
    }
}

fn albums<'a>(app: &'a App, f: &Frame) -> El<'a> {
    let p = app.look.p;
    let label_s = match app.album_sort.0 {
        lj_library::AlbumSort::Title => s::sort_title(),
        lj_library::AlbumSort::Artist => s::sort_artist(),
        lj_library::AlbumSort::Year => s::sort_year(),
        lj_library::AlbumSort::Recent => s::sort_recent(),
    };
    let head = if app.picking() {
        selection_header(app)
    } else {
        let mut h = Head::new(s::tab_albums());
        if !app.lib.catalog.albums.is_empty() {
            h.mid = Some(sort_pill(
                app,
                label_s,
                app.album_sort.1 == lj_library::SongSortDirection::Descending,
            ));
            h.shuffle = true;
        }
        h.count = Some(s::albums(app.lib.catalog.albums.len()));
        header(app, h)
    };
    if app.lib.catalog.albums.is_empty() {
        // Songs there are, and none names an album.
        return main_area(app, head, empty_state(p, s::no_albums(), "", None), false);
    }
    let grid = album_grid(app);
    let cell = grid.cell;
    let side = (cell - 16.0).max(40.0);
    // Covers come in steps of 32 px so a window being resized does not decode every width.
    let thumb_side = ((side / 32.0).ceil() * 32.0).min(512.0);
    let list = virtual_list(app, &grid.offsets, None, |i| match &grid.items[i] {
        GridItem::Header(l) => letter_header(p, l),
        GridItem::Row(albums) => {
            let mut r = row![].spacing(4);
            for &(n, a) in albums {
                let album = &app.lib.catalog.albums[a];
                let picture = (app.first_pictured(&album.tracks))
                    .and_then(|song| app.thumb_or_next(song, (thumb_side, 16.0)));
                let title = album
                    .title
                    .clone()
                    .unwrap_or_else(|| s::unknown_album().to_string());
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
                r = r.push(super::rows::group_area(app, n, card.into(), 16.0));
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

/// "12 tracks • 2 albums".
fn artist_sub(a: &lj_library::ArtistGroup) -> String {
    let (tracks, albums) = (s::tracks(a.tracks.len()), s::albums(a.album_count));
    format!("{tracks} \u{2022} {albums}")
}

fn groups<'a>(app: &'a App) -> El<'a> {
    let artists = app.page == Page::Artists;
    let head = if app.picking() {
        selection_header(app)
    } else {
        let mut h = Head::new(if artists {
            s::tab_artists()
        } else {
            s::tab_genres()
        });
        h.mid = Some(name_pill(
            app,
            if artists {
                app.settings.artists_desc
            } else {
                app.settings.genres_desc
            },
        ));
        h.count = Some(if artists {
            s::artists(app.lib.catalog.artists.len())
        } else {
            s::genres(app.lib.catalog.genres.len())
        });
        h.shuffle = true;
        header(app, h)
    };
    let offsets = app.item_offsets();
    let list = virtual_list(app, &offsets, None, |i| {
        item(app, i, |n, g| {
            if artists {
                let a = &app.lib.catalog.artists[g];
                let name = a
                    .name
                    .clone()
                    .unwrap_or_else(|| s::unknown_artist().to_string());
                let sub = artist_sub(a);
                let first = app.first_pictured(&a.tracks);
                group_row(app, n, name, sub, first)
            } else {
                let x = &app.lib.catalog.genres[g];
                let name = x
                    .name
                    .clone()
                    .unwrap_or_else(|| s::unknown_genre().to_string());
                let first = app.first_pictured(&x.tracks);
                group_row(app, n, name, s::tracks(x.tracks.len()), first)
            }
        })
    });
    main_area(app, head, list_body(app, list, true, &offsets), true)
}

fn album_page<'a>(app: &'a App, f: &Frame, key: &str) -> El<'a> {
    let p = app.look.p;
    let Some(&a) = app.lib.album_index.get(key) else {
        return gone(app, &Page::Albums);
    };
    let album = &app.lib.catalog.albums[a];
    let head: El<'a> = if app.picking() {
        selection_header(app)
    } else {
        let more = more_button(app, |r| Message::Menu(MenuKind::Album, r));
        let mut h = Head::new(String::new());
        h.title = None;
        h.back = true;
        h.right = vec![(more, 36.0)];
        header(app, h)
    };
    let first = app.first_pictured(&album.tracks);
    let picture = hero_picture(app, f, first);
    let title = album
        .title
        .clone()
        .unwrap_or_else(|| s::unknown_album().to_string());
    let artist = album
        .artist
        .clone()
        .unwrap_or_else(|| s::unknown_artist().to_string());
    let artist_page = (album.artist.as_deref()).and_then(|n| app.lib.artist_named(n));
    let artist_link: El<'a> = match artist_page {
        Some(i) => button(clip(artist, BODY).color(p.dim).width(Length::Shrink))
            .padding(0)
            .style(styles::bare(p.dim))
            .on_press(Message::Go(Page::Artist(app.lib.artist_tag(i))))
            .into(),
        // "A, B" is no artist of the library: the song that says so names the two.
        None => {
            let says = |i: &usize| Some(app.lib.core[*i].credit_line()) == album.artist;
            let song = (album.tracks.iter())
                .filter_map(|t| app.lib.index_of(t))
                .find(says);
            super::bar::artist_link(app, artist, song, BODY, p.dim)
        }
    };
    let mut facts = String::new();
    if let Some(y) = lj_library::catalog::album_year(&album.tracks) {
        facts.push_str(&format!(" \u{b7} {y}"));
    }
    facts.push_str(&format!(" \u{b7} {}", s::tracks(album.tracks.len())));
    // A long name is cut before it pushes the year and the count out of the page.
    let side = f.hero_side();
    let beside = if side > 0.0 { side + HERO_GAP } else { 0.0 };
    let room = f.page_width() - 48.0 - beside - width_of(&facts, BODY).ceil() - 2.0;
    let artist_link = container(artist_link).max_width(room.max(48.0));
    let info = column![
        clip(title, ALBUM_TITLE).color(p.on),
        row![artist_link, label(facts, BODY, p.dim)].align_y(Alignment::Center),
        Space::new().height(8),
        hero_buttons(app, app.page_songs()),
    ];
    let hero = hero(app, f, picture, info);
    let offsets = app.item_offsets();
    let list = virtual_list(app, &offsets, Some(hero), |i| {
        item(app, i, |n, song| song_row(app, n, song, None, false))
    });
    main_area(
        app,
        head,
        container(list).padding(Padding::from([0.0, 12.0])).into(),
        true,
    )
}

/// Between the cover at the top of a page of songs and the words beside it.
const HERO_GAP: f32 = 24.0;

/// The picture of `song` for the top of a page.
pub(super) fn hero_picture(
    app: &App,
    f: &Frame,
    song: Option<usize>,
) -> Option<iced::widget::image::Handle> {
    let side = f.hero_side();
    if side == 0.0 {
        return None;
    }
    app.thumb_or_next(song?, (side, HERO_COVER.1))
}

/// The top of a page of songs (an album, an artist, a genre, a playlist): the cover with `info`
/// beside it, or `info` alone where there is no room for the cover, and the height of the block.
pub(super) fn hero<'a>(
    app: &'a App,
    f: &Frame,
    picture: Option<iced::widget::image::Handle>,
    info: iced::widget::Column<'a, Message>,
) -> (El<'a>, f32) {
    let (p, side, height) = (app.look.p, f.hero_side(), app.hero_height());
    // The title, a line and the buttons are 134 high, the small cover only 132.
    let top = if side < HERO_COVER.0 { 2.0 } else { 4.0 };
    let info = info.spacing(6).width(Length::Fill);
    let line = if side == 0.0 {
        row![info]
    } else {
        let picture: El<'a> = cover(p, picture, side, app.look.r(HERO_COVER.1), 1.0);
        row![picture, info].spacing(HERO_GAP)
    };
    let block = container(line.align_y(Alignment::End))
        .padding(Padding {
            top,
            right: 12.0,
            bottom: 20.0,
            left: 12.0,
        })
        .height(Length::Fixed(height));
    (block.into(), height)
}

pub(super) fn hero_buttons<'a>(app: &'a App, songs: std::sync::Arc<[usize]>) -> El<'a> {
    hero_buttons_with(
        app,
        Message::Act(crate::app::Act::Shuffle(songs.clone())),
        Message::Act(crate::app::Act::Play(songs.clone(), 0)),
        Message::Act(crate::app::Act::SmartFrom(songs, 0)),
    )
}

/// Shuffle, Play and SMART, with what each sends. SMART (the phone's Collection hero: SMART
/// mode, then the list from its start) is disabled while SMART cannot be chosen.
pub(super) fn hero_buttons_with<'a>(
    app: &'a App,
    shuffle: Message,
    play: Message,
    smart: Message,
) -> El<'a> {
    let p = app.look.p;
    let can = app.smart_available();
    let smart = icon_button(
        Icon::Mark,
        44.0,
        24.0,
        if can { p.smart } else { alpha(p.smart, 0.38) },
        Some(p.highest),
        true,
        can.then_some(smart),
        s::smart_from_here(),
        p,
    );
    row![
        icon_button(
            Icon::Shuffle,
            44.0,
            22.0,
            p.on,
            Some(p.highest),
            true,
            Some(shuffle),
            s::shuffle(),
            p
        ),
        icon_button(
            Icon::PlayArrow,
            52.0,
            28.0,
            p.on_control,
            Some(p.control),
            true,
            Some(play),
            s::play(),
            p
        ),
        smart,
    ]
    .spacing(12)
    .align_y(Alignment::Center)
    .into()
}

/// A page's ⋮.
fn more_button<'a>(app: &App, menu: impl Fn(Rectangle) -> Message + 'a) -> El<'a> {
    let p = app.look.p;
    let nothing = Some(Message::Nothing);
    let dots = icon_button_under(
        Icon::MoreVert,
        36.0,
        20.0,
        p.on,
        None,
        true,
        nothing,
        s::more(),
        p,
    );
    anchor(dots, menu).into()
}

/// An artist's page or a genre's.
fn group_page<'a>(app: &'a App, f: &Frame) -> El<'a> {
    let p = app.look.p;
    let catalog = &app.lib.catalog;
    let (name, tracks, albums) = match &app.page {
        Page::Artist(tag) => match app
            .lib
            .artist_at(tag.as_deref())
            .map(|i| &catalog.artists[i])
        {
            Some(a) => (
                a.name.as_deref().unwrap_or(s::unknown_artist()),
                &a.tracks[..],
                Some(a.album_count),
            ),
            None => return gone(app, &Page::Artists),
        },
        Page::Genre(tag) => match app.lib.genre_at(tag.as_deref()).map(|i| &catalog.genres[i]) {
            Some(g) => (
                g.name.as_deref().unwrap_or(s::unknown_genre()),
                &g.tracks[..],
                None,
            ),
            None => return gone(app, &Page::Genres),
        },
        _ => return gone(app, &app.page),
    };
    let items = &app.list.sections.items;
    let chapters = matches!(items.first(), Some(crate::app::library::Item::Chapter(_)));
    let head = if app.picking() {
        selection_header(app)
    } else {
        let mut h = Head::new(String::new());
        h.title = None;
        h.back = true;
        if matches!(app.page, Page::Artist(_)) {
            h.right = vec![(more_button(app, App::page_menu_message), 36.0)];
        }
        // Only a page with albums to order offers the choice.
        if chapters {
            let (by, dir) = app.artist_album_sort();
            let label = match by {
                lj_library::AlbumSort::Title => s::sort_title(),
                _ => s::sort_year(),
            };
            let descending = dir == lj_library::SongSortDirection::Descending;
            h.mid = Some(sort_pill(app, label, descending));
        }
        header(app, h)
    };
    let first = app.first_pictured(tracks);
    let songs = app.page_songs();
    let mut facts = vec![s::tracks(tracks.len())];
    facts.extend(albums.map(s::albums));
    facts.extend(s::playing_time(
        songs.iter().map(|&i| app.lib.songs[i].duration_ms),
    ));
    let info = column![
        clip(name.to_string(), ALBUM_TITLE).color(p.on),
        clip(facts.join(" \u{2022} "), BODY).color(p.dim),
        Space::new().height(8),
        hero_buttons(app, songs),
    ];
    let hero = hero(app, f, hero_picture(app, f, first), info);
    // Letters only where the page's order has them.
    let rail = !app.list.sections.letters.is_empty();
    // The album is the title over its songs.
    let album_w = (!chapters && f.album_column(rail)).then(|| (f.list_width(rail) * 0.3).round());
    let offsets = app.item_offsets();
    let list = virtual_list(app, &offsets, Some(hero), |i| {
        item(app, i, |n, song| song_row(app, n, song, album_w, true))
    });
    main_area(app, head, list_body(app, list, rail, &offsets), true)
}

fn search<'a>(app: &'a App, f: &Frame) -> El<'a> {
    let p = app.look.p;
    let head: El<'a> = if app.picking() {
        selection_header(app)
    } else if f.mode == Mode::Narrow {
        container(search_field(app))
            .padding(Padding::from([0.0, 16.0]))
            .height(Length::Fixed(size::HEADER))
            .center_y(Length::Fixed(size::HEADER))
            .into()
    } else {
        header(app, Head::new(s::search()))
    };
    let q = app.search.trim();
    if q.is_empty() {
        let mut col = column![para(s::search_hint(app.lib.songs.len()), BODY, p.dim)].spacing(4);
        let recent = &app.x.stores.recent_list;
        if app.settings.remember_searches && !recent.is_empty() {
            col = col.push(Space::new().height(12));
            col = col.push(
                row![
                    label(s::recent_searches(), Type::new(12.0, 16.0, MEDIUM), p.dim),
                    Space::new().width(Length::Fill),
                    kind_button(
                        app.look,
                        Kind::Text,
                        s::clear(),
                        None,
                        32.0,
                        Some(Message::X(X::RecentClear))
                    )
                ]
                .align_y(Alignment::Center),
            );
            for q in recent.iter().take(crate::app::data::RECENT_SHOWN) {
                let pick = Message::X(X::RecentPick(q.clone()));
                let body = container(
                    row![
                        icon(Icon::Search, 20.0, p.dim, false),
                        clip(q.clone(), BODY).color(p.on),
                        icon_button(
                            Icon::Close,
                            32.0,
                            18.0,
                            p.dim,
                            None,
                            true,
                            Some(Message::X(X::RecentForget(q.clone()))),
                            s::forget(),
                            p
                        )
                    ]
                    .spacing(12)
                    .align_y(Alignment::Center),
                )
                .padding(Padding::from([0.0, 8.0]))
                .height(Length::Fixed(44.0))
                .center_y(Length::Fixed(44.0));
                col = col.push(
                    row_area(body)
                        .hover(p.hover)
                        .radius(app.look.r(12.0))
                        .on_press(move |_| pick.clone()),
                );
            }
        }
        let body = bar_at_end(
            scrollable(container(col).max_width(640).padding(Padding {
                top: 4.0,
                right: 12.0,
                bottom: 16.0,
                left: 24.0,
            }))
            .style(styles::scrollbar(p))
            .height(Length::Fill),
        );
        // The same layers in every state: the search field in a narrow window keeps its focus
        // (and the typing) when the first letter swaps the hint for results.
        return main_area(app, head, body, true);
    }
    // The songs are still on their way: nothing was searched yet.
    if let Some(progress) = app.scanning.as_ref().filter(|_| app.lib.core.is_empty()) {
        let words = s::scan_progress(progress.done, progress.found);
        let body = empty_state(p, s::reading_library(), &words, None);
        return main_area(app, head, body, true);
    }
    // While a search runs with no answer to show yet, nothing ("No matches" is only said of an
    // answer); the progress line follows once it lasts (`app::search`).
    if app.list.sections.count() == 0 && !app.search_answer_waits() {
        return main_area(
            app,
            head,
            empty_state(p, &s::search_none(q), "", None),
            true,
        );
    }
    if app.list.sections.count() == 0 {
        let body = progress_over(app, Space::new().height(Length::Fill).into());
        return main_area(app, head, body, true);
    }
    // A list cut at its limit says no count: "80 tracks" there reads as all there are.
    let count = app.list.sections.count();
    let caption = container(label(
        if count >= lj_search::SEARCH_RESULT_LIMIT {
            String::new()
        } else {
            s::search_count(count)
        },
        CAPTION,
        p.dim,
    ))
    .padding(Padding::from([0.0, 14.0]))
    .height(Length::Fixed(size::SEARCH_CAPTION))
    .center_y(Length::Fixed(size::SEARCH_CAPTION));
    let album_w = f
        .album_column(false)
        .then(|| (f.list_width(false) * 0.3).round());
    let offsets = app.item_offsets();
    let list = virtual_list(
        app,
        &offsets,
        Some((caption.into(), size::SEARCH_CAPTION)),
        |i| item(app, i, |n, song| song_row(app, n, song, album_w, true)),
    );
    let body = progress_over(app, list_body(app, list, false, &offsets));
    main_area(app, head, body, true)
}

/// The search's progress line over the top of its results, once a search has lasted (the
/// phone's thin line; still, so it costs no frames). The layers are the same with the line
/// hidden: the list under it keeps its place when the line comes and goes.
fn progress_over<'a>(app: &'a App, body: El<'a>) -> El<'a> {
    let ink = if app.searching.progress {
        app.paints().ink
    } else {
        Color::TRANSPARENT
    };
    let line = container(Space::new())
        .width(Length::Fill)
        .height(Length::Fixed(2.0))
        .style(styles::rounded(ink, 0.0));
    iced::widget::stack![body, line].into()
}

pub(super) fn library_empty<'a>(app: &'a App, f: &Frame) -> El<'a> {
    let p = app.look.p;
    let head = header(app, Head::new(page_name(&app.page)));
    let _ = f;
    let body: El<'a> = match &app.scanning {
        Some(progress) => empty_state(
            p,
            s::reading_library(),
            &s::scan_progress(progress.done, progress.found),
            None,
        ),
        // Folders there but away: not "no music", and adding one is not the answer.
        None if !app.x.scan_reach.away_folders().is_empty() => empty_state(
            p,
            s::library_away(),
            s::library_away_hint(),
            Some(kind_button(
                app.look,
                Kind::Filled,
                s::refresh(),
                None,
                40.0,
                Some(Message::Refresh),
            )),
        ),
        // Folders read but showing none of their songs: not "can't be read", and not "no music"
        // either, since their songs are kept.
        None if !app.x.scan_reach.emptied_folders().is_empty() => empty_state(
            p,
            s::library_emptied(),
            s::library_emptied_hint(),
            Some(kind_button(
                app.look,
                Kind::Filled,
                s::refresh(),
                None,
                40.0,
                Some(Message::Refresh),
            )),
        ),
        None => {
            // Folders there and read, but with no file LatentJam plays (songs that are all hidden
            // are not that, nor are files the scan could not look at, such as songs still in the
            // cloud): not the same as no folder added yet.
            let folders = app.library.folders();
            let none_there = !folders.is_empty()
                && app.x.scanned_once
                && app.x.scanned.is_empty()
                && !app.x.scan_reach.passed_over();
            let mut action = row![
                kind_button(
                    app.look,
                    Kind::Filled,
                    s::add_folder(),
                    Some(Icon::CreateNewFolder),
                    40.0,
                    Some(Message::AddFolder)
                ),
                kbd(p, &format!("{} O", primary_key())),
            ]
            .spacing(10)
            .align_y(Alignment::Center);
            if none_there {
                action = action.push(kind_button(
                    app.look,
                    Kind::Tonal,
                    s::refresh(),
                    None,
                    40.0,
                    Some(Message::Refresh),
                ));
            }
            let (words, hint) = if none_there {
                (s::library_no_music(folders), s::library_no_music_hint())
            } else {
                let (words, hint) = (s::library_empty(), s::add_folder_hint());
                (words.to_string(), hint.to_string())
            };
            let action = action.wrap().vertical_spacing(8).align_x(Alignment::Center);
            empty_state(p, &words, &hint, Some(action.into()))
        }
    };
    main_area(app, head, body, false)
}

/// A page whose album, artist or genre is not there: `keep_pages` and `go` lead to its list, so
/// this is never seen.
fn gone<'a>(app: &'a App, page: &Page) -> El<'a> {
    let head = header(app, Head::new(page_name(page)));
    main_area(app, head, Space::new().height(Length::Fill).into(), false)
}

pub(super) fn card<'a>(app: &'a App, title: &str, inner: El<'a>) -> El<'a> {
    let p = app.look.p;
    // A card without a title is just its content.
    let body = if title.is_empty() {
        column![inner]
    } else {
        column![
            label(
                crate::i18n::upper(title),
                Type::new(12.0, 16.0, MEDIUM),
                p.dim
            ),
            inner
        ]
        .spacing(12)
    };
    container(body)
        .padding(18)
        .width(Length::Fill)
        .style(styles::rounded(p.cont, app.look.r(16.0)))
        .into()
}

/// A setting's title and the note under it, wrapped where they are longer than their room.
pub(super) fn setting_words<'a>(
    app: &'a App,
    title: &str,
    sub: &str,
) -> iced::widget::Column<'a, Message> {
    let p = app.look.p;
    let mut words = column![para(title.to_string(), BODY, p.on)];
    if !sub.is_empty() {
        words = words.push(
            text(sub.to_string())
                .size(13)
                .line_height(text::LineHeight::Absolute(18.0.into()))
                .color(p.dim),
        );
    }
    words.width(Length::Fill)
}

pub(super) fn setting_row<'a>(app: &'a App, title: &str, sub: &str, control: El<'a>) -> El<'a> {
    container(
        row![setting_words(app, title, sub), control]
            .spacing(16)
            .align_y(Alignment::Center),
    )
    .height(Length::Shrink)
    .padding(Padding::from([4.0, 0.0]))
    .into()
}
