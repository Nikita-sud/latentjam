// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! What draws the window, settled before the window toolkit starts.
//!
//! The toolkit reads two settings of the environment: `ICED_BACKEND` (which renderer) and
//! `WGPU_POWER_PREF` (which graphics card). Left alone it takes the strongest card, and on a
//! machine with no card at all the system's stand-in for one (on Windows the "Microsoft Basic
//! Render Driver"), where the processor draws the long way round. Measured on such a Windows
//! machine against the toolkit's own processor renderer (tiny-skia), GitHub's runners, x64 and
//! arm64: first frame after 436–521 ms against 116–167 ms, 75–83 MB against 33–38 MB in memory,
//! 1.4–1.6 s of processor time against 0.09–0.17 s over 30 s of playing.
//!
//! So: with only stand-in cards the processor renderer is asked for, and with real ones the
//! frugal one (a laptop's built-in card rather than its discrete one, which a music player has
//! no use for and which costs battery to wake). What the person set themself is never changed.

use crate::graphics_loss::Draw;

/// The renderer setting and the card setting.
pub const BACKEND_ENV: &str = "ICED_BACKEND";
pub const POWER_ENV: &str = "WGPU_POWER_PREF";

/// What to set: the renderer and the card preference (`None`: leave as it is).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Choice {
    pub backend: Option<&'static str>,
    pub power: Option<&'static str>,
}

/// The choice for a machine whose system says `real_card` (`lj_platform::real_graphics_card`:
/// `None` when it cannot tell), with the settings the person gave.
pub fn choose(real_card: Option<bool>, backend: Option<&str>, power: Option<&str>) -> Choice {
    let set = |v: Option<&str>| v.is_some_and(|v| !v.trim().is_empty());
    Choice {
        backend: (real_card == Some(false) && !set(backend)).then_some("tiny-skia"),
        power: (!set(power)).then_some("low"),
    }
}

/// The renderer setting of a start that was told what is to draw (`None`: an ordinary one), with
/// the one the person gave. The processor goes before that: the graphics card they asked for was
/// lost twice in a short time.
fn asked_for(draw: Option<Draw>, person: Option<String>) -> Option<String> {
    match draw {
        Some(Draw::Processor) => Some("tiny-skia".to_string()),
        Some(Draw::Card) | None => person,
    }
}

/// Settles the renderer for this run; `draw`: what this start was told is to draw, after a lost
/// graphics device. To be called first thing, before any thread is started.
pub fn settle(draw: Option<Draw>) {
    let backend = asked_for(draw, std::env::var(BACKEND_ENV).ok());
    if let Some(v) = &backend {
        std::env::set_var(BACKEND_ENV, v);
    }
    let power = std::env::var(POWER_ENV).ok();
    let choice = choose(
        // The answer of the last start where there is one (the question costs the start some
        // tens of milliseconds); the window asks again once it is up.
        lj_platform::real_graphics_card_remembered(&lj_platform::app_dirs().cache),
        backend.as_deref(),
        power.as_deref(),
    );
    if let Some(v) = choice.backend {
        std::env::set_var(BACKEND_ENV, v);
    }
    if let Some(v) = choice.power {
        std::env::set_var(POWER_ENV, v);
    }
}

/// What draws the window, as the log's header says it before the window opens.
pub fn described() -> String {
    describe(
        std::env::var(BACKEND_ENV).ok().as_deref(),
        std::env::var(POWER_ENV).ok().as_deref(),
    )
}

/// [`described`] for given settings.
pub fn describe(backend: Option<&str>, power: Option<&str>) -> String {
    let given = |v: Option<&str>| {
        v.map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_owned)
    };
    let what = match given(backend) {
        Some(b) => format!("{BACKEND_ENV}={b}"),
        None => "the graphics card (wgpu), else the processor (tiny-skia)".to_string(),
    };
    match given(power) {
        Some(p) => format!("{what}; {POWER_ENV}={p}"),
        None => what,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_log_says_what_draws() {
        assert_eq!(
            describe(Some("tiny-skia"), Some("low")),
            "ICED_BACKEND=tiny-skia; WGPU_POWER_PREF=low"
        );
        assert_eq!(
            describe(None, Some(" ")),
            "the graphics card (wgpu), else the processor (tiny-skia)"
        );
    }

    #[test]
    fn a_machine_without_a_real_card_draws_with_the_processor() {
        assert_eq!(choose(Some(false), None, None).backend, Some("tiny-skia"));
        // A real card, or no answer: the toolkit's own order (the card first).
        assert_eq!(choose(Some(true), None, None).backend, None);
        assert_eq!(choose(None, None, None).backend, None);
    }

    #[test]
    fn the_frugal_card_is_asked_for() {
        assert_eq!(choose(Some(true), None, None).power, Some("low"));
        assert_eq!(choose(None, None, Some("  ")).power, Some("low"));
    }

    #[test]
    fn after_a_card_lost_twice_the_processor_draws() {
        let wgpu = || Some("wgpu".to_string());
        let processor = Some("tiny-skia".to_string());
        assert_eq!(asked_for(Some(Draw::Processor), None), processor);
        assert_eq!(asked_for(Some(Draw::Processor), wgpu()), processor);
        assert_eq!(asked_for(Some(Draw::Card), wgpu()), wgpu());
        assert_eq!(asked_for(Some(Draw::Card), None), None);
        assert_eq!(asked_for(None, None), None);
    }

    #[test]
    fn what_the_person_set_stays() {
        let c = choose(Some(false), Some("wgpu"), Some("high"));
        assert_eq!(
            c,
            Choice {
                backend: None,
                power: None
            }
        );
    }
}
