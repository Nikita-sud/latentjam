// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Windows: data that follows the user between computers under "Roaming", the cache under "Local".
// Windows is asked where those folders are; %APPDATA% and %LOCALAPPDATA% say the same on an
// ordinary start, but they are only variables a parent program may have changed or dropped, and a
// company network can move the real folders elsewhere.

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};

use lj_core::AppDirs;
use windows_sys::core::GUID;
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::UI::Shell::{
    FOLDERID_LocalAppData, FOLDERID_RoamingAppData, SHGetKnownFolderPath,
    SetCurrentProcessExplicitAppUserModelID, KF_FLAG_DEFAULT,
};

#[path = "windows_media.rs"]
mod media;

pub use media::SystemMediaControls;

#[path = "windows_icon.rs"]
mod icon;

pub use icon::{set_window_icons, set_window_icons_of};

#[path = "windows_place.rs"]
mod place;

pub use place::{main_screen_dpi, title_in_reach, window_place, WindowPlace};

#[path = "windows_session.rs"]
mod session;

pub use session::{on_session_end, session_end_waits_for, SESSION_END_WINDOW_CLASS};

#[path = "windows_graphics.rs"]
mod graphics;

pub use graphics::{ask_graphics_card_again, real_graphics_card, real_graphics_card_remembered};

const APP_FOLDER: &str = "LatentJam";

/// The name Windows knows the program by. The installer writes the same one into the Start menu
/// shortcut (`tools/desktop/windows/latentjam.iss`); Windows then takes the name and the icon it
/// shows in the media panel from that shortcut, and keeps the windows of the program in one
/// taskbar group. Without an installed shortcut the panel shows the file name.
pub const APP_USER_MODEL_ID: &str = "LatentJam.Desktop";

/// Tells Windows the program's name ([`APP_USER_MODEL_ID`]). Before any window or media panel.
pub(crate) fn name_the_process() {
    let id: Vec<u16> = APP_USER_MODEL_ID.encode_utf16().chain(Some(0)).collect();
    // SAFETY: `id` is NUL-terminated and outlives the call, which copies it.
    unsafe {
        SetCurrentProcessExplicitAppUserModelID(id.as_ptr());
    }
}

/// The `ml` folder beside the program: the models and data packs the installer puts there. `None`
/// when there is none (`cargo run`, a test, a bare copy of the program).
pub fn bundled_ml_dir() -> Option<PathBuf> {
    let dir = ml_dir_for(&std::env::current_exe().ok()?)?;
    dir.is_dir().then_some(dir)
}

fn ml_dir_for(exe: &Path) -> Option<PathBuf> {
    Some(exe.parent()?.join("ml"))
}

pub fn app_dirs() -> AppDirs {
    AppDirs {
        data: base(&FOLDERID_RoamingAppData, "APPDATA", &["AppData", "Roaming"]).join(APP_FOLDER),
        cache: base(
            &FOLDERID_LocalAppData,
            "LOCALAPPDATA",
            &["AppData", "Local"],
        )
        .join(APP_FOLDER),
    }
}

/// The folder as Windows names it; failing that the variable; failing that the usual place under
/// the profile.
fn base(folder: &GUID, var: &str, usual: &[&str]) -> PathBuf {
    known_folder(folder)
        .or_else(|| super::non_empty_env(var).map(PathBuf::from))
        .unwrap_or_else(|| {
            usual
                .iter()
                .fold(super::home_dir("USERPROFILE"), |p, s| p.join(s))
        })
}

