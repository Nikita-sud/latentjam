// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The For You page (ForYouTab.kt, the boards' For You): the hero card, then rows of cards that
//! scroll across (Shift and the wheel, a trackpad, or the arrows that show at a row's ends while
//! the pointer is over it), and the page of a collection opened from a card. Only the covers on
//! screen are asked for; the page draws nothing while nothing changes.

use iced::widget::{column, container, mouse_area, row, scrollable, stack, Space};
use iced::{gradient, Alignment, Background, Border, Length, Padding, Radians};

use super::pages::{header, main_area, track_head, Head};
use super::rows::{item, song_row, virtual_list};
use super::El;
use crate::app::foryou::{
    cards_in_view, row_id, row_width, section_top, Fy, CARDS_H, CARD_GAP, CARD_PAD, CARD_W, COVER,
    HEADING_H, HERO_BLOCK, HERO_COVER, HERO_H, HERO_MAX, ROW_PAD, SECTION_H,
};
use crate::app::{App, Message, MAIN_LIST};
use crate::i18n::{dots, rtl, upper};
use crate::strings as s;
use crate::theme::styles::{self, Kind};
use crate::theme::{alpha, Type, BODY, MEDIUM, SECONDARY, SEMIBOLD};
use crate::ui::components::{
    cover, empty_state, icon_button, kind_button, kind_button_width, label,
};
use crate::ui::icons::Icon;
use crate::ui::layout::Frame;
use crate::ui::widgets::clip::clip;
use crate::ui::widgets::mirror::{bar_at_end, mirror, upright};
use crate::ui::widgets::row::row as row_area;
use lj_foryou::rhythm::ForYouDaypart;
use lj_foryou::{ForYouCaption, ForYouCard, ForYouKicker, ForYouSection, ForYouSectionKind};

fn fy(m: Fy) -> Message {
    Message::ForYou(m)
}

/// A row's heading (`ForYouSection.title()`): the words in capitals, an artist's name as written.
fn heading(section: &ForYouSection) -> String {
    match section.kind {
        ForYouSectionKind::Continue => upper(s::for_you_continue()),
        ForYouSectionKind::Daypart => upper(match section.daypart {
            Some(ForYouDaypart::Morning) => s::for_you_mornings(),
            Some(ForYouDaypart::Day) => s::for_you_afternoons(),
            Some(ForYouDaypart::Evening) => s::for_you_evenings(),
            Some(ForYouDaypart::Night) | None => s::for_you_late_nights(),
        }),
        ForYouSectionKind::WorthRevisiting => upper(s::for_you_worth_revisiting()),
        ForYouSectionKind::OnARoll => {
            s::for_you_on_repeat(section.subject.as_deref().unwrap_or_default())
        }
        ForYouSectionKind::Worlds => upper(s::for_you_worlds()),
        ForYouSectionKind::NeverPlayed => upper(s::for_you_never_played()),
    }
}

fn kicker(k: &ForYouKicker) -> String {
    upper(&match k {
        ForYouKicker::Resume => s::for_you_resume().to_string(),
        ForYouKicker::PlayedTimes(n) => s::for_you_played_times(*n),
        ForYouKicker::NeverPlayed => s::for_you_never_played().to_string(),
    })
}

/// A card's second line: the artist, and why the card is here.
fn caption(card: &ForYouCard) -> String {
    let artist = match &card.collection {
        // A mixed collection is not credited to its cover's artist.
        Some(c) => {
            let mut one: Option<&str> = None;
            let mut mixed = false;
            for a in c
                .tracks
                .iter()
                .filter_map(|t| t.artist.as_deref())
                .filter(|a| !a.trim().is_empty())
            {
                match one {
                    None => one = Some(a),
                    Some(x) if x != a => mixed = true,
                    _ => {}
                }
            }
            if mixed {
                None
            } else {
                one.map(str::to_string)
            }
        }
        None => Some(
            card.track
                .artist
                .clone()
                .filter(|a| !a.trim().is_empty())
                .unwrap_or_else(|| s::unknown_artist().to_string()),
        ),
    };
    let reason = match (&card.caption, &card.collection) {
        (Some(ForYouCaption::PlayedBefore(n)), _) => Some(s::for_you_played_before(*n)),
        (Some(ForYouCaption::TrackCount(n)), _) => Some(s::tracks(*n)),
        (Some(ForYouCaption::LeftTurnFrom(t)), _) => Some(s::for_you_if_you_like(t)),
        (None, Some(c)) => Some(s::tracks(c.tracks.len())),
        (None, None) => None,
    };
    let parts: Vec<String> = [artist, reason].into_iter().flatten().collect();
    dots(&parts)
}

