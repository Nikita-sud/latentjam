// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The sidebar (220 px) and, in a narrow window, the icon rail (64 px).

use iced::widget::{button, column, container, hover, row, scrollable, text_input, tooltip, Space};
use iced::{Alignment, Length, Padding};

use super::El;
use crate::app::{App, Message, Page, SEARCH_FIELD};
use crate::strings as s;
use crate::theme::{size, styles, Type, BODY, BRAND, CAPTION, REGULAR, SEMIBOLD};
use crate::ui::components::{icon_button_under, kbd, label, para, primary_key, tip};
use crate::ui::icons::{icon, Icon};
use crate::ui::layout::{Frame, Mode};
use crate::ui::widgets::field::field as text_field;

pub fn page_icon(p: &Page) -> Icon {
    match p {
        Page::ForYou | Page::Mix(_) => Icon::AutoAwesome,
        Page::Map => Icon::Map,
        Page::Playlists | Page::Playlist(_) => Icon::QueueMusic,
        Page::Tracks => Icon::MusicNote,
        Page::Albums | Page::Album(_) => Icon::Album,
        Page::Artists | Page::Artist(_) => Icon::Person,
        Page::Genres | Page::Genre(_) => Icon::Category,
        Page::Folders | Page::Folder(_) => Icon::Folder,
        Page::Statistics => Icon::BarChart,
        Page::Settings => Icon::Settings,
        Page::Search => Icon::Search,
    }
}

pub fn page_name(p: &Page) -> &'static str {
    match p {
        Page::ForYou | Page::Mix(_) => s::tab_for_you(),
        Page::Map => s::tab_map(),
        Page::Playlists | Page::Playlist(_) => s::tab_playlists(),
        Page::Tracks => s::tab_tracks(),
        Page::Albums | Page::Album(_) => s::tab_albums(),
        Page::Artists | Page::Artist(_) => s::tab_artists(),
        Page::Genres | Page::Genre(_) => s::tab_genres(),
        Page::Folders | Page::Folder(_) => s::tab_folders(),
        Page::Statistics => s::tab_statistics(),
        Page::Settings => s::tab_settings(),
        Page::Search => s::search(),
    }
}

pub fn view<'a>(app: &'a App, f: &Frame) -> El<'a> {
    if f.mode == Mode::Narrow {
        return rail(app, f);
    }
    let p = app.look.p;
    let current = app.page.section();
    let head = container(
        row![
            icon(Icon::Mark, 26.0, p.on, true),
            label(s::APP, BRAND, p.on)
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    )
    .padding(Padding::from([0.0, 6.0]))
    .height(Length::Fixed(40.0))
    .center_y(Length::Fixed(40.0));

    let mut items = column![].spacing(2);
    for (i, page) in app.sidebar_pages().iter().enumerate() {
        let on = current.as_ref() == Some(page);
        items = items.push(hover(item(app, page, on), key_hint(app, on, i + 1)));
    }
    let settings = item(app, &Page::Settings, app.page == Page::Settings);
    let mut col = column![
        head,
        Space::new().height(10),
        search_field(app),
        Space::new().height(10),
        // Short windows scroll the pages; the search field and Settings stay.
        scrollable(items)
            .direction(scrollable::Direction::Vertical(
                scrollable::Scrollbar::new().width(0).scroller_width(0),
            ))
            .height(Length::Fill),
    ]
    .width(Length::Fill);
    if let Some(a) = analysis(app) {
        col = col.push(a);
    }
    container(col.push(settings))
        .padding(Padding {
            top: 14.0 + f.top,
            right: 12.0,
            bottom: 12.0,
            left: 12.0,
        })
        .width(Length::Fixed(size::SIDEBAR))
        .height(Length::Fill)
        .into()
}

