// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The media controls of a Linux desktop: MPRIS, a D-Bus service on the session bus
//! (`org.mpris.MediaPlayer2.latentjam`) that GNOME's and KDE's media panels, the media keys and
//! tools like `playerctl` talk to. The client and the service are our own (`lj-dbus`); this file
//! hands them the player's state and passes the clients' requests on.
//!
//! The service answers on its connection's thread, which sleeps until a client calls; the state
//! goes out from the thread that hands it over, and only what changed is signalled. MPRIS takes
//! the cover as a file's address, so covers are written to the cache (`cover_files.rs`).

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use lj_core::{Artwork, MediaButton, MediaCommand, MediaControls, MediaDetails, NowPlaying};
use lj_dbus::mpris::{file_uri, PlayerState, Service};

use crate::cover_files::CoverFiles;
use crate::mpris_map::{action, advanced, player_state, root_state, Action};

type Slot<T> = Arc<Mutex<Option<Box<dyn Fn(T) + Send>>>>;

/// The MPRIS service of this program.
pub struct SystemMediaControls {
    service: Service,
    /// The last state the player handed over, and when.
    now: Option<(NowPlaying, Instant)>,
    /// Taken with the next `set_now_playing`, so a track's details and its state go out together.
    details: Option<MediaDetails>,
    art_url: Option<String>,
    covers: CoverFiles,
    buttons: Slot<MediaButton>,
    commands: Slot<MediaCommand>,
}

impl SystemMediaControls {
    /// Connects to the session bus and takes the MPRIS name. Fails where there is no session bus
    /// (a console, a container without one). When the bus goes away later (restarted, or a new
    /// login while the program runs), the service connects again by itself and tells the new bus
    /// the state it kept (`lj_dbus::mpris::Service`'s documentation says when it tries).
    pub fn connect() -> Result<Self, lj_dbus::Error> {
        let service = Service::on_session_bus(root_state(false), PlayerState::default())?;
        let buttons: Slot<MediaButton> = Arc::new(Mutex::new(None));
        let commands: Slot<MediaCommand> = Arc::new(Mutex::new(None));
        {
            let buttons = buttons.clone();
            let commands = commands.clone();
            service.set_handler(Box::new(move |request| match action(request) {
                Action::Button(b) => call(&buttons, b),
                Action::Command(c) => call(&commands, c),
            }));
        }
        Ok(SystemMediaControls {
            service,
            now: None,
            details: None,
            art_url: None,
            covers: CoverFiles::new(crate::app_dirs().cache.join("mpris-covers")),
            buttons,
            commands,
        })
    }

    /// The name the service holds on the bus.
    pub fn bus_name(&self) -> String {
        self.service.bus_name()
    }

    /// Hands the service the state as it is now: a position given a while ago has run on since,
    /// if the track plays (else a cover arriving later would read as a jump back).
    fn publish(&self) {
        let now = self.now.as_ref().map(|(n, at)| {
            let ran = u64::try_from(at.elapsed().as_millis()).unwrap_or(u64::MAX);
            advanced(n, ran)
        });
        self.service.set_player(player_state(
            now.as_ref(),
            self.details.as_ref(),
            self.art_url.as_deref(),
        ));
    }
}

fn call<T>(slot: &Slot<T>, value: T) {
    if let Some(f) = slot.lock().unwrap_or_else(PoisonError::into_inner).as_ref() {
        f(value);
    }
}

impl MediaControls for SystemMediaControls {
    fn set_now_playing(&mut self, now: Option<&NowPlaying>) {
        self.now = now.map(|n| (n.clone(), Instant::now()));
        self.publish();
    }

    fn set_button_handler(&mut self, handler: Box<dyn Fn(MediaButton) + Send>) {
        *self.buttons.lock().unwrap_or_else(PoisonError::into_inner) = Some(handler);
    }

    /// Written to the cache and given by its address; a cover that cannot be written is shown as
    /// none.
    fn set_artwork(&mut self, artwork: Option<Artwork>) {
        self.art_url = artwork.and_then(|art| match self.covers.export(&art) {
            Ok(path) => file_uri(&path),
            Err(e) => {
                eprintln!("[media] the cover could not be written for MPRIS: {e}");
                None
            }
        });
        self.publish();
    }

    /// Kept for the next `set_now_playing`, which the player sends after it: published alone, a
    /// new track's details would show for a moment beside the old track's title.
    fn set_details(&mut self, details: Option<&MediaDetails>) {
        self.details = details.cloned();
    }

    fn set_command_handler(&mut self, handler: Box<dyn Fn(MediaCommand) + Send>) {
        *self.commands.lock().unwrap_or_else(PoisonError::into_inner) = Some(handler);
        self.service.set_root(root_state(true));
    }
}
