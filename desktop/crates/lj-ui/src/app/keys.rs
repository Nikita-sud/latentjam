// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The memo's key table as a pure function: a key and its modifiers to an action. Ctrl becomes ⌘
//! on macOS, Delete becomes ⌘⌫, Back is ⌘[ (Backspace is left alone there), and F11 belongs to
//! the system's own Enter Full Screen. Only keys no text field took reach this.

use iced::keyboard::key::{Code, Named, Physical};
use iced::keyboard::{Key, Modifiers};

use crate::i18n::rtl;
use crate::ui::selection::Step;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Toggle,
    Next,
    Previous,
    /// Seconds.
    Seek(i64),
    /// A change of the volume, 0..1.
    Volume(f32),
    Mute,
    Mode,
    Repeat,
    Queue,
    Lyrics,
    BigPlayer,
    Search,
    /// The sidebar's n-th page (0-based).
    Tab(usize),
    Settings,
    AddFolder,
    Refresh,
    Move(Step, bool),
    Enter,
    SelectAll,
    Delete,
    /// Shift+Del (⇧⌘⌫ on macOS): the selected tracks' files to the Trash, after asking.
    DeleteFromDevice,
    /// Alt+↑ / Alt+↓ in the queue: -1 / +1.
    MoveItem(i32),
    Back,
    Escape,
    Fullscreen,
    /// F: the selected tracks, else the playing one, to or from favorites.
    Favorite,
    /// Ctrl+I / ⌘I.
    Info,
    /// Ctrl+E / ⌘E.
    EditTags,
    /// F2: rename the playlist that is open.
    Rename,
    /// Tab / Shift+Tab between a dialog's fields (true = backwards).
    Focus(bool),
}

impl Action {
    /// Whether a key held down goes on doing it. The rest is done once for each press: held a
    /// moment too long, a key would skip songs, take a heart back or remove one row after another.
    pub fn repeats(self) -> bool {
        matches!(
            self,
            Action::Seek(_)
                | Action::Volume(_)
                | Action::Move(..)
                | Action::MoveItem(_)
                | Action::Focus(_)
        )
    }

    /// Whether it is done in the window, which the menu bar of macOS brings back for it. The
    /// player's own commands and a new look at the folders do as well without; Esc only puts
    /// something away.
    pub fn wants_window(self) -> bool {
        !matches!(
            self,
            Action::Toggle
                | Action::Next
                | Action::Previous
                | Action::Seek(_)
                | Action::Volume(_)
                | Action::Mute
                | Action::Mode
                | Action::Repeat
                | Action::Favorite
                | Action::Refresh
                | Action::Escape
        )
    }
}

/// A play as the seek line shows it: the song, and the number of its start
/// (`PlayerState::play_number`).
pub type Play = (Option<String>, Option<i64>);

/// Whether what began in `held` goes on while `now` is shown: the same play.
fn goes_on(held: &mut Play, now: &Play) -> bool {
    if held.0 == now.0 && held.1.is_none() {
        // Pressed while the song was being opened: this is its start.
        held.1 = now.1;
    }
    *held == *now
}

/// A seek that goes on: an arrow held down, or the wheel turned without a pause.
///
/// It belongs to the play it began in and is spent at an end of the song. A song run to its end
/// goes on to the next one, or begins again under Repeat one, and what still comes of the same
/// press would run through that one too.
#[derive(Debug, Default)]
pub struct HeldSeek(Option<Held>);

#[derive(Debug)]
struct Held {
    play: Play,
    forward: bool,
    spent: bool,
}

impl HeldSeek {
    /// Whether this step may seek in `play`. `again`: it is a repeat, not a new press; one the
    /// other way is a press of its own.
    pub fn moves(&mut self, play: Play, forward: bool, again: bool) -> bool {
        match &mut self.0 {
            None if again => false,
            Some(held) if again && held.forward == forward => {
                held.spent |= !goes_on(&mut held.play, &play);
                !held.spent
            }
            _ => {
                self.0 = Some(Held {
                    play,
                    forward,
                    spent: false,
                });
                true
            }
        }
    }

