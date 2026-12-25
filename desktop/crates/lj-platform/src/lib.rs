// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Everything that differs per OS, behind one small API. Each OS has its own module file; adding an
//! OS means adding a file, not editing the others.

use std::ffi::OsString;
use std::path::PathBuf;

use lj_core::AppDirs;

mod local_offset;
/// The local time zone's offset from UTC, read with the standard library only (UTC, marked as a
/// fallback, on Windows).
pub use local_offset::LocalZone;

#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod os;
#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod os;
#[cfg(target_os = "windows")]
#[path = "windows.rs"]
mod os;

/// Thread and process priority for background work, and giving freed memory back.
pub mod prio;

/// Whether the computer runs on its battery and how full it is.
pub mod power;

/// The user's preferred languages, most preferred first.
pub mod languages;

/// The program's id on a Linux desktop (the `.desktop` file, the window's app id, MPRIS) and the
/// file types it opens.
pub mod desktop_entry;

/// The licence files installed with the program, and opening a file in the system's app for it.
pub mod docs;

/// Showing a file or a folder in the system's file manager.
pub mod reveal;

/// A read-only file's bytes, mapped where the system allows it, else read.
pub mod mapped;

/// The program's log file in the cache folder: its standard error and its panics.
pub mod log;

/// One running copy per data folder: a second start hands its files to the first and ends.
pub mod instance;

/// How much memory the program may use (physical memory, or a container's limit).
pub mod memory;

/// Whether an error says that another program has the file open.
pub mod in_use;

/// Which file an open file is, told apart from a copy put in its place.
pub mod file_identity;

/// Moving a file to the system's Trash or Recycle Bin, never deleting it.
pub mod trash;

/// Cover pictures in WebP, GIF, BMP and HEIC, through the system's decoders (our own BMP and GIF
/// decoders on Linux).
pub mod pictures;

/// The models and data packs that came with the program: inside the app bundle on macOS, beside
/// the program on Windows, beside the program or under its install prefix on Linux
/// (`<exe dir>/ml`, then `<exe dir>/../share/latentjam/ml`).
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
pub use os::bundled_ml_dir;

/// The models that came with the program (nothing on this OS).
#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
pub fn bundled_ml_dir() -> Option<PathBuf> {
    None
}
/// The media controls of a Linux desktop: the MPRIS service on the session bus.
#[cfg(target_os = "linux")]
pub use linux_mpris::SystemMediaControls;
/// Files opened with the app from Finder or the Dock, which macOS does not put on the command line.
#[cfg(target_os = "macos")]
pub use os::on_files_opened;
/// The system's media panel and the media keys: "Now Playing" on macOS, the media controls in the
/// volume flyout on Windows.
#[cfg(any(target_os = "macos", target_os = "windows"))]
pub use os::SystemMediaControls;

/// Whether there is a file chooser to show (built on Linux, and in tests on Unix).
#[cfg(any(target_os = "linux", all(test, unix)))]
mod chooser;

/// The playing track's cover as a cache file, for MPRIS (built on Linux, and in tests).
#[cfg(any(target_os = "linux", test))]
mod cover_files;
/// The file manager's own way to show one file (built on Linux, and in tests on Unix).
#[cfg(any(target_os = "linux", all(test, unix)))]
mod file_manager;
#[cfg(target_os = "linux")]
mod linux_mpris;
/// MPRIS as the app's media controls see it (built on Linux, and in tests everywhere).
#[cfg(any(target_os = "linux", test))]
mod mpris_map;
/// The name Windows knows the program by; the installer's shortcut carries the same.
#[cfg(target_os = "windows")]
pub use os::APP_USER_MODEL_ID;
/// Where a window is on the screens, in pixels, and whether a place is on one of them.
#[cfg(target_os = "windows")]
pub use os::{main_screen_dpi, title_in_reach, window_place, WindowPlace};
/// Gives a window the program's icon, which a window on Windows does not take from the program
/// file by itself. Call once the window exists, with its raw id.
#[cfg(target_os = "windows")]
pub use os::{set_window_icons, set_window_icons_of};

/// Saving when Windows ends the session (signing out, restarting, shutting down).
#[cfg(target_os = "windows")]
pub use os::{on_session_end, session_end_waits_for, SESSION_END_WINDOW_CLASS};

/// Ending the process at once, without the clean-up of its libraries.
mod end_now;
pub use end_now::end_now;

