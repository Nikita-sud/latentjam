// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Everything that differs per OS, behind one small API. Each OS has its own module file; adding an
//! OS means adding a file, not editing the others.

use std::ffi::OsString;
use std::path::PathBuf;

use lj_core::AppDirs;

#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod os;
#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod os;
#[cfg(target_os = "windows")]
#[path = "windows.rs"]
mod os;

/// The models and data packs inside the app bundle, where the macOS package puts them.
#[cfg(target_os = "macos")]
pub use os::bundled_ml_dir;
/// Files opened with the app from Finder or the Dock, which macOS does not put on the command line.
#[cfg(target_os = "macos")]
pub use os::on_files_opened;
/// The system's media panel and the media keys: "Now Playing" on macOS, the media controls in the
/// volume flyout on Windows. Linux has none yet.
#[cfg(any(target_os = "macos", target_os = "windows"))]
pub use os::SystemMediaControls;
/// The menu bar at the top of the screen, which only macOS has.
#[cfg(target_os = "macos")]
pub use os::{install_app_menu, MenuCommand};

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

/// Shows the system's folder chooser. Returns `None` when the user cancels.
pub async fn pick_folder(title: &str) -> Option<PathBuf> {
    rfd::AsyncFileDialog::new()
        .set_title(title)
        .pick_folder()
        .await
        .map(|h| h.path().to_path_buf())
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
