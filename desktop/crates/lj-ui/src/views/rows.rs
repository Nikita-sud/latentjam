// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Track rows (pages and queue), group rows, and the virtual list they sit in.

use iced::widget::{button, column, container, hover, row, scrollable, Space};
use iced::{Alignment, Color, Length, Padding, Rectangle};

use super::El;
use crate::app::library::Item;
use crate::app::{App, Message, QueueEvent, RowEvent, ROW_COVER, TILE_COVER};
use crate::strings;
use crate::theme::styles;
use crate::theme::{size, BODY, SECONDARY};
use crate::ui::components::{cover, label, letter_header, playing_bars, tip};
use crate::ui::icons::{icon, Icon};
use crate::ui::vlist::Offsets;
use crate::ui::widgets::clip::clip;
use crate::ui::widgets::row::{anchor, row as row_area};

/// Where `q` is in `title`, ignoring case (byte range of `title`); only when lowering case keeps
/// each character one character, so the range maps back exactly.
pub fn match_range(title: &str, q: &str) -> Option<(usize, usize)> {
    if q.is_empty() {
        return None;
    }
    let low = |c: char| {
        let mut l = c.to_lowercase();
        match (l.next(), l.next()) {
            (Some(x), None) => x,
            _ => c,
        }
    };
    let t: Vec<(usize, char)> = title.char_indices().map(|(i, c)| (i, low(c))).collect();
    let qv: Vec<char> = q.chars().map(low).collect();
    if qv.len() > t.len() {
        return None;
    }
    for start in 0..=t.len() - qv.len() {
        if t[start..start + qv.len()]
            .iter()
            .map(|x| x.1)
            .eq(qv.iter().copied())
        {
            let a = t[start].0;
            let b = t.get(start + qv.len()).map_or(title.len(), |x| x.0);
            return Some((a, b));
        }
    }
    None
}

/// Where a track row lives: its clicks mean different things.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowKind {
    Page,
    Queue,
}

pub struct RowSpec {
    /// Position in its list.
    pub n: usize,
    pub song: Option<usize>,
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub duration_ms: i64,
    /// Album column width, when the column shows.
    pub album_w: Option<f32>,
    pub artist_line: bool,
    pub pad: f32,
    pub selected: bool,
    pub playing: bool,
    /// A played queue row: its cover at 60 %.
    pub played: bool,
    pub kind: RowKind,
    /// A note on the row, shown as a mark with its words in a tooltip (a queue row SMART did not
    /// recommend: rows are one height here, so the phone's third line does not fit).
    pub note: Option<&'static str>,
}