/// One of the system's "known folders" for the current user, or `None` when Windows cannot say.
fn known_folder(folder: &GUID) -> Option<PathBuf> {
    let mut text: *mut u16 = std::ptr::null_mut();
    // SAFETY: `folder` points to a GUID for the whole call; `text` is a valid place for the
    // result pointer. A null token means the current user.
    let status = unsafe {
        SHGetKnownFolderPath(
            folder,
            KF_FLAG_DEFAULT as _,
            std::ptr::null_mut(),
            &mut text,
        )
    };
    let path = if status >= 0 && !text.is_null() {
        // SAFETY: on success `text` is a NUL-terminated UTF-16 string that stays valid until it
        // is freed below; the loop stops at its terminator.
        let units = unsafe {
            let mut len = 0usize;
            while *text.add(len) != 0 {
                len += 1;
            }
            std::slice::from_raw_parts(text, len)
        };
        Some(PathBuf::from(OsString::from_wide(units)))
    } else {
        None
    };
    // SAFETY: the buffer was allocated by SHGetKnownFolderPath, which says to free it this way
    // whether or not the call succeeded; freeing null is allowed.
    unsafe { CoTaskMemFree(text.cast()) };
    path.filter(|p| p.is_absolute())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Windows answers with the name it was told, the same the installer's shortcut carries.
    #[test]
    fn windows_knows_the_program_by_its_name() {
        use windows_sys::Win32::UI::Shell::GetCurrentProcessExplicitAppUserModelID;
        name_the_process();
        let mut text: *mut u16 = std::ptr::null_mut();
        // SAFETY: `text` is a valid place for the result pointer; on success it is a
        // NUL-terminated string, read up to its terminator and then freed.
        let told = unsafe {
            assert!(GetCurrentProcessExplicitAppUserModelID(&mut text) >= 0);
            let mut len = 0usize;
            while *text.add(len) != 0 {
                len += 1;
            }
            let told = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
            CoTaskMemFree(text.cast());
            told
        };
        assert_eq!(told, APP_USER_MODEL_ID);
        let script = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../tools/desktop/windows/latentjam.iss"
        );
        let script = std::fs::read_to_string(script).expect("the installer script is there");
        assert!(script.contains(&format!("AppUserModelID: \"{APP_USER_MODEL_ID}\"")));
    }

    #[test]
    fn the_ml_folder_is_beside_the_program() {
        assert_eq!(
            ml_dir_for(Path::new(r"C:\Programs\LatentJam\latentjam.exe")),
            Some(PathBuf::from(r"C:\Programs\LatentJam\ml"))
        );
        // A test is not an installed program.
        assert_eq!(bundled_ml_dir(), None);
    }

    #[test]
    fn windows_names_both_folders() {
        for folder in [&FOLDERID_RoamingAppData, &FOLDERID_LocalAppData] {
            let path = known_folder(folder).expect("Windows knows the folder");
            assert!(path.is_absolute(), "{}", path.display());
            assert!(path.is_dir(), "{}", path.display());
        }
    }

    /// On an ordinary start the variables and the system agree; this is what makes the variables
    /// a fair fallback.
    #[test]
    fn the_folders_match_the_variables() {
        let same = |folder: &GUID, var: &str| {
            let Some(from_var) = crate::non_empty_env(var) else {
                return;
            };
            let known = known_folder(folder).unwrap();
            assert_eq!(
                known.to_string_lossy().to_lowercase(),
                PathBuf::from(from_var).to_string_lossy().to_lowercase(),
                "{var}"
            );
        };
        same(&FOLDERID_RoamingAppData, "APPDATA");
        same(&FOLDERID_LocalAppData, "LOCALAPPDATA");
    }

    #[test]
    fn data_and_cache_are_two_folders_of_the_app() {
        let dirs = app_dirs();
        assert!(dirs.data.ends_with(APP_FOLDER));
        assert!(dirs.cache.ends_with(APP_FOLDER));
        assert_ne!(dirs.data, dirs.cache);
        assert!(dirs.data.is_absolute() && dirs.cache.is_absolute());
    }

    /// A folder Windows does not have (a GUID of zeros) is `None`, not a crash or an empty path.
    #[test]
    fn an_unknown_folder_is_none() {
        let nothing = GUID {
            data1: 0,
            data2: 0,
            data3: 0,
            data4: [0; 8],
        };
        assert!(known_folder(&nothing).is_none());
    }
}
