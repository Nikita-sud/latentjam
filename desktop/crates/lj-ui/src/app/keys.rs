// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The memo's key table as a pure function: a key and its modifiers to an action. Ctrl becomes ⌘
//! on macOS, Delete becomes ⌘⌫, Back is ⌘[ (Backspace is left alone there), and F11 belongs to
//! the system's own Enter Full Screen. Only keys no text field took reach this.

use iced::keyboard::{key::Named, Key, Modifiers};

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
    /// Alt+↑ / Alt+↓ in the queue: -1 / +1.
    MoveItem(i32),
    Back,
    Escape,
    Fullscreen,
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
        Named::ArrowLeft if m.alt() && !primary => Some(Action::Back),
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
        Named::Backspace if !mac && plain && !m.shift() => Some(Action::Back),
        Named::Escape => Some(Action::Escape),
        Named::F5 if !primary => Some(Action::Refresh),
        Named::F11 if !mac => Some(Action::Fullscreen),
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
}