/// The For You page.
pub fn view<'a>(app: &'a App, f: &Frame) -> El<'a> {
    let p = app.look.p;
    let mut h = Head::new(s::tab_for_you());
    h.right = vec![(
        kind_button(
            app.look,
            Kind::Text,
            s::refresh(),
            None,
            36.0,
            Some(fy(Fy::Refresh)),
        ),
        kind_button_width(Kind::Text, s::refresh(), false),
    )];
    h.shuffle = true;
    let head = header(app, h);
    let Some(shown) = app.fy.shown.as_ref() else {
        // Being built (a moment), or the history could not be read: nothing to say yet.
        return main_area(app, head, Space::new().height(Length::Fill).into(), false);
    };
    let page = &shown.page;
    if page.is_empty() {
        return main_area(
            app,
            head,
            empty_state(p, s::for_you_empty(), "", None),
            false,
        );
    }
    let scroll = app.list.scroll;
    let height = app.list_height();
    let width = f.content;
    let cursor = app.fy.cursor;
    let mut col = column![].width(Length::Fill);
    let has_hero = page.hero.is_some();
    let mut count = 0usize;
    if let Some(hero) = &page.hero {
        let selected = cursor == Some(0);
        col = col.push(hero_card(app, hero, scroll < HERO_BLOCK, selected));
        count += 1;
    }
    for (i, section) in page.sections.iter().enumerate() {
        let top = section_top(has_hero, i);
        // Covers are asked for only for the rows on screen and the next one.
        let near = top + SECTION_H > scroll - SECTION_H && top < scroll + height + SECTION_H;
        col = col.push(
            container(label(
                heading(section),
                Type::new(12.0, 16.0, MEDIUM),
                p.dim,
            ))
            .padding(Padding {
                top: 16.0,
                right: 18.0,
                bottom: 6.0,
                left: 18.0,
            })
            .height(Length::Fixed(HEADING_H)),
        );
        col = col.push(shelf(app, i, section, near, width, cursor, count));
        count += section.cards.len();
    }
    col = col.push(Space::new().height(Length::Fixed(16.0)));
    let body = bar_at_end(
        scrollable(col)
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
    main_area(app, head, body, true)
}

/// The hero: the accent's wash, the cover, why this one leads, and Play.
fn hero_card<'a>(
    app: &'a App,
    hero: &'a lj_foryou::ForYouHero,
    on_screen: bool,
    selected: bool,
) -> El<'a> {
    let p = app.look.p;
    let paints = app.paints();
    let song = app.lib.by_id.get(hero.track.id.as_str()).copied();
    let picture = song
        .filter(|_| on_screen)
        .and_then(|i| app.thumb(i, (HERO_COVER, 16.0)));
    let title = hero
        .track
        .title
        .clone()
        .unwrap_or_else(|| s::untitled().to_string());
    let artist = hero
        .track
        .artist
        .clone()
        .unwrap_or_else(|| s::unknown_artist().to_string());
    let words = column![
        clip(kicker(&hero.kicker), Type::new(12.0, 16.0, MEDIUM)).color(paints.ink),
        Space::new().height(4),
        clip(title, Type::new(16.0, 22.0, SEMIBOLD)).color(p.on),
        clip(artist, SECONDARY).color(p.dim),
    ]
    .width(Length::Fill);
    let play = icon_button(
        Icon::PlayArrow,
        48.0,
        26.0,
        p.on_control,
        Some(p.control),
        true,
        Some(fy(Fy::Hero)),
        s::play(),
        p,
    );
    let radius = app.look.r(24.0);
    // Strongest behind the cover, whichever side it is on.
    let quarter = std::f32::consts::FRAC_PI_2;
    let wash = gradient::Linear::new(Radians(if rtl() { 3.0 * quarter } else { quarter }))
        .add_stop(0.0, alpha(paints.vivid, 0.22))
        .add_stop(1.0, alpha(paints.vivid, 0.05));
    let border = alpha(paints.ink, 0.16);
    let inner = container(
        row![
            cover(p, picture, HERO_COVER, app.look.r(16.0), 1.0),
            words,
            play
        ]
        .spacing(16)
        .align_y(Alignment::Center),
    )
    .padding(16)
    .height(Length::Fixed(HERO_H))
    .width(Length::Fill)
    .style(move |_| container::Style {
        background: Some(Background::Gradient(wash.into())),
        border: Border {
            color: border,
            width: 1.0,
            radius: radius.into(),
        },
        ..container::Style::default()
    });
    let card = row_area(inner)
        .hover(p.hover)
        .radius(radius)
        .background(selected.then_some(p.sel))
        .on_press(|_| fy(Fy::Hero));
    container(ring(card.into(), selected, app.focus_ring(), radius))
        .padding(Padding {
            top: 0.0,
            right: 18.0,
            bottom: HERO_BLOCK - HERO_H,
            left: 18.0,
        })
        .max_width(HERO_MAX + 36.0)
        .into()
}

