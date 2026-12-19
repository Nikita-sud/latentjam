// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! A library folder away for the scan (a drive unplugged, a mount point left empty): the window
//! says so instead of showing an empty library as normal, and the scan's reach, not a look at
//! the folder afterwards, is what the analysis is told.

use std::sync::Arc;

use iced::Size;

use super::sound_shots::{deps, renderer, scratch, texts};
use crate::app::extra::{Section, X};
use crate::app::library::Lib;
use crate::app::{App, Message, Page};
use crate::strings as s;

struct NoTags;

impl lj_core::TagReader for NoTags {
    fn read(&self, _: &std::path::Path) -> lj_core::Result<lj_core::TagInfo> {
        Ok(lj_core::TagInfo::default())
    }
}

fn shown(r: &iced::Renderer, a: &App, words: &str) -> bool {
    texts(r, a).iter().any(|(t, _)| t == words)
}

#[test]
fn an_away_folder_is_named_and_its_songs_are_kept() {
    let root = scratch("away");
    let mnt = root.join("mnt");
    std::fs::create_dir_all(&mnt).unwrap();
    let song = mnt.join("a.mp3");
    std::fs::write(&song, b"x").unwrap();
    let cache = root.join("cache");
    // The scan before, with the drive there, then one with its mount point empty.
    lj_core::library::scan(std::slice::from_ref(&mnt), &cache, &NoTags, &mut |_| {});
    std::fs::remove_file(&song).unwrap();
    let away = lj_core::library::scan(std::slice::from_ref(&mnt), &cache, &NoTags, &mut |_| {});
    assert!(away.tracks.is_empty());

    let r = renderer();
    let (mut a, _) = App::boot(deps(&root));
    // Not this test's business: no analysis process.
    a.deps.analysis.set_enabled(false);
    a.library.add_folder(mnt.clone()).unwrap();
    a.size = Size::new(1280.0, 2400.0);
    let g = a.scan_generation;
    let _ = a.update(Message::ScanFinished(
        g,
        Arc::from(Vec::new()),
        Arc::new(away.stats),
        Arc::new(away.reach),
    ));
    // The drive is back before anything else looks: what the scan saw still holds.
    std::fs::write(&song, b"x").unwrap();
    assert!(!a.x.scan_reach.vouches_gone(&lj_core::track_key(&song).0));
    let _ = a.update(Message::LibraryReady(
        g,
        Arc::new(Lib::build(Arc::from(Vec::new()))),
    ));

    let _ = a.update(Message::Go(Page::Tracks));
    assert!(shown(&r, &a, s::library_away()));
    assert!(shown(&r, &a, s::library_away_hint()));
    assert!(!shown(&r, &a, s::library_empty()));
    let _ = a.update(Message::Go(Page::Settings));
    let _ = a.update(Message::X(X::Section(Section::Library)));
    assert!(shown(&r, &a, s::folder_away()));

    // Every folder removed: nothing is away any more, and nothing is vouched gone either.
    let _ = a.update(Message::X(X::RemoveFolder(mnt.clone())));
    assert!(a.x.scan_reach.away_folders().is_empty());
    assert!(!a.x.scan_reach.vouches_gone(&lj_core::track_key(&song).0));
    let _ = std::fs::remove_dir_all(root);
}
