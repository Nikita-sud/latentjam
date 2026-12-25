// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! A library folder away for the scan (a drive unplugged, a share not there): the window says so
//! instead of showing an empty library as normal, and the scan's reach, not a look at the folder
//! afterwards, is what the analysis is told. A folder that was read but showed none of its songs
//! (emptied, or a mount point left empty) keeps them the same way, and is not called unreadable.

use std::sync::Arc;

use iced::Size;

use super::sound_shots::{deps, renderer, scratch, texts};
use crate::app::extra::{Dialog, Section, X};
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

/// How the window shows a folder whose song is gone for the second scan: `gone` takes the
/// folder away whole (its listing fails), otherwise only the song goes and the folder is there,
/// empty. Returns the app after the scan, on the Tracks page, and the song.
fn after_second_scan(name: &str, gone: bool) -> (App, std::path::PathBuf, std::path::PathBuf) {
    let root = scratch(name);
    let mnt = root.join("mnt");
    std::fs::create_dir_all(&mnt).unwrap();
    let song = mnt.join("a.mp3");
    std::fs::write(&song, b"x").unwrap();
    let cache = root.join("cache");
    // The scan before, with the drive there, then one without it.
    lj_core::library::scan(std::slice::from_ref(&mnt), &cache, &NoTags, &mut |_| {});
    if gone {
        std::fs::remove_dir_all(&mnt).unwrap();
    } else {
        std::fs::remove_file(&song).unwrap();
    }
    let second = lj_core::library::scan(std::slice::from_ref(&mnt), &cache, &NoTags, &mut |_| {});
    assert!(second.tracks.is_empty());

    let (mut a, _) = App::boot(deps(&root));
    // Not this test's business: no analysis process.
    a.deps.analysis.set_enabled(false);
    a.library.add_folder(mnt.clone()).unwrap();
    a.size = Size::new(1280.0, 2400.0);
    let g = a.scan_generation;
    let _ = a.update(Message::ScanFinished(
        g,
        Arc::from(Vec::new()),
        Arc::new(second.stats),
        Arc::new(second.reach),
    ));
    // The drive is back before anything else looks: what the scan saw still holds.
    std::fs::create_dir_all(&mnt).unwrap();
    std::fs::write(&song, b"x").unwrap();
    assert!(!a.x.scan_reach.vouches_gone(&lj_core::track_key(&song).0));
    let _ = a.update(Message::LibraryReady(
        g,
        Arc::new(Lib::build(Arc::from(Vec::new()))),
    ));
    let _ = a.update(Message::Go(Page::Tracks));
    (a, root, mnt)
}

#[test]
fn an_away_folder_is_named_and_its_songs_are_kept() {
    let (mut a, root, mnt) = after_second_scan("away", true);
    let r = renderer();
    assert!(shown(&r, &a, s::library_away()));
    assert!(shown(&r, &a, s::library_away_hint()));
    assert!(!shown(&r, &a, s::library_empty()));
    assert!(!shown(&r, &a, s::library_emptied()));
    let _ = a.update(Message::Go(Page::Settings));
    let _ = a.update(Message::X(X::Section(Section::Library)));
    assert!(shown(&r, &a, s::folder_away()));
    assert!(!shown(&r, &a, s::folder_emptied()));

    // Every folder removed: nothing is away any more, and nothing is vouched gone either.
    let _ = a.update(Message::X(X::RemoveFolder(mnt.clone())));
    assert!(a.x.scan_reach.away_folders().is_empty());
    assert!(!a
        .x
        .scan_reach
        .vouches_gone(&lj_core::track_key(&mnt.join("a.mp3")).0));
    let _ = std::fs::remove_dir_all(root);
}

/// A folder read whole that shows none of its songs (emptied, or a drive's mount point left
/// empty) is said to be just that, not "can't be read", and not an empty library either: its
/// songs are kept as an away folder's are.
#[test]
fn an_emptied_folder_is_shown_as_readable_and_its_songs_are_kept() {
    let (mut a, root, mnt) = after_second_scan("emptied", false);
    assert_eq!(a.x.scan_reach.emptied_folders(), std::slice::from_ref(&mnt));
    assert!(a.x.scan_reach.away_folders().is_empty());
    let r = renderer();
    assert!(shown(&r, &a, s::library_emptied()));
    assert!(shown(&r, &a, s::library_emptied_hint()));
    assert!(!shown(&r, &a, s::library_away()));
    assert!(!shown(&r, &a, s::library_empty()));
    let _ = a.update(Message::Go(Page::Settings));
    let _ = a.update(Message::X(X::Section(Section::Library)));
    assert!(shown(&r, &a, s::folder_emptied()));
    assert!(!shown(&r, &a, s::folder_away()));

    let _ = a.update(Message::X(X::RemoveFolder(mnt.clone())));
    assert!(a.x.scan_reach.emptied_folders().is_empty());
    let _ = std::fs::remove_dir_all(root);
}