/// One row of cards, scrolling across.
fn shelf<'a>(
    app: &'a App,
    i: usize,
    section: &'a ForYouSection,
    near: bool,
    width: f32,
    cursor: Option<usize>,
    first: usize,
) -> El<'a> {
    let p = app.look.p;
    let x = app.fy.row_x.get(&i).copied().unwrap_or(0.0);
    let shown = if near {
        let r = cards_in_view(section.cards.len(), x, width);
        // One card more at each end, so a step across shows covers already read.
        r.start.saturating_sub(1)..(r.end + 1).min(section.cards.len())
    } else {
        0..0
    };
    let mut cards = row![].spacing(CARD_GAP);
    for (j, card) in section.cards.iter().enumerate() {
        let selected = cursor == Some(first + j);
        cards = cards.push(card_view(app, i, j, card, shown.contains(&j), selected));
    }
    // Right to left the row starts at its right end and its offset is counted from there: the
    // list itself stays as it is, its cards are mirrored.
    let bar = scrollable::Scrollbar::new().width(0).scroller_width(0);
    let bar = if rtl() {
        bar.anchor(scrollable::Anchor::End)
    } else {
        bar
    };
    let mut cards = container(cards).padding(Padding::from([0.0, ROW_PAD]));
    let full = row_width(section.cards.len());
    if rtl() {
        // A few cards start at the right too.
        cards = cards.width(Length::Fixed(full.max(width)));
    }
    let cards = mirror(cards);
    let strip = scrollable(cards)
        .id(row_id(i))
        .on_scroll(move |v| fy(Fy::RowScrolled(i, v)))
        .direction(scrollable::Direction::Horizontal(bar))
        .width(Length::Fill)
        .height(Length::Fixed(CARDS_H));
    let mut layers = stack![upright(strip)];
    if app.fy.hover == Some(i) {
        let arrow = |icon: Icon, words: &'static str, forward: bool| {
            container(icon_button(
                icon,
                36.0,
                22.0,
                p.on,
                Some(p.high),
                true,
                Some(fy(Fy::Step(i, forward))),
                words,
                p,
            ))
            .padding(Padding {
                top: CARD_PAD + COVER / 2.0 - 18.0,
                right: 8.0,
                bottom: 0.0,
                left: 8.0,
            })
        };
        // The words name the side of the window the arrow is on.
        let (back, on) = if rtl() {
            (s::scroll_right(), s::scroll_left())
        } else {
            (s::scroll_left(), s::scroll_right())
        };
        let mut arrows = row![].width(Length::Fill);
        if x > 0.5 {
            arrows = arrows.push(arrow(Icon::ChevronLeft, back, false));
        }
        arrows = arrows.push(Space::new().width(Length::Fill));
        if x + width < full - 0.5 {
            arrows = arrows.push(arrow(Icon::ChevronRight, on, true));
        }
        layers = layers.push(arrows);
    }
    mouse_area(layers)
        .on_enter(fy(Fy::Hover(Some(i))))
        .on_exit(fy(Fy::Hover(None)))
        .into()
}

