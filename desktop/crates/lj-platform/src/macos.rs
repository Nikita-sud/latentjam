// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// macOS: the standard Library folders.

use lj_core::AppDirs;

#[path = "macos_media.rs"]
mod media;

#[path = "macos_menu.rs"]
mod menu;

pub use media::SystemMediaControls;
pub use menu::{install_app_menu, MenuCommand};

pub fn app_dirs() -> AppDirs {
    let lib = super::home_dir("HOME").join("Library");
    AppDirs {
        data: lib.join("Application Support").join("LatentJam"),
        cache: lib.join("Caches").join("LatentJam"),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn folders_are_under_the_users_library() {
        let dirs = super::app_dirs();
        assert!(dirs.data.ends_with("Library/Application Support/LatentJam"));
        assert!(dirs.cache.ends_with("Library/Caches/LatentJam"));
        assert_ne!(dirs.data, dirs.cache);
    }
}