/// While the library is analysed (or the analysis waits): a quiet line with a bar above
/// Settings; a click opens the analysis' settings.
fn analysis(app: &App) -> Option<El<'_>> {
    use lj_app_analysis::State as A;
    let p = app.look.p;
    let st = &app.x.analysis;
    if st.total == 0 {
        return None;
    }
    let words = match st.state {
        A::Syncing | A::Loading | A::Running | A::Finishing => {
            s::analysis_sidebar(st.done, st.total)
        }
        A::Paused => s::analysis_sidebar_paused().to_string(),
        A::WaitingBattery => s::analysis_waiting_battery().to_string(),
        _ => return None,
    };
    let inner = column![
        para(words, CAPTION, p.dim),
        super::settings::bar(app, st.done as f32 / st.total as f32),
    ]
    .spacing(6);
    Some(
        button(inner)
            .padding(Padding::from([8.0, 10.0]))
            .width(Length::Fill)
            .style(styles::row_button(app.look, p.dim, false, app.look.r(10.0)))
            .on_press(Message::X(crate::app::extra::X::OpenAnalysis))
            .into(),
    )
}

fn item<'a>(app: &'a App, page: &Page, on: bool) -> El<'a> {
    let p = app.look.p;
    let fg = if on { p.on } else { p.dim };
    let font = if on { SEMIBOLD } else { REGULAR };
    button(
        container(
            row![
                icon(page_icon(page), 20.0, fg, on),
                label(page_name(page), Type::new(14.0, 20.0, font), fg),
            ]
            .spacing(12)
            .align_y(Alignment::Center),
        )
        .center_y(Length::Fixed(36.0)),
    )
    .padding(Padding::from([0.0, 10.0]))
    .width(Length::Fill)
    .height(Length::Fixed(36.0))
    .style(styles::row_button(app.look, fg, on, app.look.r(10.0)))
    .on_press(Message::Go(page.clone()))
    .into()
}

/// A page's key (⌘1, Ctrl 1…) at the right end of its item while the pointer is on it, in the
/// search field's key chip: in the item itself, so it covers nothing beside the sidebar (a
/// tooltip there lay over the page, the Statistics figures among them). A name too long for the
/// chip beside it runs under the chip's own ground, the hovered item's colour.
fn key_hint<'a>(app: &'a App, on: bool, n: usize) -> El<'a> {
    let p = app.look.p;
    let ground = crate::theme::styles::mix(p.bg, if on { p.sel } else { p.hover }, 1.0);
    container(
        container(kbd(p, &format!("{} {n}", primary_key())))
            .padding(Padding {
                left: 8.0,
                ..Padding::ZERO
            })
            .style(styles::surface(ground)),
    )
    .padding(Padding::from([0.0, 10.0]))
    .align_right(Length::Fill)
    .center_y(Length::Fixed(36.0))
    .into()
}

/// What the empty search field says: "Search library", or "Search" where the language's longer
/// words do not fit beside the key hint (a placeholder is not cut with "…", it is cut off).
fn search_placeholder() -> &'static str {
    let long = s::search_placeholder();
    if crate::ui::widgets::clip::width_of(long, SEARCH) <= search_room() {
        long
    } else {
        s::search()
    }
}

/// The room the search field leaves its words: the sidebar less its padding, the field's
/// padding, the magnifier, the gaps and the key hint (`search_field`).
fn search_room() -> f32 {
    let field = size::SIDEBAR - 12.0 - 12.0;
    let hint =
        crate::ui::widgets::clip::width_of(&format!("{} K", primary_key()), KBD) + 12.0 + 2.0;
    field - 12.0 - 10.0 - 18.0 - 8.0 - 8.0 - hint
}

/// The search field's words, and the key hint's.
const SEARCH: Type = Type::new(13.0, 18.0, REGULAR);
const KBD: Type = Type::new(11.0, 16.0, REGULAR);

