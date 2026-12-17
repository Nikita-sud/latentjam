// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Folders: the tree (a folder's sub-folders, then its tracks, with the trail back up) or the
//! flat list of every folder that holds music.

use iced::widget::{button, column, container, row, text, tooltip, Space};
use iced::{Alignment, Length, Padding};

use super::pages::{hero_buttons, hero_buttons_with, list_body, main_area, sort_pill, Head};
use super::rows::{item, song_row, virtual_list};
use super::El;
use crate::app::extra::{FolderPlay, X};
use crate::app::{App, Message, Page, TILE_COVER};
use crate::strings as s;
use crate::theme::styles;
use crate::theme::{size, BODY, SECONDARY};
use crate::ui::components::{icon_button_under, label, tip};
use crate::ui::icons::{icon, Icon};
use crate::ui::layout::Frame;
use crate::ui::widgets::clip::clip;
use crate::ui::widgets::row::{anchor, row as row_area};

const CRUMB: f32 = 40.0;
const ACTIONS: f32 = 60.0;

/// What stands above the folder's rows.
pub fn folder_top(app: &App) -> f32 {
    match app.page {
        Page::Folders if app.settings.folders_as_list => 0.0,
        Page::Folder(_) => CRUMB + ACTIONS,
        _ => ACTIONS,
    }
}

fn tile<'a>(app: &'a App, marked: bool) -> El<'a> {
    let p = app.look.p;
    container(icon(
        if marked { Icon::Album } else { Icon::Folder },
        22.0,
        p.dim,
        false,
    ))
    .center_x(Length::Fixed(TILE_COVER.0))
    .center_y(Length::Fixed(TILE_COVER.0))
    .style(styles::rounded(
        if p.dark { p.cont } else { p.highest },
        app.look.r(12.0),
    ))
    .into()
}

/// One folder row: tile, name, what is in it, chevron.
pub fn folder_row<'a>(app: &'a App, i: usize) -> El<'a> {
    let p = app.look.p;
    let Some(node) = app.folder_at(i) else {
        return Space::new().height(size::GROUP_ROW).into();
    };
    let sub = if app.settings.folders_as_list && app.page == Page::Folders {
        let parent = std::path::Path::new(&node.path)
            .parent()
            .map(|x| x.display().to_string())
            .unwrap_or_default();
        format!("{} \u{b7} {}", s::tracks(node.tracks.len()), parent)
    } else {
        s::folders_line(node.folders.len(), node.track_count)
    };
    let marked = app.settings.album_folders.contains(&node.key);
    let name = if node.name().is_empty() {
        node.path.clone()
    } else {
        node.name().to_string()
    };
    let base = container(
        row![
            tile(app, marked),
            column![
                clip(name, BODY).color(p.on),
                clip(sub, SECONDARY).color(p.dim)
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
    let go = Message::Go(Page::Folder(node.key.clone()));
    row_area(base)
        .hover(p.hover)
        .radius(app.look.r(12.0))
        .on_press(move |_| go.clone())
        .into()
}

/// Tree | List, the board's segmented control.
fn view_switch<'a>(app: &'a App) -> El<'a> {
    let p = app.look.p;
    let list = app.settings.folders_as_list;
    let seg = |ic: Icon, on: bool, words: &'static str, to: bool| -> El<'a> {
        tip(
            button(
                container(icon(ic, 18.0, if on { p.on } else { p.dim }, false))
                    .center_x(Length::Fixed(40.0))
                    .center_y(Length::Fixed(32.0)),
            )
            .padding(0)
            .style(styles::row_button(app.look, p.on, on, 16.0))
            .on_press(Message::X(X::FolderView(to))),
            words,
            p,
            tooltip::Position::Bottom,
        )
    };
    container(
        row![
            seg(Icon::Folder, !list, s::folders_tree(), false),
            seg(Icon::QueueMusic, list, s::folders_list(), true)
        ]
        .align_y(Alignment::Center),
    )
    .height(Length::Fixed(34.0))
    .center_y(Length::Fixed(34.0))
    .style(styles::outlined_box(iced::Color::TRANSPARENT, p.line, 17.0))
    .into()
}

