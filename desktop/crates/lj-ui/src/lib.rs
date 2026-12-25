// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The window: layout A of the desktop design (sidebar, page, Queue or Lyrics panel, player bar)
//! and the big player, drawn with iced on Roboto and Material Symbols.

mod app;
mod covers;
mod fonts;
mod frames;
mod i18n;
mod leftovers;
mod patch;
mod place;
mod prio;
mod settings;
mod strings;
#[cfg(test)]
mod test_wait;
mod theme;
mod ui;
mod views;
mod writing;

use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use iced::{window, Size};
use lj_core::{AppDirs, TagReader};
use lj_player::Player;

use app::App;

/// A request that reaches the window from outside it.
#[derive(Clone, Debug)]
pub enum Outside {
    /// Playlist files opened with the app: imported as the Import button does.
    Open(Vec<PathBuf>),
    /// Bring the window to the front (MPRIS `Raise`).
    Raise,
    /// End the program as closing the window does (MPRIS `Quit`): the queue is saved.
    Quit,
    /// The volume chosen in the system's panel (MPRIS `Volume`).
    Volume(f32),
    /// SMART's status changed (`SmartService`'s `on_status`).
    SmartStatus,
}

/// Where requests for the window are sent from; they wait until the window is up.
#[derive(Clone)]
pub struct OutsideSender(iced::futures::channel::mpsc::UnboundedSender<Outside>);

impl OutsideSender {
    pub fn send(&self, o: Outside) {
        let _ = self.0.unbounded_send(o);
    }
}

/// The window's end of [`outside`], taken once when it opens.
#[derive(Clone, Default)]
pub struct OutsideInbox(
    Arc<Mutex<Option<iced::futures::channel::mpsc::UnboundedReceiver<Outside>>>>,
);

impl OutsideInbox {
    /// What was sent and not taken yet (for checks: the window takes the inbox whole).
    pub fn drain(&self) -> Vec<Outside> {
        let mut out = Vec::new();
        if let Some(rx) = self
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_mut()
        {
            while let Ok(o) = rx.try_recv() {
                out.push(o);
            }
        }
        out
    }

    fn take(&self) -> Option<iced::futures::channel::mpsc::UnboundedReceiver<Outside>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).take()
    }
}

/// A way into the window for the rest of the program.
pub fn outside() -> (OutsideSender, OutsideInbox) {
    let (tx, rx) = iced::futures::channel::mpsc::unbounded();
    (
        OutsideSender(tx),
        OutsideInbox(Arc::new(Mutex::new(Some(rx)))),
    )
}

/// Whether a file opened with the app is an M3U playlist (imported, not played).
pub fn is_playlist_file(path: &std::path::Path) -> bool {
    let name = path.file_name().map(|n| n.to_string_lossy());
    name.is_some_and(|n| lj_library::m3u::is_m3u_file_name(&n)) && path.is_file()
}

pub use covers::trim as trim_covers;
pub use leftovers::sweep_leftover_temps;
pub use writing::Writing;

/// "Saving…" in the window's language, for what the system shows while the program ends.
pub fn saving_words() -> String {
    strings::saving().to_string()
}

/// Returns once the window's settings asked to be saved so far are in the data folder `data`, or
/// could not be written.
pub fn wait_settings_saved(data: &std::path::Path) {
    settings::Settings::wait_saved(data);
}

/// The title and words of the message a start shows when another copy of the program uses its
/// data folder `data`, in the system's language (the settings are that copy's file, so they are
/// not read).
pub fn second_copy_message(data: &std::path::Path) -> (&'static str, String) {
    i18n::set(i18n::choose(
        "system",
        &lj_platform::languages::preferred_languages(),
    ));
    (
        strings::APP,
        strings::second_copy(&data.display().to_string()),
    )
}

