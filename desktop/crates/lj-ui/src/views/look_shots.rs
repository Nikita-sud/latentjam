// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Settings → Appearance's Player colors, Pure black, Cloud and Player background, clicked in the
//! real window at the pinned clock, over an empty data folder in a temporary folder. The window
//! plays into nothing (no sound device is opened); the playing track is set as the player would.

use std::sync::Arc;
use std::time::{Duration, Instant};

use iced::{Point, Size};
use lj_backup::settings::{CloudStrength, PlayerBackground, TrackColorMode};
use lj_player::TrackDescriptor;

use super::sound_shots::{click, deps, press_switch, renderer, scratch, texts, tracks};
use crate::app::extra::{Section, X};
use crate::app::library::Lib;
use crate::app::look::{accent_color, backdrop_thumb, Lk};
use crate::app::{App, Message, Page};
use crate::covers::Done;
use crate::settings::ThemePref;
use crate::strings as s;
use crate::theme::accent::{contrast, identity_seed, to_container};
use crate::theme::{rgb, Pal};

/// Clicks the last text `words` on screen and answers what the click gives.
fn click_words(r: &iced::Renderer, a: &App, words: &str) -> Vec<Message> {
    let shown = texts(r, a);
    let b = shown
        .iter()
        .rev()
        .find(|(t, _)| t == words)
        .map(|(_, b)| *b)
        .unwrap_or_else(|| panic!("{words:?} is not on the page: {shown:?}"));
    click(r, a, Point::new(b.center_x(), b.center_y()))
}

fn apply(a: &mut App, messages: Vec<Message>) {
    assert!(!messages.is_empty(), "the click gave nothing");
    for m in messages {
        let _ = a.update(m);
    }
}

fn press(r: &iced::Renderer, a: &mut App, words: &str) {
    let m = click_words(r, a, words);
    apply(a, m);
}

fn shows(r: &iced::Renderer, a: &App, words: &str) -> bool {
    texts(r, a).iter().any(|(t, _)| t == words)
}

/// The accent once its fade has run.
fn settled(a: &App) -> crate::theme::accent::Accent {
    a.fade.at(Instant::now() + Duration::from_secs(1))
}