/// The trail back up: ← Folders › Music › Rock.
fn crumb<'a>(app: &'a App) -> El<'a> {
    let p = app.look.p;
    let mut r = row![icon_button_under(
        Icon::ArrowBack,
        32.0,
        18.0,
        p.on,
        None,
        true,
        Some(Message::Back),
        s::back(),
        p
    )]
    .spacing(4)
    .align_y(Alignment::Center);
    let link = |words: String, to: Page| -> El<'a> {
        button(text(words).size(14).color(p.dim))
            .padding(Padding::from([2.0, 2.0]))
            .style(styles::bare(p.dim))
            .on_press(Message::Go(to))
            .into()
    };
    r = r.push(link(s::tab_folders().to_string(), Page::Folders));
    if let Some(node) = &app.x.folder {
        let tree = app.x.folder_tree.as_ref().map(|t| t.2.clone());
        let tree = tree.unwrap_or_else(|| app.lib.tree.clone());
        let trail = tree.trail(node);
        let last = trail.len().saturating_sub(1);
        // "Folders" is the top already: the trail starts below it.
        let top = crate::app::extra::folder_top(&tree);
        let skip = trail
            .iter()
            .position(|n| n.key == top.key)
            .map_or(0, |i| i + 1);
        for (k, n) in trail.iter().enumerate().skip(skip) {
            if n.path.is_empty() {
                continue;
            }
            r = r.push(icon(Icon::ChevronRight, 18.0, p.dim, false));
            let name = if n.name().is_empty() {
                n.path.clone()
            } else {
                n.name().to_string()
            };
            if k == last {
                r = r.push(clip(name, BODY.weight(crate::theme::SEMIBOLD)).color(p.on));
            } else {
                r = r.push(link(name, Page::Folder(n.key.clone())));
            }
        }
    }
    container(r)
        .padding(Padding::from([0.0, 6.0]))
        .height(Length::Fixed(CRUMB))
        .center_y(Length::Fixed(CRUMB))
        .into()
}

pub fn view<'a>(app: &'a App, f: &Frame) -> El<'a> {
    let p = app.look.p;
    let (by, dir) = app.folder_sort();
    let sort_label = match by {
        lj_library::FolderSort::Name => s::sort_name(),
        lj_library::FolderSort::Recent => s::sort_date_added(),
        lj_library::FolderSort::Modified => s::sort_date_modified(),
    };
    let head: El<'a> = if app.list.sel.len() > 1 {
        super::pages::selection_header(app)
    } else {
        let mut h = Head::new(match &app.page {
            Page::Folder(_) => app
                .x
                .folder
                .as_ref()
                .map(|n| n.name().to_string())
                .unwrap_or_default(),
            _ => s::tab_folders().to_string(),
        });
        h.mid = Some(sort_pill(
            app,
            sort_label,
            dir == lj_library::SongSortDirection::Descending,
        ));
        let mut right = Vec::new();
        if app.page == Page::Folders {
            right.push(view_switch(app));
        } else {
            right.push(
                anchor(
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
                .into(),
            );
        }
        h.right = right;
        // The line under the header says the count and holds Shuffle and Play; the flat list has
        // no such line, so its header gives the count.
        h.count = (f.mode != crate::ui::layout::Mode::Narrow && folder_top(app) == 0.0)
            .then(|| s::folders_count(app.list.folders.len()));
        h.shuffle = false;
        super::pages::header(app, h)
    };
    let top = folder_top(app);
    let before: Option<(El<'a>, f32)> = if top > 0.0 {
        let songs = app.page_songs();
        let node = app.x.folder.as_ref();
        let line = s::folders_line(app.list.folders.len(), node.map_or(0, |n| n.track_count));
        let any = !songs.is_empty() || !app.list.folders.is_empty();
        // A folder with no tracks of its own plays those below it: at the library's root that
        // is every track, so the list is made on the click (`X::PlayFolder`), not per frame.
        let buttons = if songs.is_empty() {
            node.is_some_and(|n| n.track_count > 0).then(|| {
                hero_buttons_with(
                    app,
                    Message::X(X::PlayFolder(FolderPlay::Shuffle)),
                    Message::X(X::PlayFolder(FolderPlay::Play)),
                    Message::X(X::PlayFolder(FolderPlay::Smart)),
                )
            })
        } else {
            Some(hero_buttons(app, songs))
        };
        let actions: El<'a> = container(
            row![
                container(label(line, BODY, p.dim)).width(Length::Fill),
                match buttons {
                    Some(b) if any => b,
                    _ => Space::new().into(),
                }
            ]
            .spacing(12)
            .align_y(Alignment::Center),
        )
        .padding(Padding::from([0.0, 12.0]))
        .height(Length::Fixed(ACTIONS))
        .center_y(Length::Fixed(ACTIONS))
        .into();
        let block: El<'a> = if matches!(app.page, Page::Folder(_)) {
            column![crumb(app), actions].into()
        } else {
            actions
        };
        Some((block, top))
    } else {
        None
    };
    let album_w = f
        .album_column(false)
        .then(|| (f.list_width(false) * 0.3).round());
    let offsets = app.item_offsets();
    let list = virtual_list(app, &offsets, before, |i| {
        item(app, i, |n, song| song_row(app, n, song, album_w, true))
    });
    main_area(app, head, list_body(app, list, false, &offsets), true)
}