/// The search field: 36 high, fully rounded, Ctrl K hint (or ✕ while there is a query).
pub fn search_field(app: &App) -> El<'_> {
    let p = app.look.p;
    let input = text_input(search_placeholder(), &app.search)
        .id(SEARCH_FIELD)
        .on_input(Message::SearchInput)
        .on_submit(Message::SearchSubmit)
        .padding(0)
        .size(13)
        .line_height(iced::widget::text::LineHeight::Absolute(18.0.into()))
        .font(REGULAR)
        .width(Length::Fill);
    let look = styles::bare_input(p);
    let input = text_field(input, &app.search, SEARCH, true, look);
    let tail: El<'_> = if app.search.is_empty() {
        kbd(p, &format!("{} K", primary_key()))
    } else {
        icon_button_under(
            Icon::Close,
            24.0,
            16.0,
            p.dim,
            None,
            true,
            Some(Message::Back),
            "",
            p,
        )
    };
    container(
        row![icon(Icon::Search, 18.0, p.dim, true), input, tail]
            .spacing(8)
            .align_y(Alignment::Center),
    )
    .padding(Padding {
        top: 0.0,
        right: 10.0,
        bottom: 0.0,
        left: 12.0,
    })
    .height(Length::Fixed(36.0))
    .center_y(Length::Fixed(36.0))
    .style(styles::rounded(p.field, 18.0))
    .into()
}

/// The narrow window's rail: the mark, search, and the pages as icons.
fn rail<'a>(app: &'a App, f: &Frame) -> El<'a> {
    let p = app.look.p;
    let current = app.page.section();
    // 570 px hold the rail with its gaps; shorter windows lose the gaps, then scroll the pages.
    let roomy = f.body_height() >= 570.0;
    let gap = if roomy { 4.0 } else { 0.0 };
    let mut pages = column![].spacing(gap).align_x(Alignment::Center);
    for page in app.sidebar_pages().iter() {
        pages = pages.push(rail_item(app, page, current.as_ref() == Some(page)));
    }
    let pages = scrollable(pages)
        .direction(scrollable::Direction::Vertical(
            scrollable::Scrollbar::new().width(0).scroller_width(0),
        ))
        .height(Length::Fill);
    let col = column![
        container(icon(Icon::Mark, 26.0, p.on, true)).center(Length::Fixed(40.0)),
        Space::new().height(if roomy { 10.0 } else { 2.0 }),
        icon_button_under(
            Icon::Search,
            40.0,
            20.0,
            p.on,
            None,
            true,
            Some(Message::Go(Page::Search)),
            s::search(),
            p
        ),
        Space::new().height(if roomy { 10.0 } else { 2.0 }),
        pages,
        Space::new().height(gap),
        rail_item(app, &Page::Settings, app.page == Page::Settings),
    ]
    .align_x(Alignment::Center);
    container(col)
        .padding(Padding {
            top: 14.0 + f.top,
            right: 12.0,
            bottom: 12.0,
            left: 12.0,
        })
        .width(Length::Fixed(size::RAIL))
        .height(Length::Fill)
        .into()
}

fn rail_item<'a>(app: &'a App, page: &Page, on: bool) -> El<'a> {
    let p = app.look.p;
    let fg = if on { p.on } else { p.dim };
    let b = button(container(icon(page_icon(page), 20.0, fg, on)).center(Length::Fixed(40.0)))
        .padding(0)
        .width(Length::Fixed(40.0))
        .height(Length::Fixed(40.0))
        .style(styles::row_button(app.look, fg, on, app.look.r(12.0)))
        .on_press(Message::Go(page.clone()));
    tip(b, page_name(page), p, tooltip::Position::Right)
}

pub fn _body() -> Type {
    BODY
}

#[cfg(test)]
mod tests {
    /// In every language the empty search field's words fit beside the key hint (Roboto, as
    /// the window draws them).
    #[test]
    fn the_search_fields_words_fit_in_every_language() {
        use crate::i18n::{self, Lang};
        use crate::ui::widgets::clip::width_of;
        iced::advanced::graphics::text::font_system()
            .write()
            .expect("font system")
            .load_font(std::borrow::Cow::Borrowed(crate::ROBOTO));
        for l in Lang::ALL {
            i18n::set(l);
            let words = super::search_placeholder();
            let w = width_of(words, super::SEARCH);
            let room = super::search_room();
            assert!(
                w <= room,
                "{l:?}: {words} is {w} wide, the field leaves {room}"
            );
        }
        i18n::set(Lang::En);
        assert_eq!(super::search_placeholder(), "Search library");
    }
}