    /// An end of the song is reached: only a new press seeks again.
    pub fn spend(&mut self) {
        if let Some(held) = &mut self.0 {
            held.spent = true;
        }
    }

    /// Another key was pressed.
    pub fn end(&mut self) {
        self.0 = None;
    }
}

/// A seek line on screen, told from the others: in the big player or not, a picture of its own
/// or not (`crate::patch`), over the blurred cover or not. Another one is another widget, and a
/// drag of the one before never says that it ended.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SeekLine {
    pub big: bool,
    pub picture: bool,
    pub backdrop: bool,
}

/// The seek line held by the pointer, from the first place it is dragged to until it is let go.
///
/// It belongs to the play it began in, as the phone's (PlayerSeekBar.kt keys the held place on
/// the song and its row in the queue): once another one is shown, what still comes of the same
/// drag seeks nothing, its end included.
#[derive(Debug)]
pub struct HeldLine {
    play: Play,
    line: Option<SeekLine>,
    lost: bool,
}

impl HeldLine {
    pub fn new(play: Play, line: Option<SeekLine>) -> HeldLine {
        HeldLine {
            play,
            line,
            lost: false,
        }
    }

    /// Whether the drag still seeks while `play` is shown.
    pub fn seeks(&mut self, play: &Play) -> bool {
        self.lost |= !goes_on(&mut self.play, play);
        !self.lost
    }

    /// Whether the line it holds is the one on screen.
    pub fn is_on(&self, line: Option<SeekLine>) -> bool {
        self.line == line
    }
}

/// The key as the table reads it, whatever layout is on. A character outside ASCII (a Cyrillic,
/// Greek, Hebrew… layout) becomes the Latin character of the same physical key on a US keyboard,
/// so ⌘K, M, R and the rest work, as in other desktop apps. "/" is the key that `typed` it, with
/// Shift or without, and with Ctrl or ⌘ the digits are the digit keys, whatever these type.
pub fn layout_free(key: Key, typed: &Key, physical: Physical, m: Modifiers) -> Key {
    let Key::Character(c) = &key else {
        return key;
    };
    let Physical::Code(code) = physical else {
        return key;
    };
    let held = m.control() || m.logo();
    let slash = matches!(typed, Key::Character(t) if t == "/");
    if code == Code::KeyQ && c == "/" {
        // The Hebrew layout has its "/" on Q.
        return Key::Character("q".into());
    }
    if slash && !held {
        return Key::Character("/".into());
    }
    let digit = matches!(
        code,
        Code::Digit1
            | Code::Digit2
            | Code::Digit3
            | Code::Digit4
            | Code::Digit5
            | Code::Digit6
            | Code::Digit7
            | Code::Digit8
            | Code::Digit9
    );
    if c.is_ascii() && !(held && digit) {
        return key;
    }
    let latin = match code {
        Code::KeyA => "a",
        Code::KeyB => "b",
        Code::KeyC => "c",
        Code::KeyD => "d",
        Code::KeyE => "e",
        Code::KeyF => "f",
        Code::KeyG => "g",
        Code::KeyH => "h",
        Code::KeyI => "i",
        Code::KeyJ => "j",
        Code::KeyK => "k",
        Code::KeyL => "l",
        Code::KeyM => "m",
        Code::KeyN => "n",
        Code::KeyO => "o",
        Code::KeyP => "p",
        Code::KeyQ => "q",
        Code::KeyR => "r",
        Code::KeyS => "s",
        Code::KeyT => "t",
        Code::KeyU => "u",
        Code::KeyV => "v",
        Code::KeyW => "w",
        Code::KeyX => "x",
        Code::KeyY => "y",
        Code::KeyZ => "z",
        Code::Digit1 => "1",
        Code::Digit2 => "2",
        Code::Digit3 => "3",
        Code::Digit4 => "4",
        Code::Digit5 => "5",
        Code::Digit6 => "6",
        Code::Digit7 => "7",
        Code::Digit8 => "8",
        Code::Digit9 => "9",
        Code::Digit0 => "0",
        Code::Comma => ",",
        Code::Slash => "/",
        Code::BracketLeft => "[",
        _ => return key,
    };
    Key::Character(latin.into())
}

