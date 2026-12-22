// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Settings → Sound's choice of sound device: the list of devices, read off the window's thread
//! when the section is shown and whenever the system says a device came or went
//! (`lj_audio::on_output_devices_changed`); where the system says nothing (Linux), read again when
//! the section is shown and on the Refresh button. Nothing here runs on a timer.

use std::sync::Arc;

use iced::Task;
use lj_audio::{OutputChoice, OutputDevice};
use lj_player::Command;

use super::extra::{self, Section};
use super::{App, Message, Page};
use crate::strings as s;

/// Lists the devices; `true` also tells the output that the list may have changed (where the
/// system does not tell it, a chosen device that came back is then taken again).
pub type Lister = Arc<dyn Fn(bool) -> Result<Vec<OutputDevice>, String> + Send + Sync>;

/// Where the window learns of the sound devices: the computer's, or a test's.
#[derive(Clone)]
pub struct Source {
    pub list: Lister,
    /// The system tells when a device comes or goes, so the list needs no Refresh button.
    pub watched: bool,
}

impl Source {
    /// The computer's devices (`lj_audio`).
    pub fn system() -> Source {
        Source {
            list: Arc::new(|refresh| {
                if refresh {
                    lj_audio::refresh_output_devices()
                } else {
                    lj_audio::list_output_devices()
                }
                .map_err(|e| e.to_string())
            }),
            watched: lj_audio::output_devices_watched(),
        }
    }

    /// No device at all (the tests, until they give their own).
    pub fn none() -> Source {
        Source {
            list: Arc::new(|_| Ok(Vec::new())),
            watched: true,
        }
    }
}

/// The devices as the section shows them.
pub struct Outputs {
    pub source: Source,
    /// The devices last listed, in the system's order.
    pub devices: Vec<OutputDevice>,
    /// Numbers the listings, so an older answer that arrives late is dropped.
    generation: u64,
    /// The list may be out of date: read it when the section is shown next.
    stale: bool,
}

impl Outputs {
    pub fn new(source: Source) -> Outputs {
        Outputs {
            source,
            devices: Vec::new(),
            generation: 0,
            stale: true,
        }
    }

    /// The listing an answer must carry to be taken.
    #[cfg(test)]
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// The system default's own device now, where the system names one.
    pub fn default_device(&self) -> Option<&OutputDevice> {
        self.devices.iter().find(|d| d.is_default)
    }
}

#[derive(Debug, Clone)]
pub enum Out {
    /// The player's output button: the chooser over the window.
    Open,
    /// Settings or its Sound section was opened.
    Shown,
    /// The system said a device came, went or became the default.
    Changed,
    /// The Refresh button.
    Refresh,
    /// A listing's answer.
    Listed(u64, Result<Vec<OutputDevice>, String>),
    /// The listener picked where the music goes.
    Choose(OutputChoice),
}

impl App {
    /// Whether the devices are on screen: Settings → Sound, or the player's chooser.
    fn sound_shown(&self) -> bool {
        matches!(self.x.dialog, Some(extra::Dialog::Output))
            || self.page == Page::Settings && self.x.section == Section::Sound
    }

    /// The output in use and its level when that is lowered: "DacMagic · −6 dB"
    /// (`AudioOutputStatus`). Before a device is open, the one that will be.
    pub fn output_words(&self) -> String {
        let chosen = |id| self.outputs.devices.iter().find(|d| Some(&d.id) == id);
        let device = (self.ps.output_device.as_ref())
            .or_else(|| chosen(self.ps.output_choice.device()))
            .or_else(|| self.outputs.default_device());
        let name = device.map_or_else(|| s::output_system_default().into(), |d| d.name.clone());
        match self.ps.equalizer.preamp {
            level if level < 0 => {
                format!("{name} \u{b7} {}", s::db_words(level as f32 / 100.0))
            }
            _ => name,
        }
    }

    /// Reads the devices on a thread of their own.
    fn list_outputs(&mut self, refresh: bool) -> Task<Message> {
        self.outputs.generation += 1;
        self.outputs.stale = false;
        let generation = self.outputs.generation;
        let list = self.outputs.source.list.clone();
        extra::run_blocking(
            move || list(refresh),
            move |r| Message::Output(Out::Listed(generation, r)),
        )
    }

    pub fn update_output(&mut self, o: Out) -> Task<Message> {
        match o {
            Out::Open => {
                self.menu = None;
                self.x.dialog = Some(extra::Dialog::Output);
                self.update_output(Out::Shown)
            }
            Out::Shown if self.sound_shown() => {
                // The page opened anew: the equalizer's graph starts at its smallest scale.
                self.x.eq_scale.set(extra::EQ_SCALE_MIN);
                // Where the system says nothing, a device may have come or gone unseen.
                if !self.outputs.source.watched {
                    self.list_outputs(true)
                } else if self.outputs.stale {
                    self.list_outputs(false)
                } else {
                    Task::none()
                }
            }
            Out::Shown => Task::none(),
            // Unwatched (Linux), the word comes only from a refresh, which lists by itself.
            Out::Changed if !self.outputs.source.watched => Task::none(),
            Out::Changed => {
                if self.sound_shown() {
                    self.list_outputs(false)
                } else {
                    self.outputs.stale = true;
                    Task::none()
                }
            }
            Out::Refresh => self.list_outputs(true),
            Out::Listed(generation, r) => {
                if generation == self.outputs.generation {
                    match r {
                        Ok(devices) => self.outputs.devices = devices,
                        Err(e) => {
                            eprintln!("[settings] the sound devices could not be listed: {e}");
                            self.outputs.stale = true;
                        }
                    }
                }
                Task::none()
            }
            Out::Choose(choice) => {
                self.ps.output_choice = choice.clone();
                self.send(Command::SetOutputDevice(choice));
                Task::none()
            }
        }
    }

    /// The devices from `source` from now on (the tests' own list).
    #[cfg(test)]
    pub fn set_output_source(&mut self, source: Source) {
        self.outputs = Outputs::new(source);
    }
}
