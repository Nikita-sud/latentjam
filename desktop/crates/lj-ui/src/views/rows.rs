// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Track rows (pages and queue), group rows, and the virtual list they sit in.

use std::ops::Range;

use iced::widget::{button, column, container, hover, row, scrollable, Space};
use iced::{Alignment, Color, Length, Padding, Rectangle};

use super::El;
use crate::app::library::Item;
use crate::app::{App, Message, QueueEvent, RowEvent, ROW_COVER, TILE_COVER};
use crate::strings;
use crate::theme::styles;
use crate::theme::{size, Pal, Type, BODY, MEDIUM, SECONDARY};
use crate::ui::components::{cover, label, letter_header, playing_bars, tip};
use crate::ui::icons::{icon, Icon};
use crate::ui::vlist::Offsets;
use crate::ui::widgets::clip::clip;
use crate::ui::widgets::mirror::bar_at_end;
use crate::ui::widgets::row::{anchor, row as row_area};

/// One line of a row with the search's matches in semibold, in `mark`; plain (with "…" where it
/// is cut) when nothing matches.
fn marked_line<'a>(
    text: String,
    query: Option<&str>,
    ty: Type,
    color: Color,
    mark: Color,
) -> El<'a> {
    let parts = query
        .map(|q| crate::app::search::marked_parts(&text, q))
        .unwrap_or_default();
    if parts.is_empty() {
        return clip(text, ty).color(color).into();
    }
    if crate::i18n::rtl() {
        let parts = if crate::i18n::reads_rtl(&text) {
            whole_words(&text, &parts)
        } else {
            parts
        };
        let parts = (parts.into_iter())
            .map(|(r, marked)| (text[r].to_string(), marked))
            .collect();
        return clip(text, ty).color(color).marked(parts, mark).into();
    }
    let spans: Vec<iced::advanced::text::Span<'a, ()>> = parts
        .into_iter()
        .map(|(r, marked)| {
            iced::widget::span(text[r].to_string())
                .font(if marked {
                    crate::theme::SEMIBOLD
                } else {
                    ty.font
                })
                .color(if marked { mark } else { color })
        })
        .collect();
    container(
        iced::widget::rich_text(spans)
            .size(ty.size)
            .line_height(iced::widget::text::LineHeight::Absolute(ty.line.into()))
            .wrapping(iced::widget::text::Wrapping::None),
    )
    .clip(true)
    .width(Length::Fill)
    .into()
}

/// `parts` with every word that has a mark in it marked whole: Arabic letters join, and a style
/// that changes inside a right-to-left word puts its halves in the wrong order.
fn whole_words(text: &str, parts: &[(Range<usize>, bool)]) -> Vec<(Range<usize>, bool)> {
    let mut words: Vec<(Range<usize>, bool)> = Vec::new();
    let mut at = 0;
    for word in text.split_inclusive(char::is_whitespace) {
        let letters = at..at + word.trim_end().len();
        let marked = (parts.iter())
            .any(|(r, marked)| *marked && r.start < letters.end && letters.start < r.end);
        words.push((letters.clone(), marked));
        at += word.len();
        words.push((letters.end..at, false));
    }
    words.retain(|(r, _)| !r.is_empty());
    words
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
    /// A search result found by its lyrics: the excerpt around the match, a line of its own.
    pub lyric: Option<String>,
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
    // Search results: what matches the query the answer is for, marked as the phone marks it.
    let query = (s.kind == RowKind::Page && app.page == crate::app::Page::Search)
        .then_some(app.searching.result_query.as_str())
        .filter(|q| !q.is_empty());
    let mark = paints.ink;
    let title = marked_line(s.title, query, BODY, title_color, mark);
    let mut text_col = column![title];
    if s.artist_line {
        text_col = text_col.push(marked_line(s.artist, query, SECONDARY, p.dim, mark));
    }
    let height = crate::app::search::row_height(s.lyric.is_some());
    if let Some(lyric) = s.lyric {
        text_col = text_col.push(marked_line(lyric, query, SECONDARY, p.dim, mark));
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
                .center_y(Length::Fixed(height)),
            words,
            p,
            iced::widget::tooltip::Position::Top,
        ));
    }
    if let Some(w) = s.album_w {
        base = base.push(
            container(marked_line(
                s.album.unwrap_or_default(),
                query,
                SECONDARY,
                p.dim,
                mark,
            ))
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
        .height(Length::Fixed(height))
        .center_y(Length::Fixed(height));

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
            .height(Length::Fixed(height))
            .center_y(Length::Fixed(height));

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
            lyric: (app.page == crate::app::Page::Search)
                .then(|| app.searching.snippets.get(&song).cloned())
                .flatten(),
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
) -> El<'a> {
    let p = app.look.p;
    let picture = first_song.and_then(|i| app.thumb_or_next(i, TILE_COVER));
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
    group_area(app, n, base.into(), 12.0)
}