/// One card: the cover (with Play on a collection's), the title, the caption.
fn card_view<'a>(
    app: &'a App,
    i: usize,
    j: usize,
    card: &'a ForYouCard,
    on_screen: bool,
    selected: bool,
) -> El<'a> {
    let p = app.look.p;
    let radius = app.look.r(16.0);
    let song = app.lib.by_id.get(card.track.id.as_str()).copied();
    let picture = song
        .filter(|_| on_screen)
        .and_then(|s| app.thumb(s, (COVER, 16.0)));
    let art = cover(p, picture, COVER, radius, 1.0);
    let art: El<'a> = if card.collection.is_some() {
        stack![
            art,
            container(icon_button(
                Icon::PlayArrow,
                40.0,
                22.0,
                p.on_control,
                Some(p.control),
                true,
                Some(fy(Fy::PlayCollection(i, j))),
                s::play(),
                p,
            ))
            .padding(8)
            .width(Length::Fixed(COVER))
            .height(Length::Fixed(COVER))
            .align_x(Alignment::End)
            .align_y(Alignment::End)
        ]
        .into()
    } else {
        art
    };
    let title = match &card.collection {
        Some(c) => c.title.clone(),
        None => card
            .track
            .title
            .clone()
            .unwrap_or_else(|| s::untitled().to_string()),
    };
    let body = container(
        column![
            art,
            Space::new().height(8),
            clip(title, BODY).color(p.on),
            clip(caption(card), SECONDARY).color(p.dim),
        ]
        .width(Length::Fixed(COVER)),
    )
    .padding(CARD_PAD)
    .width(Length::Fixed(CARD_W));
    let area = row_area(body)
        .hover(p.hover)
        .radius(radius)
        .background(selected.then_some(p.sel))
        .on_press(move |_| fy(Fy::Card(i, j)))
        .on_context(move |at| fy(Fy::Context(i, j, at)));
    ring(area.into(), selected, app.focus_ring(), radius)
}

/// The card under the keys: a ring in the accent around it, drawn over its edge so nothing moves
/// (the selection's wash alone hardly shows on the hero's own wash, nor on a cover).
fn ring<'a>(el: El<'a>, selected: bool, color: iced::Color, radius: f32) -> El<'a> {
    if !selected {
        return el;
    }
    stack![
        el,
        container(Space::new())
            .width(Length::Fill)
            .height(Length::Fill)
            .style(move |_| container::Style {
                border: Border {
                    color,
                    width: 2.0,
                    radius: radius.into(),
                },
                ..container::Style::default()
            })
    ]
    .into()
}

/// A collection opened from a card: its tracks, as an album's page lists them.
pub fn mix<'a>(app: &'a App, f: &Frame) -> El<'a> {
    let title = (app.fy.mix.as_ref()).map_or_else(|| s::tab_for_you().into(), |m| m.1.clone());
    let count = app.list.sections.count();
    let head = track_head(app, title, s::tracks(count), true, false);
    let album_w = f
        .album_column(false)
        .then(|| (f.list_width(false) * 0.3).round());
    let offsets = app.item_offsets();
    let list = virtual_list(app, &offsets, None, |n| {
        item(app, n, |k, song| song_row(app, k, song, album_w, true))
    });
    main_area(
        app,
        head,
        container(list)
            .padding(Padding {
                top: 0.0,
                right: 4.0,
                bottom: 0.0,
                left: 12.0,
            })
            .into(),
        true,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{set, Lang};

    #[test]
    fn capitals_are_the_languages_own() {
        set(Lang::Tr);
        let words = kicker(&ForYouKicker::NeverPlayed);
        set(Lang::En);
        assert_eq!(words, "HİÇ ÇALINMADI");
        assert_eq!(kicker(&ForYouKicker::NeverPlayed), "NEVER PLAYED");
    }
}