pub fn track_row<'a>(app: &'a App, s: RowSpec) -> El<'a> {
    let p = app.look.p;
    let paints = app.paints();
    let n = s.n;
    let picture = s.song.and_then(|i| app.thumb(i, ROW_COVER));
    let radius = app.look.r(ROW_COVER.1);
    let cov = cover(
        p,
        picture,
        ROW_COVER.0,
        radius,
        if s.played { 0.6 } else { 1.0 },
    );
    let title_color = if s.playing { paints.ink } else { p.on };
    // Search results: the matched part of the title in bold.
    let found = (s.kind == RowKind::Page && app.page == crate::app::Page::Search)
        .then(|| match_range(&s.title, app.search.trim()))
        .flatten();
    let title: El<'a> = match found {
        Some((a, b)) => {
            let t = s.title;
            let span = |x: String, bold: bool| -> iced::advanced::text::Span<'a, ()> {
                iced::widget::span(x)
                    .font(if bold {
                        crate::theme::SEMIBOLD
                    } else {
                        crate::theme::REGULAR
                    })
                    .color(title_color)
            };
            container(
                iced::widget::rich_text![
                    span(t[..a].to_string(), false),
                    span(t[a..b].to_string(), true),
                    span(t[b..].to_string(), false)
                ]
                .size(BODY.size)
                .line_height(iced::widget::text::LineHeight::Absolute(BODY.line.into()))
                .wrapping(iced::widget::text::Wrapping::None),
            )
            .clip(true)
            .width(Length::Fill)
            .into()
        }
        None => clip(s.title, BODY).color(title_color).into(),
    };
    let mut text_col = column![title];
    if s.artist_line {
        text_col = text_col.push(clip(s.artist, SECONDARY).color(p.dim));
    }
    let mut base = row![cov, text_col.width(Length::Fill)]
        .spacing(12)
        .align_y(Alignment::Center);
    if s.playing {
        base = base.push(playing_bars(paints.ink));
    }
    if let Some(words) = s.note {
        base = base.push(tip(
            container(icon(Icon::Info, 16.0, p.dim, false))
                .center_x(Length::Fixed(20.0))
                .center_y(Length::Fixed(size::ROW)),
            words,
            p,
            iced::widget::tooltip::Position::Top,
        ));
    }
    if let Some(w) = s.album_w {
        base = base.push(
            container(clip(s.album.unwrap_or_default(), SECONDARY).color(p.dim))
                .width(Length::Fixed(w)),
        );
    }
    if s.duration_ms > 0 {
        base = base.push(
            container(label(strings::time(s.duration_ms), SECONDARY, p.dim))
                .width(Length::Fixed(40.0))
                .align_x(Alignment::End),
        );
    } else {
        base = base.push(Space::new().width(Length::Fixed(40.0)));
    }
    base = base.push(Space::new().width(Length::Fixed(32.0)));
    let base = container(base)
        .padding(Padding {
            top: 0.0,
            right: 4.0,
            bottom: 0.0,
            left: s.pad,
        })
        .height(Length::Fixed(size::ROW))
        .center_y(Length::Fixed(size::ROW));

    // Shown under the pointer: the play glyph over the cover, and ⋮.
    let play_msg = match s.kind {
        RowKind::Page => Message::Row(RowEvent::Play(n)),
        RowKind::Queue => Message::Queue(QueueEvent::Double(n)),
    };
    let glyph = button(
        container(icon(Icon::PlayArrow, 22.0, Color::WHITE, true))
            .center_x(Length::Fixed(ROW_COVER.0))
            .center_y(Length::Fixed(ROW_COVER.0))
            .style(styles::rounded(
                Color::from_rgba(0.0, 0.0, 0.0, 0.5),
                radius,
            )),
    )
    .padding(0)
    .style(|_, _| button::Style::default())
    .on_press(play_msg);
    let kind = s.kind;
    let more = anchor(
        button(
            container(icon(Icon::MoreVert, 18.0, p.dim, true))
                .center_x(Length::Fixed(32.0))
                .center_y(Length::Fixed(32.0)),
        )
        .padding(0)
        .style(styles::icon_button(p.on, None, 16.0))
        .on_press(Message::Nothing),
        move |r: Rectangle| match kind {
            RowKind::Page => Message::Row(RowEvent::More(n, r)),
            RowKind::Queue => Message::Queue(QueueEvent::More(n, r)),
        },
    );
    let top =
        container(row![glyph, Space::new().width(Length::Fill), more,].align_y(Alignment::Center))
            .padding(Padding {
                top: 0.0,
                right: 4.0,
                bottom: 0.0,
                left: s.pad,
            })
            .height(Length::Fixed(size::ROW))
            .center_y(Length::Fixed(size::ROW));

    let bg = match (s.playing, s.selected) {
        (true, true) => Some(styles::mix(paints.row, p.sel, 1.0)),
        (true, false) => Some(paints.row),
        (false, true) => Some(p.sel),
        _ => None,
    };
    let area = row_area(hover(base, top))
        .background(bg)
        .hover(p.hover)
        .radius(app.look.r(12.0));
    match s.kind {
        RowKind::Page => area
            .on_press(move |m| Message::Row(RowEvent::Press(n, m)))
            .on_double(Message::Row(RowEvent::Double(n)))
            .on_context(move |at| Message::Row(RowEvent::Context(n, at)))
            .into(),
        RowKind::Queue => area
            .on_press(move |_| Message::Queue(QueueEvent::Press(n)))
            .on_double(Message::Queue(QueueEvent::Double(n)))
            .on_context(move |at| Message::Queue(QueueEvent::Context(n, at)))
            .into(),
    }
}