/// What the window needs from the rest of the program.
#[derive(Clone)]
pub struct Deps {
    pub dirs: AppDirs,
    pub tag_reader: Arc<dyn TagReader>,
    pub player: Arc<Player>,
    /// The library analysis (its process starts after the first scan).
    pub analysis: Arc<lj_app_analysis::Analysis>,
    /// SMART: the engine answering the player's top-ups.
    pub smart: Arc<lj_smart_service::SmartService>,
    /// Requests from outside the window ([`outside`]).
    pub outside: OutsideInbox,
    /// The jobs on music files, which the end of the program waits for.
    pub writing: Writing,
}

/// Roboto 3.015 (variable: weights 100–900, widths 75–100), Open Font License 1.1.
const ROBOTO: &[u8] = include_bytes!("../assets/fonts/Roboto-wdth-wght.ttf");

/// Returns once what the window writes on threads of its own is in the data folder `data` (or
/// failed), and its last place: called where the program ends, which would stop those threads. A
/// change of the playlists that failed with no window left to say so is said at the next start.
pub fn finish_writing(data: &std::path::Path) {
    place::save_noted(data);
    app::playlist_edits::wait_until_written();
    if app::playlist_edits::take_untold(data) {
        writing::keep_last_words(data, strings::manage_failed());
    }
}

/// Whether a music file or a playlist is being written: the end of the program waits for it.
pub fn still_writing(writing: &Writing) -> bool {
    writing.busy() || app::playlist_edits::unwritten()
}

/// Opens the window and runs until it is closed.
pub fn run(deps: Deps) -> iced::Result {
    let (min_w, min_h) = ui::layout::MIN_WINDOW;
    let (dw, dh) = ui::layout::DEFAULT_WINDOW;
    let data = deps.dirs.data.clone();
    let saved = place::load(&data, (min_w, min_h));
    let (w, h) = saved.map_or((dw, dh), |p| (p.width, p.height));
    let position = saved.and_then(place::Place::position).unwrap_or_default();
    // macOS: no strip of the system's above the window. The window draws up to its top edge,
    // the three window buttons lie over the sidebar, and the title is left to the Window menu
    // and Mission Control. The columns leave the bar's room free at their tops (`title_top`),
    // from the first frame on: the system's usual height now, the window's own once it is open.
    #[cfg(target_os = "macos")]
    let platform_specific = {
        ui::layout::set_title_bar(lj_platform::title_bar_height());
        window::settings::PlatformSpecific {
            title_hidden: true,
            titlebar_transparent: true,
            fullsize_content_view: true,
        }
    };
    // Linux: the window's Wayland app id and X11 `WM_CLASS` are the `.desktop` file's name, which
    // MPRIS names too; the desktop takes the window's name and icon from that file. Left empty,
    // iced would give the window an empty id and class.
    #[cfg(target_os = "linux")]
    let platform_specific = window::settings::PlatformSpecific {
        application_id: lj_platform::desktop_entry::APP_ID.to_string(),
        ..window::settings::PlatformSpecific::default()
    };
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    let platform_specific = window::settings::PlatformSpecific::default();
    let ended = iced::application(move || App::boot(deps.clone()), App::update, App::view)
        .title(App::title)
        .font(ROBOTO)
        .default_font(theme::REGULAR)
        .window(window::Settings {
            size: Size::new(w, h),
            min_size: Some(Size::new(min_w, min_h)),
            position,
            platform_specific,
            ..window::Settings::default()
        })
        .theme(App::theme)
        // The seek line under the window's drawing (macOS, `patch`): the window is cleared to
        // nothing and paints its own background around the line's hole.
        .style(|_, theme| {
            let mut style = iced::theme::Base::base(theme);
            if patch::Mode::get() == patch::Mode::Under {
                style.background_color = iced::Color::TRANSPARENT;
            }
            style
        })
        .subscription(App::subscription)
        // On macOS closing the window leaves the program in the Dock, playing (`CloseRequested`).
        .exit_on_close_request(!cfg!(target_os = "macos"))
        .run();
    finish_writing(&data);
    ended
}
