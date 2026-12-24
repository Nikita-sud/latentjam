// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// macOS: the standard Library folders.

use std::path::{Path, PathBuf};

use lj_core::AppDirs;

#[path = "macos_media.rs"]
mod media;

#[path = "macos_menu.rs"]
mod menu;

#[path = "macos_open.rs"]
mod open;

#[path = "macos_patch.rs"]
mod patch;

#[path = "macos_window.rs"]
mod window;

pub use media::SystemMediaControls;
pub use menu::{install_app_menu, relabel_app_menu, MenuCommand, MenuTitles};
pub use open::on_files_opened;
pub use patch::{clear_window_patch, set_window_patch, set_window_patch_if, WindowPatch};
pub use window::{
    hide_all_windows, hide_window, on_reopen, on_title_bar_height, on_will_terminate,
    on_window_visibility, quit_app, show_window, title_bar_height, window_is_visible,
};

/// Runs `work` on the main thread once what the main thread is doing now is over. Called from
/// inside the drawing of a frame, `work` runs after that frame has been handed to the screen.
pub fn after_this_event(work: impl FnOnce() + Send + 'static) {
    dispatch2::DispatchQueue::main().exec_async(work);
}

pub fn app_dirs() -> AppDirs {
    let lib = super::home_dir("HOME").join("Library");
    AppDirs {
        data: lib.join("Application Support").join("LatentJam"),
        cache: lib.join("Caches").join("LatentJam"),
    }
}

/// The `ml` folder inside the app bundle (`LatentJam.app/Contents/Resources/ml`): the models and
/// data packs the package script puts there. `None` when the program was not started from a
/// bundle (`cargo run`, a test) or the bundle was built without them.
pub fn bundled_ml_dir() -> Option<PathBuf> {
    // The Dock and Finder start the real file; a symlink to it from a terminal must not hide the bundle.
    let exe = std::env::current_exe().ok()?.canonicalize().ok()?;
    let dir = ml_dir_for(&exe)?;
    dir.is_dir().then_some(dir)
}

/// Where the `ml` folder is for a program at `exe`, if `exe` is inside a bundle.
fn ml_dir_for(exe: &Path) -> Option<PathBuf> {
    let macos = exe.parent()?;
    let contents = macos.parent()?;
    let inside_bundle = macos.file_name()? == "MacOS" && contents.file_name()? == "Contents";
    inside_bundle.then(|| contents.join("Resources").join("ml"))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    #[test]
    fn the_ml_folder_is_found_only_inside_a_bundle() {
        let inside = Path::new("/Applications/LatentJam.app/Contents/MacOS/latentjam");
        assert_eq!(
            super::ml_dir_for(inside).as_deref(),
            Some(Path::new(
                "/Applications/LatentJam.app/Contents/Resources/ml"
            ))
        );
        let cargo = Path::new("/work/desktop/target/release/latentjam");
        assert_eq!(super::ml_dir_for(cargo), None);
        assert_eq!(super::ml_dir_for(Path::new("/latentjam")), None);
    }

    #[test]
    fn folders_are_under_the_users_library() {
        let dirs = super::app_dirs();
        assert!(dirs.data.ends_with("Library/Application Support/LatentJam"));
        assert!(dirs.cache.ends_with("Library/Caches/LatentJam"));
        assert_ne!(dirs.data, dirs.cache);
    }
}