/// Folders that were read but hold no file LatentJam plays: said so, with the folder's name (or
/// how many there are) and the kinds of files, not shown as if no folder was added.
#[test]
fn a_folder_without_supported_music_is_named_with_the_formats() {
    let root = scratch("no-music");
    let albums = root.join("My Albums");
    std::fs::create_dir_all(&albums).unwrap();
    std::fs::write(albums.join("notes.txt"), b"x").unwrap();
    let r = renderer();
    let (mut a, _) = App::boot(deps(&root));
    a.deps.analysis.set_enabled(false);
    a.size = Size::new(1280.0, 2400.0);
    let _ = a.update(Message::Go(Page::Tracks));
    assert!(shown(&r, &a, s::library_empty()), "no folder yet");
    assert!(!shown(&r, &a, &s::library_no_music_hint()));

    let scanned = |a: &mut App| {
        let cache = root.join("cache");
        let scan = lj_core::library::scan(a.library.folders(), &cache, &NoTags, &mut |_| {});
        let g = a.scan_generation;
        let _ = a.update(Message::ScanFinished(
            g,
            Arc::from(scan.tracks),
            Arc::new(scan.stats),
            Arc::new(scan.reach),
        ));
        let lib = Arc::new(Lib::build(Arc::from(Vec::new())));
        let _ = a.update(Message::LibraryReady(g, lib));
    };
    a.library.add_folder(albums).unwrap();
    scanned(&mut a);
    let words = s::library_no_music(a.library.folders());
    assert!(words.contains("My Albums"), "{words}");
    assert!(shown(&r, &a, &words));
    let hint = s::library_no_music_hint();
    for kind in lj_core::library::AUDIO_EXTENSIONS {
        assert!(hint.contains(&kind.to_uppercase()), "{kind}: {hint}");
    }
    assert!(shown(&r, &a, &hint));
    assert!(shown(&r, &a, s::add_folder()));
    assert!(!shown(&r, &a, s::library_empty()));
    // "Put some there and refresh": from here, or by picking the folder again.
    assert!(shown(&r, &a, s::refresh()));
    let _ = a.update(Message::FolderPicked(Some(root.join("My Albums"))));
    assert!(a.scanning.is_some());

    let second = root.join("second");
    std::fs::create_dir_all(&second).unwrap();
    a.library.add_folder(second.clone()).unwrap();
    scanned(&mut a);
    let words = s::library_no_music(a.library.folders());
    assert!(words.contains('2'), "{words}");
    assert!(shown(&r, &a, &words));

    // A song is there that the scan could not look at (a link whose drive is away; songs still in
    // the cloud are the same to it): not "no supported music".
    #[cfg(unix)]
    {
        let link = second.join("away.mp3");
        std::os::unix::fs::symlink(root.join("nowhere.mp3"), &link).unwrap();
        scanned(&mut a);
        assert!(shown(&r, &a, s::library_empty()));
        assert!(!shown(&r, &a, &hint));
        std::fs::remove_file(link).unwrap();
    }

    // A song is there but hidden by the listener: music was found.
    std::fs::write(second.join("a.mp3"), b"x").unwrap();
    scanned(&mut a);
    assert!(shown(&r, &a, s::library_empty()));
    assert!(!shown(&r, &a, &hint));
    let _ = std::fs::remove_dir_all(root);
}

/// The list of folders cannot be saved (here a folder stands where its file goes): the listener is
/// told, for a folder added and for one removed, and the list stays as it was.
#[test]
fn a_folder_list_that_cannot_be_saved_is_told() {
    let root = scratch("folders-unsaved");
    let (mut a, _) = App::boot(deps(&root));
    a.deps.analysis.set_enabled(false);
    let kept = root.join("kept");
    a.library.add_folder(kept.clone()).unwrap();
    let file = root.join("data").join("folders.json");
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir_all(file.join("in the way")).unwrap();

    let _ = a.update(Message::FolderPicked(Some(root.join("new"))));
    let told = a.x.snack.take().map(|s| s.text);
    assert_eq!(told.as_deref(), Some(s::manage_failed()));
    let _ = a.update(Message::X(X::RemoveFolder(kept.clone())));
    let told = a.x.snack.take().map(|s| s.text);
    assert_eq!(told.as_deref(), Some(s::manage_failed()));
    assert_eq!(a.library.folders(), [kept]);
    assert!(a.scanning.is_none());
    let _ = std::fs::remove_dir_all(root);
}

/// A Linux system with nothing to show a file dialog: the listener is told what to install, in the
/// tag editor when it was asked for there.
#[test]
fn a_system_without_file_dialogs_is_told_what_to_install() {
    let root = scratch("no-chooser");
    let (mut a, _) = App::boot(deps(&root));
    a.deps.analysis.set_enabled(false);
    let _ = a.update(Message::FolderPicked(None));
    assert!(a.x.snack.is_none(), "cancelled: nothing to say");
    let _ = a.update(Message::NoFileChooser);
    let told = a.x.snack.take().expect("told").text;
    assert!(
        told.contains("xdg-desktop-portal") && told.contains("zenity"),
        "{told}"
    );
    a.x.dialog = Some(Dialog::Tags {
        song: Arc::new(super::library_shots::song("m", "A", &["B"], "C", 1, 0)),
        form: None,
        error: None,
        saving: false,
        discard: false,
    });
    let _ = a.update(Message::NoFileChooser);
    assert!(a.x.snack.is_none(), "it would lie under the editor");
    let Some(Dialog::Tags { error, .. }) = &a.x.dialog else {
        panic!("the editor is gone");
    };
    assert_eq!(error.as_deref(), Some(told.as_str()));
    let _ = std::fs::remove_dir_all(root);
}
