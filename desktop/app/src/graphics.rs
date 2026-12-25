// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `LATENTJAM_GRAPHICS=1`: says on stderr what draws the window.
//!
//! The window is drawn through the graphics card when the system offers one (wgpu), else by the
//! processor alone (tiny-skia); `ICED_BACKEND=tiny-skia` asks for the second. The toolkit tells
//! which card it took only to a listener of its notes, so one is put in place here:
//!
//!   [graphics] card: AdapterInfo { name: "...", device_type: DiscreteGpu, backend: Vulkan, ... }
//!
//! No such line means the processor draws. A "card" of type `Cpu` (on Windows "Microsoft Basic
//! Render Driver") is the system's stand-in for a missing card: the processor draws there too,
//! the long way round.
//!
//! Off unless asked for: with a listener of its notes in place the toolkit looks over every card a
//! second time to list them, which a start has no need of.
//!
//! Its errors alone are always listened to (not on macOS): one of them is the only sign of a
//! graphics device lost between two frames (`graphics_loss`).

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use log::{Level, LevelFilter, Log, Metadata, Record};

use crate::graphics_loss;

/// The switch.
pub const GRAPHICS_ENV: &str = "LATENTJAM_GRAPHICS";

/// The pause after each note of a lost device where the program does not start again: the toolkit
/// draws again at once, and would keep a processor core busy with it.
const PAUSE: Duration = Duration::from_millis(250);

/// Whether the notes are written down.
static ASKED: AtomicBool = AtomicBool::new(false);

struct Listener;

/// What the note says, on one line.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The line for a note of the drawing code; none for the notes that say nothing about the choice.
fn line_for(level: Level, text: &str) -> Option<String> {
    if let Some(card) = text.strip_prefix("Selected:") {
        return Some(format!("[graphics] card: {}", one_line(card)));
    }
    (level <= Level::Warn).then(|| format!("[graphics] {level}: {}", one_line(text)))
}

impl Log for Listener {
    fn enabled(&self, metadata: &Metadata) -> bool {
        let from = metadata.target();
        metadata.level() <= Level::Info && (from.starts_with("iced") || from.starts_with("wgpu"))
    }

    fn log(&self, record: &Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let text = record.args().to_string();
        if ASKED.load(Ordering::Relaxed) {
            if let Some(line) = line_for(record.level(), &text) {
                eprintln!("{line}");
            }
        }
        if graphics_loss::is_loss_note(record.target(), record.level(), &text) {
            graphics_loss::restart("no frame can be begun");
            std::thread::sleep(PAUSE);
        }
    }

    fn flush(&self) {}
}

/// Starts listening: to everything if asked to, else to the errors. Before the window is made.
pub fn listen() {
    let level = if std::env::var_os(GRAPHICS_ENV).is_some() {
        match std::env::var("ICED_BACKEND") {
            Ok(asked) => eprintln!("[graphics] asked for: {asked}"),
            Err(_) => eprintln!("[graphics] asked for: nothing, the card first"),
        }
        ASKED.store(true, Ordering::Relaxed);
        LevelFilter::Info
    } else if cfg!(target_os = "macos") {
        return;
    } else {
        LevelFilter::Error
    };
    static LISTENER: Listener = Listener;
    if log::set_logger(&LISTENER).is_ok() {
        log::set_max_level(level);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_card_taken_is_told_on_one_line() {
        let note = "Selected: AdapterInfo {\n    name: \"Microsoft Basic Render Driver\",\n    device_type: Cpu,\n    backend: Dx12,\n}";
        assert_eq!(
            line_for(Level::Info, note).unwrap(),
            "[graphics] card: AdapterInfo { name: \"Microsoft Basic Render Driver\", device_type: Cpu, backend: Dx12, }"
        );
    }

    #[test]
    fn other_notes_are_passed_on_only_when_they_warn() {
        assert_eq!(line_for(Level::Info, "Available adapters: []"), None);
        assert_eq!(
            line_for(Level::Warn, "No format\n found!").unwrap(),
            "[graphics] WARN: No format found!"
        );
    }

    #[test]
    fn only_the_drawing_code_is_listened_to() {
        let from = |target, level| {
            Listener.enabled(&Metadata::builder().target(target).level(level).build())
        };
        assert!(from("iced_wgpu::window::compositor", Level::Info));
        assert!(from("wgpu_core::instance", Level::Warn));
        assert!(from("iced_winit", Level::Error));
        assert!(!from("iced_wgpu::window::compositor", Level::Debug));
        assert!(!from("cosmic_text::font", Level::Warn));
    }
}
