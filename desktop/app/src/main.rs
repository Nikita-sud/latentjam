// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Wiring only: folders, audio and the window come from their crates.

use std::sync::Arc;

use lj_core::player::Player;

fn main() -> std::process::ExitCode {
    let dirs = lj_platform::app_dirs();
    eprintln!(
        "[app] data {} | cache {}",
        dirs.data.display(),
        dirs.cache.display()
    );
    let player = Player::new(
        Box::new(lj_audio::SymphoniaFactory),
        lj_audio::default_output(),
    );
    let deps = lj_ui::Deps {
        dirs,
        tag_reader: Arc::new(lj_audio::LoftyTagReader),
        player: Arc::new(player),
    };
    match lj_ui::run(deps) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("[app] {e}");
            std::process::ExitCode::FAILURE
        }
    }
}
