// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Windows: data that follows the user between computers under "Roaming", the cache under "Local".
// Windows is asked where those folders are; %APPDATA% and %LOCALAPPDATA% say the same on an
// ordinary start, but they are only variables a parent program may have changed or dropped, and a
// company network can move the real folders elsewhere.

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;

use lj_core::AppDirs;
use windows_sys::core::GUID;
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::UI::Shell::{
    FOLDERID_LocalAppData, FOLDERID_RoamingAppData, SHGetKnownFolderPath, KF_FLAG_DEFAULT,
};

#[path = "windows_media.rs"]
mod media;

pub use media::SystemMediaControls;

const APP_FOLDER: &str = "LatentJam";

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
