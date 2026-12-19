// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Not a Kotlin port: a save never changes what a track's path is. The library keeps tracks that
// are symbolic links and files with more than one name; a tag edit that rewrites the whole file
// must land in the file itself, leave a link a link and every other name pointing at the edit,
// and keep what the system stores beside the bytes (owner, extended attributes, access list,
// creation date). Real files under the temp dir; the audio is the synthetic fixtures'.

#![cfg(unix)]

#[path = "write_e_support/mod.rs"]
mod support;

use std::fs;
use std::os::unix::fs::{symlink, MetadataExt};
use std::path::{Path, PathBuf};

use lj_tags::write::{
    AtomicReplacer, DurableWriter, FileRecoveryDirectory, FileTargetFile, RecoveryDirectory,
    RenameReplacer, ReplaceWay, WriteResult,
};
use support::write_fixtures::{self, Case};

const KEY: &str = "the-track";

struct Place {
    root: PathBuf,
    store: FileRecoveryDirectory,
}

impl Place {
    fn new(tag: &str) -> Place {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let root =
            std::env::temp_dir().join(format!("lj-tags-linked-{}-{n}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("store")).unwrap();
        fs::create_dir_all(root.join("music")).unwrap();
        fs::create_dir_all(root.join("archive")).unwrap();
        let store = FileRecoveryDirectory::new(root.join("store"));
        Place { root, store }
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.root.join(rel)
    }

    fn replacer(&self, track: &Path) -> RenameReplacer {
        let track = track.to_path_buf();
        RenameReplacer::for_volume(self.store.root(), &self.root, move |k: &str| {
            (k == KEY).then(|| track.clone())
        })
        .expect("one temp folder, one volume")
    }

    /// Saves `case`'s edit into `track` (as the library spells it) through the atomic replacer.
    fn save(&self, track: &Path, case: &Case) -> WriteResult {
        let replacer = self.replacer(track);
        let mut n = 0;
        let writer = DurableWriter::new(
            &self.store,
            move || {
                n += 1;
                format!("w{n}")
            },
            Some(&replacer as &dyn AtomicReplacer),
        );
        let target = FileTargetFile::open(track).unwrap();
        let text = track.to_string_lossy().to_string();
        writer.write(KEY, &target, &case.edits, None, Some(&text))
    }

    fn assert_store_empty(&self) {
        assert!(
            self.store.names().unwrap().is_empty(),
            "{:?}",
            self.store.names()
        );
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn rewrite() -> Case {
    write_fixtures::rewrites().into_iter().next().unwrap()
}

fn in_place() -> Case {
    write_fixtures::in_place().into_iter().next().unwrap()
}

fn is_link(path: &Path) -> bool {
    fs::symlink_metadata(path).unwrap().file_type().is_symlink()
}

fn saved(result: &WriteResult) -> bool {
    matches!(result, WriteResult::Saved { .. })
}

#[test]
fn a_relative_link_stays_a_link_and_its_file_takes_the_edit() {
    let place = Place::new("relative");
    let case = rewrite();
    let real = place.path("archive/real.mp3");
    fs::write(&real, &case.original).unwrap();
    let link = place.path("music/track.mp3");
    symlink("../archive/real.mp3", &link).unwrap();

    let result = place.save(&link, &case);
    assert!(saved(&result), "{result:?}");
    assert!(is_link(&link), "the link was replaced by a file");
    assert_eq!(
        Path::new("../archive/real.mp3"),
        fs::read_link(&link).unwrap()
    );
    assert_eq!(write_fixtures::expected(&case), fs::read(&real).unwrap());
    place.assert_store_empty();
}

#[test]
fn a_chain_of_links_ends_in_the_edited_file() {
    let place = Place::new("chain");
    let case = rewrite();
    let real = place.path("archive/real.mp3");
    fs::write(&real, &case.original).unwrap();
    let middle = place.path("archive/middle.mp3");
    symlink(&real, &middle).unwrap();
    let link = place.path("music/track.mp3");
    symlink("../archive/middle.mp3", &link).unwrap();

    let result = place.save(&link, &case);
    assert!(saved(&result), "{result:?}");
    assert!(is_link(&link) && is_link(&middle));
    assert_eq!(write_fixtures::expected(&case), fs::read(&real).unwrap());
    place.assert_store_empty();
}

#[test]
fn an_in_place_patch_through_a_link_leaves_it_a_link() {
    let place = Place::new("patch");
    let case = in_place();
    let real = place.path("archive/real.mp3");
    fs::write(&real, &case.original).unwrap();
    let link = place.path("music/track.mp3");
    symlink("../archive/real.mp3", &link).unwrap();

    let result = place.save(&link, &case);
    assert!(
        matches!(
            result,
            WriteResult::Saved {
                rewritten: false,
                ..
            }
        ),
        "{result:?}"
    );
    assert!(is_link(&link));
    assert_eq!(write_fixtures::expected(&case), fs::read(&real).unwrap());
}

#[test]
fn every_name_of_a_hard_linked_track_shows_the_edit() {
    let place = Place::new("hard");
    let case = rewrite();
    let first = place.path("music/track.mp3");
    fs::write(&first, &case.original).unwrap();
    let second = place.path("archive/same.mp3");
    fs::hard_link(&first, &second).unwrap();
    let inode = fs::metadata(&first).unwrap().ino();
    assert_eq!(
        ReplaceWay::CopyOver,
        place.replacer(&first).way(KEY).unwrap()
    );

    let result = place.save(&first, &case);
    assert!(saved(&result), "{result:?}");
    let expected = write_fixtures::expected(&case);
    assert_eq!(expected, fs::read(&first).unwrap());
    assert_eq!(
        expected,
        fs::read(&second).unwrap(),
        "the other name kept the old tags"
    );
    assert_eq!(inode, fs::metadata(&first).unwrap().ino());
    assert_eq!(2, fs::metadata(&first).unwrap().nlink());
    place.assert_store_empty();
}

#[test]
fn a_rename_over_a_hard_linked_track_is_refused() {
    let place = Place::new("hard-rename");
    let first = place.path("music/track.mp3");
    fs::write(&first, b"old bytes").unwrap();
    fs::hard_link(&first, place.path("archive/same.mp3")).unwrap();
    fs::write(place.store.root().join("w1.staged"), b"new").unwrap();

    assert!(place.replacer(&first).replace(KEY, "w1.staged").is_err());
    assert_eq!(b"old bytes".to_vec(), fs::read(&first).unwrap());
    assert_eq!(2, fs::metadata(&first).unwrap().nlink());
    assert!(place.store.root().join("w1.staged").exists());
}

#[test]
fn a_plain_or_linked_track_on_the_stores_volume_is_renamed_over() {
    let place = Place::new("way");
    let real = place.path("archive/real.mp3");
    fs::write(&real, b"old").unwrap();
    let link = place.path("music/track.mp3");
    symlink("../archive/real.mp3", &link).unwrap();
    assert_eq!(ReplaceWay::Rename, place.replacer(&real).way(KEY).unwrap());
    assert_eq!(ReplaceWay::Rename, place.replacer(&link).way(KEY).unwrap());
}

#[test]
fn a_save_through_a_dangling_link_fails_before_anything_is_written() {
    let place = Place::new("dangling-save");
    let case = rewrite();
    let real = place.path("archive/real.mp3");
    fs::write(&real, &case.original).unwrap();
    let link = place.path("music/track.mp3");
    symlink("../archive/real.mp3", &link).unwrap();
    // Opened while the link still led somewhere; the file then moved away.
    let target = FileTargetFile::open(&link).unwrap();
    fs::rename(&real, place.path("archive/moved.mp3")).unwrap();

    let replacer = place.replacer(&link);
    assert!(replacer.way(KEY).is_err());
    let writer = DurableWriter::new(
        &place.store,
        || "w1".to_string(),
        Some(&replacer as &dyn AtomicReplacer),
    );
    let result = writer.write(KEY, &target, &case.edits, None, None);
    assert!(
        matches!(result, WriteResult::Failed { touched: false, .. }),
        "{result:?}"
    );
    assert!(is_link(&link));
    assert_eq!(
        case.original,
        fs::read(place.path("archive/moved.mp3")).unwrap()
    );
    place.assert_store_empty();
}

#[test]
fn a_dangling_link_is_refused_and_nothing_changes() {
    let place = Place::new("dangling");
    let link = place.path("music/track.mp3");
    symlink("../archive/gone.mp3", &link).unwrap();
    fs::write(place.store.root().join("w1.staged"), b"new").unwrap();

    let replacer = place.replacer(&link);
    let error = replacer.replace(KEY, "w1.staged").err().expect("refused");
    assert!(!error.to_string().is_empty());
    assert!(is_link(&link), "the dangling link was replaced");
    assert!(!place.path("archive/gone.mp3").exists());
    assert!(place.store.root().join("w1.staged").exists());
}

#[test]
fn a_looping_link_is_refused_and_nothing_changes() {
    let place = Place::new("loop");
    let a = place.path("music/a.mp3");
    let b = place.path("music/b.mp3");
    symlink(&b, &a).unwrap();
    symlink(&a, &b).unwrap();
    fs::write(place.store.root().join("w1.staged"), b"new").unwrap();

    let replacer = place.replacer(&a);
    assert!(replacer.replace(KEY, "w1.staged").is_err());
    assert!(is_link(&a) && is_link(&b));
    assert!(place.store.root().join("w1.staged").exists());
}

#[test]
fn a_track_that_is_a_folder_is_refused() {
    let place = Place::new("folder");
    let folder = place.path("music/album.mp3");
    fs::create_dir_all(&folder).unwrap();
    fs::write(place.store.root().join("w1.staged"), b"new").unwrap();
    assert!(place.replacer(&folder).replace(KEY, "w1.staged").is_err());
    assert!(folder.is_dir());
    assert!(place.store.root().join("w1.staged").exists());
}

#[cfg(target_os = "macos")]
mod mac {
    use super::*;
    use std::ffi::CString;
    use std::os::macos::fs::FileTimesExt;
    use std::os::unix::ffi::OsStrExt;
    use std::process::Command;
    use std::time::{Duration, UNIX_EPOCH};

    fn c(path: &Path) -> CString {
        CString::new(path.as_os_str().as_bytes()).unwrap()
    }

    fn set_xattr(path: &Path, name: &str, value: &[u8]) {
        let name = CString::new(name).unwrap();
        let done = unsafe {
            libc::setxattr(
                c(path).as_ptr(),
                name.as_ptr(),
                value.as_ptr().cast(),
                value.len(),
                0,
                0,
            )
        };
        assert_eq!(0, done, "{}", std::io::Error::last_os_error());
    }

    fn get_xattr(path: &Path, name: &str) -> Option<Vec<u8>> {
        let name = CString::new(name).unwrap();
        let mut buf = vec![0u8; 4096];
        let n = unsafe {
            libc::getxattr(
                c(path).as_ptr(),
                name.as_ptr(),
                buf.as_mut_ptr().cast(),
                buf.len(),
                0,
                0,
            )
        };
        (n >= 0).then(|| {
            buf.truncate(n as usize);
            buf
        })
    }

    /// The access list as `ls -le` prints it, without the first line (which holds the times).
    fn access_list(path: &Path) -> String {
        let out = Command::new("/bin/ls")
            .arg("-le")
            .arg(path)
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .skip(1)
            .collect::<Vec<_>>()
            .join("\n")
    }

    const FINDER_TAGS: &str = "com.apple.metadata:_kMDItemUserTags";
    // A binary plist of ["Red\n6"]: what Finder writes for a red tag.
    const RED: &[u8] = b"bplist00\xa1\x01URed\n6\x08\n\x00\x00\x00\x00\x00\x00\x01\x01\x00\x00\x00\x00\x00\x00\x00\x02\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x10";

    fn dress(real: &Path) -> std::time::SystemTime {
        set_xattr(real, FINDER_TAGS, RED);
        set_xattr(real, "com.apple.metadata:kMDItemComment", b"from the attic");
        set_xattr(real, "org.latentjam.test", b"kept");
        set_xattr(real, QUARANTINE, MARK);
        give_other_group(real);
        let status = Command::new("/bin/chmod")
            .args(["+a", "everyone allow readextattr"])
            .arg(real)
            .status()
            .unwrap();
        assert!(status.success());
        let long_ago = UNIX_EPOCH + Duration::from_secs(1_000_000_000);
        fs::OpenOptions::new()
            .write(true)
            .open(real)
            .unwrap()
            .set_times(fs::FileTimes::new().set_created(long_ago))
            .unwrap();
        long_ago
    }

    const QUARANTINE: &str = "com.apple.quarantine";
    const MARK: &[u8] = b"0083;5f000000;Safari;";

    /// Moves the file to a group of this user's other than its own, where there is one: the
    /// replacer must give the new file the same.
    fn give_other_group(real: &Path) {
        let mine = fs::metadata(real).unwrap().gid();
        let mut groups = vec![0 as libc::gid_t; 64];
        let n = unsafe { libc::getgroups(groups.len() as i32, groups.as_mut_ptr()) };
        assert!(n >= 0);
        groups.truncate(n as usize);
        if let Some(other) = groups.into_iter().find(|g| *g != mine) {
            std::os::unix::fs::chown(real, None, Some(other)).unwrap();
        }
    }

    fn check(real: &Path, long_ago: std::time::SystemTime, acl: &str, owner: (u32, u32)) {
        let now = fs::metadata(real).unwrap();
        assert_eq!(owner, (now.uid(), now.gid()));
        assert_eq!(Some(RED.to_vec()), get_xattr(real, FINDER_TAGS));
        assert_eq!(
            Some(b"from the attic".to_vec()),
            get_xattr(real, "com.apple.metadata:kMDItemComment")
        );
        assert_eq!(
            Some(b"kept".to_vec()),
            get_xattr(real, "org.latentjam.test")
        );
        assert_eq!(Some(MARK.to_vec()), get_xattr(real, QUARANTINE));
        assert_eq!(long_ago, fs::metadata(real).unwrap().created().unwrap());
        assert_eq!(acl, access_list(real));
        assert!(access_list(real).contains("allow readextattr"));
    }

    fn owner(real: &Path) -> (u32, u32) {
        let m = fs::metadata(real).unwrap();
        (m.uid(), m.gid())
    }

    fn undress(real: &Path) {
        // Leaves the file as the temp folder made it.
        let _ = Command::new("/bin/chmod").args(["-N"]).arg(real).status();
    }

    #[test]
    fn finder_tags_comments_the_access_list_and_the_creation_date_survive_a_rewrite() {
        let place = Place::new("xattr");
        let case = rewrite();
        let real = place.path("music/track.mp3");
        fs::write(&real, &case.original).unwrap();
        let long_ago = dress(&real);
        let acl = access_list(&real);
        let owner = owner(&real);

        let result = place.save(&real, &case);
        let now = fs::read(&real).unwrap();
        let checked = std::panic::catch_unwind(|| check(&real, long_ago, &acl, owner));
        undress(&real);
        assert!(saved(&result), "{result:?}");
        assert_eq!(write_fixtures::expected(&case), now);
        checked.unwrap();
    }

    #[test]
    fn the_attributes_of_a_linked_track_are_its_files() {
        let place = Place::new("xattr-link");
        let case = rewrite();
        let real = place.path("archive/real.mp3");
        fs::write(&real, &case.original).unwrap();
        let long_ago = dress(&real);
        let acl = access_list(&real);
        let owner = owner(&real);
        let link = place.path("music/track.mp3");
        symlink("../archive/real.mp3", &link).unwrap();

        let result = place.save(&link, &case);
        let linked = is_link(&link);
        let checked = std::panic::catch_unwind(|| check(&real, long_ago, &acl, owner));
        undress(&real);
        if !linked {
            undress(&link);
        }
        assert!(saved(&result), "{result:?}");
        assert!(linked);
        checked.unwrap();
    }
}