pub fn action(key: &Key, m: Modifiers, mac: bool) -> Option<Action> {
    let primary = if mac { m.logo() } else { m.control() };
    // A modifier this table does not use for the key: leave the key to the system.
    let other = if mac { m.control() } else { m.logo() };
    if other {
        return None;
    }
    let plain = !primary && !m.alt();
    match key {
        Key::Named(n) => named(*n, m, primary, plain, mac),
        Key::Character(c) => {
            let c = c.to_lowercase();
            match (c.as_str(), primary, m.alt(), m.shift()) {
                (" ", false, false, false) => Some(Action::Toggle),
                ("m", false, false, false) => Some(Action::Mute),
                ("s", false, false, false) => Some(Action::Mode),
                ("r", false, false, false) => Some(Action::Repeat),
                ("q", false, false, false) => Some(Action::Queue),
                ("l", false, false, false) => Some(Action::Lyrics),
                ("n", false, false, false) => Some(Action::BigPlayer),
                ("f", false, false, false) => Some(Action::Favorite),
                ("i", true, false, false) => Some(Action::Info),
                ("e", true, false, false) => Some(Action::EditTags),
                ("/", false, false, _) => Some(Action::Search),
                ("k" | "f", true, false, false) => Some(Action::Search),
                ("r", true, false, false) => Some(Action::Refresh),
                ("o", true, false, false) => Some(Action::AddFolder),
                ("a", true, false, false) => Some(Action::SelectAll),
                (",", true, false, false) => Some(Action::Settings),
                ("[", true, false, false) if mac => Some(Action::Back),
                (d, true, false, false) if d.len() == 1 => {
                    let n = d.chars().next()?.to_digit(10)?;
                    (1..=9).contains(&n).then(|| Action::Tab(n as usize - 1))
                }
                _ => None,
            }
        }
        _ => None,
    }
}

fn named(n: Named, m: Modifiers, primary: bool, plain: bool, mac: bool) -> Option<Action> {
    let step = |s: Step| Some(Action::Move(s, m.shift()));
    match n {
        Named::Space if plain && !m.shift() => Some(Action::Toggle),
        Named::ArrowRight if primary && !m.alt() => Some(Action::Next),
        Named::ArrowLeft if primary && !m.alt() => Some(Action::Previous),
        // The way the page's own back arrow points.
        Named::ArrowLeft if m.alt() && !primary && !rtl() => Some(Action::Back),
        Named::ArrowRight if m.alt() && !primary && rtl() => Some(Action::Back),
        Named::ArrowRight if plain => Some(Action::Seek(if m.shift() { 30 } else { 5 })),
        Named::ArrowLeft if plain => Some(Action::Seek(if m.shift() { -30 } else { -5 })),
        Named::ArrowUp if primary && !m.alt() => Some(Action::Volume(0.05)),
        Named::ArrowDown if primary && !m.alt() => Some(Action::Volume(-0.05)),
        Named::ArrowUp if m.alt() && !primary => Some(Action::MoveItem(-1)),
        Named::ArrowDown if m.alt() && !primary => Some(Action::MoveItem(1)),
        Named::ArrowUp if plain => step(Step::Up),
        Named::ArrowDown if plain => step(Step::Down),
        Named::PageUp if plain => step(Step::PageUp),
        Named::PageDown if plain => step(Step::PageDown),
        Named::Home if plain => step(Step::Home),
        Named::End if plain => step(Step::End),
        Named::Enter if plain && !m.shift() => Some(Action::Enter),
        Named::Delete if !mac && !primary && !m.alt() && !m.shift() => Some(Action::Delete),
        Named::Backspace if mac && primary && !m.alt() && !m.shift() => Some(Action::Delete),
        Named::Delete if !mac && !primary && !m.alt() && m.shift() => {
            Some(Action::DeleteFromDevice)
        }
        Named::Backspace if mac && primary && !m.alt() && m.shift() => {
            Some(Action::DeleteFromDevice)
        }
        Named::Backspace if !mac && plain && !m.shift() => Some(Action::Back),
        Named::Escape => Some(Action::Escape),
        Named::F5 if !primary => Some(Action::Refresh),
        Named::F11 if !mac => Some(Action::Fullscreen),
        Named::F2 if plain && !m.shift() => Some(Action::Rename),
        Named::Tab if !primary && !m.alt() => Some(Action::Focus(m.shift())),
        _ => None,
    }
}