/// What an album, an artist, a genre or a folder does as row `n`: a click opens it, one with
/// Ctrl or Shift selects it, and the right button has the menu.
pub fn group_area<'a>(app: &'a App, n: usize, content: El<'a>, radius: f32) -> El<'a> {
    let p = app.look.p;
    row_area(content)
        .background(app.list.sel.contains(n).then_some(p.sel))
        .hover(p.hover)
        .radius(app.look.r(radius))
        .on_press(move |m| Message::Row(RowEvent::Open(n, m)))
        .on_context(move |at| Message::Row(RowEvent::Context(n, at)))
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
    bar_at_end(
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
            .height(Length::Fill),
    )
}

/// The letter the list is at (for the alphabet strip).
pub fn current_letter<'a>(app: &'a App, offsets: &Offsets) -> Option<&'a str> {
    let at = offsets.at(app.list.scroll - app.list_top() + 1.0);
    app.list
        .sections
        .letters
        .iter()
        .rev()
        .find(|(_, i)| *i <= at)
        .map(|(l, _)| l.as_str())
}

/// An album's title over its songs, on an artist's page.
fn chapter_header<'a>(p: Pal, title: &str) -> El<'a> {
    container(clip(title.to_string(), Type::new(15.0, 20.0, MEDIUM)).color(p.on))
        .padding(Padding {
            top: 0.0,
            right: 12.0,
            bottom: 8.0,
            left: 12.0,
        })
        .height(Length::Fixed(size::CHAPTER))
        .align_y(Alignment::End)
        .into()
}

/// One list item: a letter header, or what `row` builds for a row.
pub fn item<'a>(app: &'a App, i: usize, row: impl Fn(usize, usize) -> El<'a>) -> El<'a> {
    match &app.list.sections.items[i] {
        Item::Header(l) => letter_header(app.look.p, l),
        Item::Chapter(title) => chapter_header(app.look.p, title),
        Item::Row(n, v) => row(*n, *v),
        Item::Folder(f) => super::folders::folder_row(app, *f),
    }
}

#[cfg(test)]
mod tests {
    use crate::app::search::marked_parts;

    fn marked<'a>(text: &'a str, q: &str) -> Vec<&'a str> {
        marked_parts(text, q)
            .into_iter()
            .filter(|(_, m)| *m)
            .map(|(r, _)| &text[r])
            .collect()
    }

    #[test]
    fn the_marks_land_on_the_matched_text() {
        assert_eq!(marked("Blinding Lights", "light"), ["Light"]);
        assert_eq!(marked("Кино — Группа крови", "ГРУППА"), ["Группа"]);
        // Folded as the search folds: accents, Cyrillic typed in Latin.
        assert_eq!(marked("Beyoncé — Café", "cafe"), ["Café"]);
        assert_eq!(marked("Кино", "kino"), ["Кино"]);
        // Every occurrence, and the parts cover the whole text in order.
        assert_eq!(marked("la la land", "la"), ["la", "la", "la"]);
        let parts = marked_parts("la la land", "la");
        assert_eq!(parts.first().unwrap().0.start, 0);
        assert_eq!(parts.last().unwrap().0.end, "la la land".len());
        assert!(parts.windows(2).all(|w| w[0].0.end == w[1].0.start));
        // Nothing marked: no parts (the row draws its plain line).
        assert!(marked_parts("abc", "x").is_empty());
        assert!(marked_parts("abc", "").is_empty());
        assert!(marked_parts("abc", "  ").is_empty());
    }
}

#[cfg(test)]
mod word_tests {
    use super::whole_words;

    #[test]
    fn a_mark_inside_a_right_to_left_word_takes_the_whole_word() {
        let text = "בנת אלשלביה 2";
        let inside = text.find("של").expect("there");
        let parts = [
            (0..6, true),
            (6..inside, false),
            (inside..inside + 4, true),
            (inside + 4..text.len(), false),
        ];
        let words: Vec<(&str, bool)> = whole_words(text, &parts)
            .into_iter()
            .map(|(r, marked)| (&text[r], marked))
            .collect();
        assert_eq!(
            words,
            [
                ("בנת", true),
                (" ", false),
                ("אלשלביה", true),
                (" ", false),
                ("2", false)
            ]
        );
    }
}