/// A page row for song `song` at position `n`.
pub fn song_row<'a>(
    app: &'a App,
    n: usize,
    song: usize,
    album_w: Option<f32>,
    artist_line: bool,
) -> El<'a> {
    let s = &app.lib.songs[song];
    let artist = app.lib.artist(song);
    let playing = app.playing_song() == Some(song);
    track_row(
        app,
        RowSpec {
            n,
            song: Some(song),
            title: app.lib.title(song).to_string(),
            artist: if artist.is_empty() {
                strings::unknown_artist().to_string()
            } else {
                artist.to_string()
            },
            album: app.lib.album(song).map(str::to_string),
            duration_ms: s.duration_ms,
            album_w,
            artist_line,
            pad: 12.0,
            selected: app.list.sel.contains(n),
            playing,
            played: false,
            kind: RowKind::Page,
            note: None,
        },
    )
}

/// A row of the Artists or Genres page.
pub fn group_row<'a>(
    app: &'a App,
    n: usize,
    name: String,
    sub: String,
    first_song: Option<usize>,
    go: Message,
) -> El<'a> {
    let p = app.look.p;
    let picture = first_song.and_then(|i| app.thumb(i, TILE_COVER));
    let base = container(
        row![
            cover(p, picture, TILE_COVER.0, app.look.r(TILE_COVER.1), 1.0),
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
    let _ = n;
    row_area(base)
        .hover(p.hover)
        .radius(app.look.r(12.0))
        .on_press(move |_| go.clone())
        .into()
}

/// The page's list: only the items in view are built; space above and below keeps the
/// scrollbar right. `build` makes item `i`.
pub fn virtual_list<'a>(
    app: &'a App,
    offsets: &Offsets,
    before: Option<(El<'a>, f32)>,
    build: impl Fn(usize) -> El<'a>,
) -> El<'a> {
    let p = app.look.p;
    let (head, head_h) = match before {
        Some((e, h)) => (Some(e), h),
        None => (None, 0.0),
    };
    let scroll = (app.list.scroll - head_h).max(0.0);
    let height = app.list_height().max(200.0);
    let range = offsets.visible(scroll, height, size::ROW * 3.0);
    let mut col = column![];
    if let Some(h) = head {
        col = col.push(h);
    }
    col = col.push(Space::new().height(Length::Fixed(offsets.start(range.start))));
    for i in range.clone() {
        col = col.push(build(i));
    }
    col = col.push(Space::new().height(Length::Fixed(offsets.total() - offsets.start(range.end))));
    col = col.push(Space::new().height(Length::Fixed(8.0)));
    scrollable(col.width(Length::Fill))
        .id(crate::app::MAIN_LIST)
        .on_scroll(Message::Scrolled)
        .direction(scrollable::Direction::Vertical(
            scrollable::Scrollbar::new()
                .width(6)
                .scroller_width(6)
                .margin(2),
        ))
        .style(styles::scrollbar(p))
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

/// The letter the list is at (for the alphabet strip).
pub fn current_letter<'a>(app: &'a App, offsets: &Offsets) -> Option<&'a str> {
    let at = offsets.at(app.list.scroll + 1.0);
    app.list
        .sections
        .letters
        .iter()
        .rev()
        .find(|(_, i)| *i <= at)
        .map(|(l, _)| l.as_str())
}

/// One list item: a letter header, or what `row` builds for a row.
pub fn item<'a>(app: &'a App, i: usize, row: impl Fn(usize, usize) -> El<'a>) -> El<'a> {
    match &app.list.sections.items[i] {
        Item::Header(l) => letter_header(app.look.p, l),
        Item::Row(n, v) => row(*n, *v),
        Item::Folder(f) => super::folders::folder_row(app, *f),
    }
}

#[cfg(test)]
mod tests {
    use super::match_range;

    #[test]
    fn search_match_is_found_without_case() {
        assert_eq!(match_range("Blinding Lights", "light"), Some((9, 14)));
        assert_eq!(match_range("Кино — Группа крови", "ГРУППА"), Some((13, 25)));
        assert_eq!(match_range("abc", "x"), None);
        assert_eq!(match_range("abc", ""), None);
    }
}