/// For You's own keys, taken before the table above while For You is the page in front: plain
/// ← and → walk along a row of cards (elsewhere they seek; ↑ and ↓ go from row to row through
/// the table's moves). The answer is the direction: `true` forward, which is ← where the cards
/// run right to left. Keys with a modifier stay the
/// window's (Shift+arrows still seek by 30 s, ⌘/Ctrl+arrows still skip).
pub fn foryou_key(key: &Key, m: Modifiers) -> Option<bool> {
    if m.control() || m.logo() || m.alt() || m.shift() {
        return None;
    }
    match key {
        Key::Named(Named::ArrowLeft) => Some(rtl()),
        Key::Named(Named::ArrowRight) => Some(!rtl()),
        _ => None,
    }
}

/// The Map's own keys (the desktop design's "+ / − / 0, arrows"), taken before the table
/// above while the Map is the page in front: plain arrows move the map (elsewhere they seek),
/// "+" and "−" zoom, 0 resets the view, Tab and Shift+Tab walk the regions, Enter plays the
/// selected one. Keys with Ctrl, ⌘ or Alt stay the window's.
pub fn map_key(key: &Key, m: Modifiers, mac: bool) -> Option<crate::app::map::Key> {
    use crate::app::map::Key as K;
    let primary = if mac { m.logo() } else { m.control() };
    let other = if mac { m.control() } else { m.logo() };
    if primary || other || m.alt() {
        return None;
    }
    match key {
        Key::Named(Named::ArrowLeft) => Some(K::Pan(-1.0, 0.0)),
        Key::Named(Named::ArrowRight) => Some(K::Pan(1.0, 0.0)),
        Key::Named(Named::ArrowUp) => Some(K::Pan(0.0, -1.0)),
        Key::Named(Named::ArrowDown) => Some(K::Pan(0.0, 1.0)),
        Key::Named(Named::Tab) => Some(K::Region(m.shift())),
        Key::Named(Named::Enter) if !m.shift() => Some(K::Enter),
        Key::Character(c) => match c.as_str() {
            "+" | "=" => Some(K::ZoomIn),
            "-" | "_" | "\u{2212}" => Some(K::ZoomOut),
            "0" if !m.shift() => Some(K::Reset),
            _ => None,
        },
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ch(s: &str) -> Key {
        Key::Character(s.into())
    }

    fn named_key(n: Named) -> Key {
        Key::Named(n)
    }

    const NONE: Modifiers = Modifiers::empty();

    fn play(song: &str, number: i64) -> Play {
        (Some(song.to_string()), Some(number))
    }

    #[test]
    fn the_player_is_steered_without_its_window_and_pages_are_not_opened_so() {
        for a in [
            Action::Toggle,
            Action::Next,
            Action::Previous,
            Action::Seek(5),
            Action::Volume(0.05),
            Action::Mute,
            Action::Mode,
            Action::Repeat,
            Action::Favorite,
            Action::Refresh,
            Action::Escape,
        ] {
            assert!(!a.wants_window(), "{a:?}");
        }
        for a in [
            Action::Settings,
            Action::AddFolder,
            Action::Search,
            Action::Queue,
            Action::Lyrics,
            Action::BigPlayer,
            Action::Tab(0),
            Action::Back,
            Action::Info,
            Action::EditTags,
            Action::Fullscreen,
        ] {
            assert!(a.wants_window(), "{a:?}");
        }
    }

    #[test]
    fn an_arrow_held_into_the_next_play_seeks_no_more() {
        let mut arrow = HeldSeek::default();
        assert!(!arrow.moves(play("a", 1), true, true), "no press yet");
        assert!(arrow.moves(play("a", 1), true, false));
        assert!(arrow.moves(play("a", 1), true, true));
        assert!(!arrow.moves(play("b", 2), true, true));
        // Back on the first song the key is still the spent one.
        assert!(!arrow.moves(play("a", 1), true, true));
        assert!(arrow.moves(play("b", 2), true, false));
        // The same song begun again is another play.
        assert!(!arrow.moves(play("b", 3), true, true));
    }

    #[test]
    fn an_arrow_held_to_an_end_is_spent_until_it_is_pressed_again() {
        let mut arrow = HeldSeek::default();
        assert!(arrow.moves(play("a", 1), true, false));
        arrow.spend();
        assert!(!arrow.moves(play("a", 1), true, true));
        // The other arrow is a press of its own.
        assert!(arrow.moves(play("a", 1), false, false));
        assert!(arrow.moves(play("a", 1), false, true));
        arrow.end();
        assert!(!arrow.moves(play("a", 1), false, true));
    }

    #[test]
    fn an_arrow_pressed_while_the_song_opens_goes_on_once_it_is_heard() {
        let mut arrow = HeldSeek::default();
        assert!(arrow.moves((Some("a".into()), None), true, false));
        assert!(arrow.moves(play("a", 4), true, true));
        assert!(!arrow.moves(play("a", 5), true, true));
    }

    #[test]
    fn only_moves_the_volume_and_seeks_repeat_while_the_key_is_held() {
        let ctrl = Modifiers::CTRL;
        let repeats = |key: Key, m| action(&key, m, false).map(Action::repeats);
        for (key, m) in [
            (Named::ArrowRight, NONE),
            (Named::ArrowLeft, Modifiers::SHIFT),
            (Named::ArrowUp, ctrl),
            (Named::ArrowDown, NONE),
            (Named::PageDown, NONE),
            (Named::ArrowDown, Modifiers::ALT),
            (Named::Tab, NONE),
        ] {
            assert_eq!(repeats(named_key(key), m), Some(true), "{key:?}");
        }
        for (key, m) in [
            (Named::Space, NONE),
            (Named::ArrowRight, ctrl),
            (Named::ArrowLeft, ctrl),
            (Named::Enter, NONE),
            (Named::Delete, NONE),
            (Named::Delete, Modifiers::SHIFT),
            (Named::Backspace, NONE),
            (Named::Escape, NONE),
            (Named::F2, NONE),
            (Named::F11, NONE),
        ] {
            assert_eq!(repeats(named_key(key), m), Some(false), "{key:?}");
        }
        for (key, m) in [("f", NONE), ("m", NONE), ("i", ctrl), ("e", ctrl)] {
            assert_eq!(repeats(ch(key), m), Some(false), "{key}");
        }
    }

    #[test]
    fn shortcuts_follow_the_physical_key_on_other_layouts() {
        // Russian layout: the K key types "л", the R key "к", the comma key "б".
        let k = layout_free(ch("л"), &ch("л"), Physical::Code(Code::KeyK), NONE);
        assert_eq!(action(&k, Modifiers::LOGO, true), Some(Action::Search));
        let r = layout_free(ch("к"), &ch("к"), Physical::Code(Code::KeyR), NONE);
        assert_eq!(action(&r, NONE, false), Some(Action::Repeat));
        let m = layout_free(ch("ь"), &ch("ь"), Physical::Code(Code::KeyM), NONE);
        assert_eq!(action(&m, NONE, false), Some(Action::Mute));
        let comma = layout_free(ch("б"), &ch("б"), Physical::Code(Code::Comma), NONE);
        assert_eq!(
            action(&comma, Modifiers::CTRL, false),
            Some(Action::Settings)
        );
        // A Latin layout keeps its own characters (AZERTY's A key types "q").
        assert_eq!(
            layout_free(ch("q"), &ch("q"), Physical::Code(Code::KeyA), NONE),
            ch("q")
        );
        // Named keys pass through.
        let space = Key::Named(Named::Space);
        assert_eq!(
            layout_free(space.clone(), &space, Physical::Code(Code::Space), NONE),
            space
        );
    }

    #[test]
    fn slash_and_the_digits_are_found_on_every_layout() {
        let press = |key: &str, typed: &str, code, m| {
            let k = layout_free(ch(key), &ch(typed), Physical::Code(code), m);
            action(&k, m, false)
        };
        let search = Some(Action::Search);
        assert_eq!(press("/", "/", Code::Slash, NONE), search);
        // German: "/" is Shift+7. Russian: Shift with the key left of Enter.
        assert_eq!(press("7", "/", Code::Digit7, Modifiers::SHIFT), search);
        assert_eq!(press("\\", "/", Code::Backslash, Modifiers::SHIFT), search);
        // The Hebrew layout types "/" with the Q key, which opens the queue.
        assert_eq!(press("/", "/", Code::KeyQ, NONE), Some(Action::Queue));
        // French digits need Shift: Ctrl with the key alone opens the page.
        let ctrl = Modifiers::CTRL;
        assert_eq!(press("&", "&", Code::Digit1, ctrl), Some(Action::Tab(0)));
        assert_eq!(press("(", "(", Code::Digit5, ctrl), Some(Action::Tab(4)));
        assert_eq!(press("1", "1", Code::Digit1, ctrl), Some(Action::Tab(0)));
        // Without Ctrl they stay what they type, as do other characters with it.
        let minus = |m| layout_free(ch("-"), &ch("-"), Physical::Code(Code::Digit6), m);
        assert_eq!(minus(NONE), ch("-"));
        assert_eq!(press(",", ",", Code::KeyM, ctrl), Some(Action::Settings));
    }

    #[test]
    fn round_two_keys() {
        assert_eq!(action(&ch("f"), NONE, false), Some(Action::Favorite));
        assert_eq!(action(&ch("i"), Modifiers::CTRL, false), Some(Action::Info));
        assert_eq!(action(&ch("i"), Modifiers::LOGO, true), Some(Action::Info));
        assert_eq!(action(&ch("i"), Modifiers::CTRL, true), None);
        assert_eq!(
            action(&ch("e"), Modifiers::CTRL, false),
            Some(Action::EditTags)
        );
        assert_eq!(
            action(&named_key(Named::F2), NONE, true),
            Some(Action::Rename)
        );
        assert_eq!(
            action(&named_key(Named::Tab), Modifiers::SHIFT, false),
            Some(Action::Focus(true))
        );
        // Ctrl+F is still search.
        assert_eq!(
            action(&ch("f"), Modifiers::CTRL, false),
            Some(Action::Search)
        );
    }

    #[test]
    fn plain_keys() {
        assert_eq!(
            action(&named_key(Named::Space), NONE, false),
            Some(Action::Toggle)
        );
        assert_eq!(action(&ch("m"), NONE, false), Some(Action::Mute));
        assert_eq!(action(&ch("S"), NONE, false), Some(Action::Mode));
        assert_eq!(action(&ch("q"), NONE, true), Some(Action::Queue));
        assert_eq!(action(&ch("/"), NONE, false), Some(Action::Search));
        assert_eq!(
            action(&named_key(Named::Escape), NONE, false),
            Some(Action::Escape)
        );
    }

    #[test]
    fn ctrl_on_linux_and_windows_cmd_on_macos() {
        let ctrl = Modifiers::CTRL;
        let cmd = Modifiers::LOGO;
        assert_eq!(
            action(&named_key(Named::ArrowRight), ctrl, false),
            Some(Action::Next)
        );
        assert_eq!(
            action(&named_key(Named::ArrowRight), cmd, true),
            Some(Action::Next)
        );
        // The other platform's modifier does nothing.
        assert_eq!(action(&named_key(Named::ArrowRight), cmd, false), None);
        assert_eq!(action(&named_key(Named::ArrowRight), ctrl, true), None);
        assert_eq!(action(&ch("3"), ctrl, false), Some(Action::Tab(2)));
        assert_eq!(action(&ch("9"), cmd, true), Some(Action::Tab(8)));
        assert_eq!(action(&ch("0"), ctrl, false), None);
        assert_eq!(action(&ch("k"), ctrl, false), Some(Action::Search));
        assert_eq!(action(&ch("o"), cmd, true), Some(Action::AddFolder));
        assert_eq!(action(&ch("r"), ctrl, false), Some(Action::Refresh));
        assert_eq!(action(&ch("a"), ctrl, false), Some(Action::SelectAll));
    }

    #[test]
    fn seeking_and_volume() {
        assert_eq!(
            action(&named_key(Named::ArrowLeft), NONE, false),
            Some(Action::Seek(-5))
        );
        assert_eq!(
            action(&named_key(Named::ArrowRight), Modifiers::SHIFT, false),
            Some(Action::Seek(30))
        );
        assert_eq!(
            action(&named_key(Named::ArrowUp), Modifiers::CTRL, false),
            Some(Action::Volume(0.05))
        );
    }

    #[test]
    fn list_keys() {
        assert_eq!(
            action(&named_key(Named::ArrowDown), NONE, false),
            Some(Action::Move(Step::Down, false))
        );
        assert_eq!(
            action(&named_key(Named::ArrowDown), Modifiers::SHIFT, false),
            Some(Action::Move(Step::Down, true))
        );
        assert_eq!(
            action(&named_key(Named::ArrowUp), Modifiers::ALT, false),
            Some(Action::MoveItem(-1))
        );
        assert_eq!(
            action(&named_key(Named::End), NONE, false),
            Some(Action::Move(Step::End, false))
        );
        assert_eq!(
            action(&named_key(Named::Enter), NONE, false),
            Some(Action::Enter)
        );
    }

    #[test]
    fn platform_differences() {
        // Delete: Del elsewhere, ⌘⌫ on macOS.
        assert_eq!(
            action(&named_key(Named::Delete), NONE, false),
            Some(Action::Delete)
        );
        assert_eq!(action(&named_key(Named::Delete), NONE, true), None);
        assert_eq!(
            action(&named_key(Named::Backspace), Modifiers::LOGO, true),
            Some(Action::Delete)
        );
        // Delete from device: Shift+Del elsewhere, ⇧⌘⌫ on macOS (the menus' "Shift Del").
        assert_eq!(
            action(&named_key(Named::Delete), Modifiers::SHIFT, false),
            Some(Action::DeleteFromDevice)
        );
        assert_eq!(
            action(
                &named_key(Named::Backspace),
                Modifiers::LOGO | Modifiers::SHIFT,
                true
            ),
            Some(Action::DeleteFromDevice)
        );
        assert_eq!(
            action(&named_key(Named::Backspace), Modifiers::SHIFT, false),
            None
        );
        // Back: Backspace and Alt+← elsewhere; ⌘[ and ⌥← on macOS, never a bare ⌫.
        assert_eq!(
            action(&named_key(Named::Backspace), NONE, false),
            Some(Action::Back)
        );
        assert_eq!(action(&named_key(Named::Backspace), NONE, true), None);
        assert_eq!(action(&ch("["), Modifiers::LOGO, true), Some(Action::Back));
        assert_eq!(
            action(&named_key(Named::ArrowLeft), Modifiers::ALT, true),
            Some(Action::Back)
        );
        // F11 is the system's on macOS.
        assert_eq!(
            action(&named_key(Named::F11), NONE, false),
            Some(Action::Fullscreen)
        );
        assert_eq!(action(&named_key(Named::F11), NONE, true), None);
    }

    #[test]
    fn the_map_takes_arrows_zoom_keys_tab_and_enter() {
        use crate::app::map::Key as K;
        let arrow = |n| map_key(&named_key(n), NONE, false);
        assert_eq!(arrow(Named::ArrowLeft), Some(K::Pan(-1.0, 0.0)));
        assert_eq!(arrow(Named::ArrowDown), Some(K::Pan(0.0, 1.0)));
        assert_eq!(map_key(&ch("+"), Modifiers::SHIFT, false), Some(K::ZoomIn));
        assert_eq!(map_key(&ch("="), NONE, true), Some(K::ZoomIn));
        assert_eq!(map_key(&ch("-"), NONE, false), Some(K::ZoomOut));
        assert_eq!(map_key(&ch("0"), NONE, false), Some(K::Reset));
        assert_eq!(
            map_key(&named_key(Named::Tab), NONE, false),
            Some(K::Region(false))
        );
        assert_eq!(
            map_key(&named_key(Named::Tab), Modifiers::SHIFT, false),
            Some(K::Region(true))
        );
        assert_eq!(
            map_key(&named_key(Named::Enter), NONE, false),
            Some(K::Enter)
        );
        // The window's own shortcuts stay the window's: Ctrl+0…, Ctrl/⌘+arrows, Alt+arrows.
        assert_eq!(map_key(&ch("0"), Modifiers::CTRL, false), None);
        assert_eq!(
            map_key(&named_key(Named::ArrowRight), Modifiers::LOGO, true),
            None
        );
        assert_eq!(
            map_key(&named_key(Named::ArrowLeft), Modifiers::ALT, false),
            None
        );
        assert_eq!(map_key(&ch("s"), NONE, false), None);
    }

    #[test]
    fn for_you_takes_the_plain_side_arrows_only() {
        assert_eq!(foryou_key(&named_key(Named::ArrowRight), NONE), Some(true));
        assert_eq!(foryou_key(&named_key(Named::ArrowLeft), NONE), Some(false));
        assert_eq!(foryou_key(&named_key(Named::ArrowDown), NONE), None);
        for m in [
            Modifiers::SHIFT,
            Modifiers::CTRL,
            Modifiers::LOGO,
            Modifiers::ALT,
        ] {
            assert_eq!(foryou_key(&named_key(Named::ArrowRight), m), None);
        }
    }

    #[test]
    fn right_to_left_the_arrows_follow_the_cards_and_back_but_not_time() {
        crate::i18n::set(crate::i18n::Lang::He);
        let key = |n, m| action(&named_key(n), m, false);
        assert_eq!(key(Named::ArrowRight, Modifiers::ALT), Some(Action::Back));
        assert_eq!(key(Named::ArrowLeft, Modifiers::ALT), None);
        assert_eq!(foryou_key(&named_key(Named::ArrowLeft), NONE), Some(true));
        assert_eq!(foryou_key(&named_key(Named::ArrowRight), NONE), Some(false));
        // The time line and Previous/Next stay as they are drawn: left to right.
        assert_eq!(key(Named::ArrowRight, NONE), Some(Action::Seek(5)));
        assert_eq!(key(Named::ArrowRight, Modifiers::CTRL), Some(Action::Next));
        crate::i18n::set(crate::i18n::Lang::En);
    }
}