/// The signals that ask the program to end.
#[cfg(unix)]
mod signals;
#[cfg(unix)]
pub use signals::on_quit_signal;
/// Whether the computer has a real graphics card: `Some(false)` when Windows has only its card
/// made of software to offer, through which a window is slower and heavier than one the processor
/// draws directly (`ICED_BACKEND=tiny-skia`). `None` when that could not be found out, and on the
/// other systems, where nothing is asked. Cheap, makes no graphics device; call before the window.
pub fn real_graphics_card() -> Option<bool> {
    #[cfg(target_os = "windows")]
    {
        os::real_graphics_card()
    }
    #[cfg(not(target_os = "windows"))]
    {
        None
    }
}

mod card_memory;
/// The file in the cache folder that keeps [`real_graphics_card`]'s answer between starts.
pub use card_memory::GRAPHICS_CARD_MEMORY_FILE;

/// [`real_graphics_card`] for the start of the program, without its wait where it can be saved:
/// the answer of the last start, kept in a small file in `cache`; the system is asked only when
/// there is none. `None` and no file on the systems where nothing is asked. After it, once the
/// window is up, call `ask_graphics_card_again` (Windows), so a changed answer is known by the
/// next start.
pub fn real_graphics_card_remembered(cache: &std::path::Path) -> Option<bool> {
    #[cfg(target_os = "windows")]
    {
        os::real_graphics_card_remembered(cache)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = cache;
        None
    }
}

/// Asks Windows for its graphics cards once more, on a thread of its own, when this start went by
/// the remembered answer; a changed answer is kept for the next start. Call once the window is
/// up. Once per run.
#[cfg(target_os = "windows")]
pub use os::ask_graphics_card_again;

/// The system's media controls for this OS, created once at start (on macOS on the main thread,
/// where the system later calls the button handler). `None` where there are none.
///
/// On Linux they are MPRIS: a D-Bus service (`org.mpris.MediaPlayer2.latentjam` on the session
/// bus) with the `MediaPlayer2` and `MediaPlayer2.Player` interfaces, through our own D-Bus
/// client (`lj-dbus`). `None` there when no session bus can be reached.
pub fn system_media_controls() -> Option<Box<dyn lj_core::MediaControls>> {
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        Some(Box::new(SystemMediaControls::new()))
    }
    #[cfg(target_os = "linux")]
    {
        match SystemMediaControls::connect() {
            Ok(controls) => Some(Box::new(controls)),
            Err(e) => {
                eprintln!("[media] no MPRIS media controls: {e}");
                None
            }
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        None
    }
}

/// The menu bar at the top of the screen, which only macOS has.
#[cfg(target_os = "macos")]
pub use os::{install_app_menu, relabel_app_menu, MenuCommand, MenuTitles};

/// For measuring a frame: see `LATENTJAM_FRAMES` in the window's code.
#[cfg(target_os = "macos")]
pub use os::after_this_event;

/// The window that is closed while the app plays on, the way macOS apps do it.
#[cfg(target_os = "macos")]
pub use os::{
    hide_all_windows, hide_window, on_reopen, on_title_bar_height, on_will_terminate,
    on_window_visibility, quit_app, show_window, title_bar_height, window_is_visible,
};

/// Small pictures the system lays over the window, for what moves with the music: drawing them
/// costs none of the graphics memory a frame of the window costs on macOS.
#[cfg(target_os = "macos")]
pub use os::{clear_window_patch, set_window_patch, set_window_patch_if, WindowPatch};

/// Overrides both data and cache folders with one folder (`<it>/data`, `<it>/cache`), for tests
/// and portable installs.
pub const HOME_ENV: &str = "LATENTJAM_HOME";

/// Where the app keeps its files on this OS.
pub fn app_dirs() -> AppDirs {
    if let Some(home) = non_empty_env(HOME_ENV) {
        let home = PathBuf::from(home);
        return AppDirs {
            data: home.join("data"),
            cache: home.join("cache"),
        };
    }
    os::app_dirs()
}

/// Shows `text` in a message box of the system's, titled `title`, with an OK button, and
/// returns when it is closed. For the program's start, before any window: on macOS from the
/// main thread. Where no message box can be shown (no desktop), it returns at once.
pub fn tell(title: &str, text: &str) {
    let _ = rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Warning)
        .set_title(title)
        .set_description(text)
        .set_buttons(rfd::MessageButtons::Ok)
        .show();
}