#[test]
fn appearance_sets_player_colors_pure_black_the_cloud_and_the_blurred_cover() {
    let root = scratch("look");
    let r = renderer();
    let (mut a, _) = App::boot(deps(&root));
    a.set_clock(super::smart_shots::stand_clock());
    let t = tracks();
    let lib = Lib::build(Arc::from(t.clone()));
    let _ = a.update(Message::LibraryReady(a.scan_generation, Arc::new(lib)));
    a.size = Size::new(1280.0, 2400.0);
    let _ = a.update(Message::Go(Page::Settings));
    let _ = a.update(Message::X(X::Section(Section::Appearance)));
    // A playing track. Its file is not there, so the cover workers find no picture: under
    // Artwork it wears its identity colour, as a coverless track does on the phone.
    let queue: Vec<TrackDescriptor> = t[..4].iter().map(TrackDescriptor::from).collect();
    a.ps.track = Some(queue[0].clone());
    a.ps.queue = Arc::from(queue);
    let key = a.playing_key().expect("a library track");
    let _ = a.update(Message::Covers(vec![Done::None { key }]));
    let p = a.look.p;
    let own = to_container(identity_seed(&t[0].id.0), true);
    assert_eq!(settled(&a).container, own);

    // The phone's defaults: Artwork, Normal, Cloud, no Pure black; the four sections show.
    assert_eq!(a.track_color_mode(), TrackColorMode::Dynamic);
    assert_eq!(a.cloud_strength(), CloudStrength::Normal);
    assert_eq!(a.player_background(), PlayerBackground::Cloud);
    for words in [
        s::track_colors().to_uppercase(),
        s::cloud().to_uppercase(),
        s::player_background().to_uppercase(),
        s::color_dynamic_body().to_string(),
        s::pure_black().to_string(),
    ] {
        assert!(shows(&r, &a, &words), "{words:?}");
    }
    // SMART is not offered: the window cannot read the sound analysis' vectors.
    assert!(!shows(&r, &a, s::color_smart()));

    // Theme: the player keeps the theme's own colour whatever plays.
    press(&r, &mut a, s::color_theme());
    assert_eq!(a.settings.track_colors, "theme");
    assert_eq!(settled(&a).container, p.primary_container);
    assert!(shows(&r, &a, s::color_theme_body()));

    // Custom: the palette, the listener's colour on the player and on the controls.
    press(&r, &mut a, s::color_custom());
    assert_eq!(a.settings.track_colors, "custom");
    let first = accent_color(0xFFD8343F);
    assert_eq!(settled(&a).container, to_container(first, true));
    assert_ne!(a.look.p.control, p.primary);
    assert!(contrast(a.look.p.on_control, a.look.p.control) >= 4.5);
    let _ = a.update(Message::Look(Lk::Accent(0xFF3E8EDE)));
    assert_eq!(a.settings.custom_accent, 0xFF3E8EDE);
    assert_eq!(settled(&a).container, to_container(rgb(0x3E8EDE), true));
    // A colour outside the palette is refused.
    let _ = a.update(Message::Look(Lk::Accent(0xFF123456)));
    assert_eq!(a.settings.custom_accent, 0xFF3E8EDE);
    // Back to Artwork: the cover's colour, the controls neutral.
    press(&r, &mut a, s::color_dynamic());
    assert_eq!(settled(&a).container, own);
    assert_eq!(a.look.p.control, p.primary);

    // Pure black: the dark floor goes black, and back.
    for on in [true, false] {
        let m = press_switch(&r, &a, s::pure_black(), s::pure_black_body());
        apply(&mut a, m);
        assert_eq!(a.settings.pure_black, on);
        assert_eq!(a.look.p.bg, if on { rgb(0) } else { Pal::DARK.bg });
    }
    // The light theme has no Pure black: the switch goes, and a black floor is not kept.
    let _ = a.update(Message::Look(Lk::PureBlack(true)));
    let _ = a.update(Message::SetTheme(ThemePref::Light));
    assert!(!shows(&r, &a, s::pure_black()));
    assert_eq!(a.look.p, Pal::LIGHT);
    let _ = a.update(Message::SetTheme(ThemePref::Dark));
    assert_eq!(a.look.p.bg, rgb(0));
    let _ = a.update(Message::Look(Lk::PureBlack(false)));

    // Cloud: Off clears it, Vivid makes it denser, Normal is the phone's 26 %.
    press(&r, &mut a, s::cloud_off());
    assert_eq!(a.settings.cloud, "off");
    assert_eq!(a.paints().cloud.a, 0.0);
    press(&r, &mut a, s::cloud_vivid());
    let vivid = a.paints().cloud.a;
    press(&r, &mut a, s::cloud_normal());
    assert!((a.paints().cloud.a - 0.26).abs() < 1e-6);
    assert!(vivid > a.paints().cloud.a);

    // Player background: the blurred cover once its picture is read; the cloud until then.
    // The picture is handed over as the cover workers hand one over.
    press(&r, &mut a, s::player_background_cover());
    assert_eq!(a.settings.player_background, "cover");
    assert!(a.backdrop().is_none(), "nothing read yet");
    assert_eq!(a.player_background(), PlayerBackground::BlurredCover);
    let source: Vec<u8> = (0..24 * 24).flat_map(|_| [250, 250, 250, 255]).collect();
    let _ = a.update(Message::Covers(vec![Done::Image {
        thumb: backdrop_thumb(key),
        rgba: Arc::new(source),
    }]));
    let dim = a.backdrop().expect("the backdrop").dim;
    // A near-white cover needs more of the floor than the phone's 55 % for the words to hold.
    assert!(dim > 0.55 && dim <= 1.0, "{dim}");
    // The big player draws over it with its words.
    let _ = a.update(Message::BigPlayer(true));
    assert!(!texts(&r, &a).is_empty());
    // The light theme dims it again for its own floor.
    let _ = a.update(Message::SetTheme(ThemePref::Light));
    let light = a.backdrop().expect("the backdrop, light");
    assert!(!light.dark);
    // Another track: the cloud until its picture comes.
    a.ps.track = Some(TrackDescriptor::from(&t[1]));
    assert!(a.backdrop().is_none());

    // Everything is in the settings file for the next start.
    drop(a);
    std::thread::sleep(Duration::from_millis(200));
    let saved = crate::settings::Settings::load(&root.join("data"));
    assert_eq!(saved.track_colors, "dynamic");
    assert_eq!(saved.custom_accent, 0xFF3E8EDE);
    assert_eq!(saved.cloud, "normal");
    assert_eq!(saved.player_background, "cover");
    let _ = std::fs::remove_dir_all(&root);
}
