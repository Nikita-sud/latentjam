// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The picture an album's folder keeps beside its tracks (`cover.jpg`, `folder.png`), for tracks
//! that hold none themselves. On Android the system's media library looks beside the file too;
//! here only a picture named as a cover is taken, so a photo left among the music is never shown
//! as one.

use std::fs;
use std::path::{Path, PathBuf};

/// The names, best first, without case. `AlbumArt…` are Windows Media Player's.
const NAMES: &[&str] = &["cover", "folder", "front", "album", "albumart", "artwork"];

/// Best first: of two pictures with one name the JPEG or PNG is what every system decodes.
const EXTENSIONS: &[&str] = &["jpg", "jpeg", "png", "webp"];

/// The cover picture beside `track`: in its folder, else, in a folder of one disc ("CD 2"), in
/// the folder above. Lists the folder; opens no file.
pub fn folder_picture(track: &Path) -> Option<PathBuf> {
    let dir = track.parent()?;
    best_in(dir).or_else(|| {
        let name = dir.file_name()?.to_str()?;
        is_disc(name).then(|| best_in(dir.parent()?)).flatten()
    })
}

fn best_in(dir: &Path) -> Option<PathBuf> {
    let own = dir.file_name().map(|n| n.to_string_lossy().to_lowercase());
    let mut found: Vec<_> = fs::read_dir(dir)
        .ok()?
        .filter_map(|e| {
            let path = e.ok()?.path();
            let rank = rank(&path, own.as_deref())?;
            Some((rank, path))
        })
        .collect();
    found.sort();
    found.into_iter().map(|(_, p)| p).find(|p| {
        // Follows a link; a picture a cloud keeps elsewhere is left there, as tracks are.
        fs::metadata(p).is_ok_and(|md| md.is_file() && md.len() > 0 && super::is_on_disk(&md))
    })
}

/// How well a file's name says "cover" (less is better); none: it does not.
fn rank(path: &Path, folder: Option<&str>) -> Option<(usize, usize)> {
    let extension = path.extension()?.to_str()?.to_lowercase();
    let extension = EXTENSIONS.iter().position(|e| *e == extension)?;
    let stem = path.file_stem()?.to_str()?.to_lowercase();
    let name = if let Some(i) = NAMES.iter().position(|n| *n == stem) {
        i
    } else if folder == Some(stem.as_str()) {
        NAMES.len()
    } else if stem.starts_with("albumart") {
        NAMES.len() + if stem.ends_with("large") { 1 } else { 2 }
    } else {
        return None;
    };
    Some((name, extension))
}

/// "CD1", "Disc 2", "disk-03".
fn is_disc(name: &str) -> bool {
    let name = name.to_lowercase();
    ["cd", "disc", "disk"].iter().any(|word| {
        name.strip_prefix(word).is_some_and(|rest| {
            let n = rest.trim_start_matches([' ', '-', '_', '.']);
            !n.is_empty() && n.len() <= 2 && n.bytes().all(|b| b.is_ascii_digit())
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_best_named_picture_is_taken_and_a_photo_is_not() {
        let root = super::super::tests::temp_dir("folder-picture");
        let dir = root.join("Kites");
        fs::create_dir_all(&dir).unwrap();
        let track = dir.join("01.mp3");
        let put = |name: &str| fs::write(dir.join(name), b"x").unwrap();
        put("01.mp3");
        put("IMG_2041.jpg");
        put("cover.txt");
        assert_eq!(folder_picture(&track), None);
        // Each better than all before it.
        for name in [
            "AlbumArtSmall.jpg",
            "AlbumArt_{0F}_Large.jpg",
            "kites.png",
            "Folder.PNG",
            "Folder.jpeg",
            "COVER.webp",
            "Cover.jpg",
        ] {
            put(name);
            let taken = folder_picture(&track).unwrap();
            // A disk may keep another case of a name: compared without it.
            let taken = taken.file_name().unwrap().to_str().unwrap().to_lowercase();
            assert_eq!(taken, name.to_lowercase());
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_disc_of_an_album_takes_the_albums_picture() {
        let root = super::super::tests::temp_dir("folder-picture-disc");
        for d in ["CD 1", "Disc2", "Demos"] {
            fs::create_dir_all(root.join(d)).unwrap();
        }
        let cover = root.join("cover.jpg");
        fs::write(&cover, b"x").unwrap();
        assert_eq!(
            folder_picture(&root.join("CD 1/a.mp3")),
            Some(cover.clone())
        );
        assert_eq!(folder_picture(&root.join("Disc2/a.mp3")), Some(cover));
        assert_eq!(folder_picture(&root.join("Demos/a.mp3")), None);
        // Its own first; an empty file and a folder of that name are no picture.
        let own = root.join("CD 1").join("folder.jpg");
        fs::write(&own, b"x").unwrap();
        fs::write(root.join("CD 1/cover.jpg"), b"").unwrap();
        fs::create_dir(root.join("CD 1/cover.png")).unwrap();
        assert_eq!(folder_picture(&root.join("CD 1/a.mp3")), Some(own));
        fs::remove_dir_all(root).unwrap();
    }
}