/// After a chooser answered `None`: whether there was no chooser to show at all, rather than one
/// the user cancelled. Only on Linux, where the desktop portal or `zenity` shows it and both may
/// be missing; `true` only when that is certain. May wait for the session bus a few seconds: not
/// for the window's thread.
pub fn no_file_chooser() -> bool {
    #[cfg(target_os = "linux")]
    {
        chooser::missing()
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

/// Shows the system's folder chooser. Returns `None` when the user cancels, and on Linux also
/// when there is no chooser to show ([`no_file_chooser`]).
pub async fn pick_folder(title: &str) -> Option<PathBuf> {
    rfd::AsyncFileDialog::new()
        .set_title(title)
        .pick_folder()
        .await
        .map(|h| h.path().to_path_buf())
}

/// Shows the system's chooser for several files of the kinds `extensions` (without dots),
/// named `kind` in its list of types. Returns `None` when the user cancels.
pub async fn pick_files(title: &str, kind: &str, extensions: &[&str]) -> Option<Vec<PathBuf>> {
    rfd::AsyncFileDialog::new()
        .set_title(title)
        .add_filter(kind, extensions)
        .pick_files()
        .await
        .map(|files| files.iter().map(|h| h.path().to_path_buf()).collect())
}

/// Shows the system's chooser for one file of the kinds `extensions` (without dots), named
/// `kind` in its list of types. Returns `None` when the user cancels.
pub async fn pick_file(title: &str, kind: &str, extensions: &[&str]) -> Option<PathBuf> {
    rfd::AsyncFileDialog::new()
        .set_title(title)
        .add_filter(kind, extensions)
        .pick_file()
        .await
        .map(|h| h.path().to_path_buf())
}

/// Shows the system's "save as" chooser, offering `file_name` of the kinds `extensions`,
/// named `kind`. Returns `None` when the user cancels.
pub async fn save_file(
    title: &str,
    file_name: &str,
    kind: &str,
    extensions: &[&str],
) -> Option<PathBuf> {
    rfd::AsyncFileDialog::new()
        .set_title(title)
        .set_file_name(file_name)
        .add_filter(kind, extensions)
        .save_file()
        .await
        .map(|h| h.path().to_path_buf())
        .map(|path| {
            // The portal and zenity give the name as typed; the other systems' panels add the
            // ending, without which the file is not offered when it is to be opened again.
            #[cfg(target_os = "linux")]
            let path = with_ending(path, extensions);
            path
        })
}

/// `path` with the first of `endings` added when it has none of them. The chooser asked only
/// about the name typed, so a file already there under the longer name is passed by.
#[cfg(any(target_os = "linux", test))]
fn with_ending(path: PathBuf, endings: &[&str]) -> PathBuf {
    let has = |ending: &&str| {
        path.extension()
            .is_some_and(|e| e.eq_ignore_ascii_case(ending))
    };
    let (Some(first), Some(name)) = (endings.first(), path.file_name()) else {
        return path;
    };
    if endings.iter().any(has) {
        return path;
    }
    let named = |suffix: String| {
        let mut longer = name.to_os_string();
        longer.push(suffix);
        path.with_file_name(longer)
    };
    std::iter::once(named(format!(".{first}")))
        .chain((2..100).map(|n| named(format!(" ({n}).{first}"))))
        .find(|p| !p.exists())
        .unwrap_or_else(|| path.clone())
}

#[cfg(test)]
mod save_tests {
    use super::*;

    #[test]
    fn a_name_typed_without_its_ending_gets_it() {
        let dir = std::env::temp_dir().join(format!("lj-ending-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("Taken.m3u8"), b"x").unwrap();
        for (typed, saved) in [
            ("Mix", "Mix.m3u8"),
            ("Vol. 2", "Vol. 2.m3u8"),
            ("a.M3U", "a.M3U"),
            ("Taken", "Taken (2).m3u8"),
        ] {
            let path = with_ending(dir.join(typed), &["m3u8", "m3u"]);
            assert_eq!(path, dir.join(saved), "{typed}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

fn non_empty_env(name: &str) -> Option<OsString> {
    std::env::var_os(name).filter(|v| !v.is_empty())
}

/// The user's home folder from the environment, the same way on every OS family.
#[allow(dead_code)]
fn home_dir(var: &str) -> PathBuf {
    non_empty_env(var)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}
