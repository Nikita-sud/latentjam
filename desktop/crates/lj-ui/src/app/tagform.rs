// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The Edit tags forms as plain data: one file (every field) and several files (the fields they
//! share, BulkTagEditorSheet.kt). What changed, what is wrong with a value, and the [`TagEdits`]
//! a save asks lj-tags for. Saving itself goes through lj-tags' durable writer (`save`).

use std::path::{Path, PathBuf};

use lj_tags::tag_model::{TagEdits, TagNumbers};
use lj_tags::write::{DurableWriter, FileRecoveryDirectory, FileTargetFile, WriteResult};
use lj_tags::{TagRefusal, TagSnapshot};

use crate::strings as s;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Field {
    Title,
    Artist,
    Album,
    AlbumArtist,
    Genre,
    Year,
    Track,
    TrackTotal,
    Disc,
    DiscTotal,
    Lyrics,
}

impl Field {
    pub const ALL: [Field; 11] = [
        Field::Title,
        Field::Artist,
        Field::Album,
        Field::AlbumArtist,
        Field::Genre,
        Field::Year,
        Field::Track,
        Field::TrackTotal,
        Field::Disc,
        Field::DiscTotal,
        Field::Lyrics,
    ];
    /// The fields several files can share (the phone's bulk editor).
    pub const BULK: [Field; 8] = [
        Field::Album,
        Field::AlbumArtist,
        Field::Artist,
        Field::Genre,
        Field::Year,
        Field::TrackTotal,
        Field::Disc,
        Field::DiscTotal,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Field::Title => s::info_title(),
            Field::Artist => s::info_artist(),
            Field::Album => s::info_album(),
            Field::AlbumArtist => s::info_album_artist(),
            Field::Genre => s::info_genre(),
            Field::Year => s::info_year(),
            Field::Track => s::info_track(),
            Field::TrackTotal => s::info_track_total(),
            Field::Disc => s::info_disc(),
            Field::DiscTotal => s::info_disc_total(),
            Field::Lyrics => s::info_lyrics(),
        }
    }

    fn index(self) -> usize {
        Field::ALL.iter().position(|f| *f == self).unwrap_or(0)
    }

    fn is_number(self) -> bool {
        matches!(
            self,
            Field::Track | Field::TrackTotal | Field::Disc | Field::DiscTotal
        )
    }

    /// The value as the file holds it.
    pub fn of(self, t: &TagSnapshot) -> String {
        let n = |v: Option<i32>| v.map(|n| n.to_string()).unwrap_or_default();
        match self {
            Field::Title => t.title.clone().unwrap_or_default(),
            Field::Artist => t.artist.clone().unwrap_or_default(),
            Field::Album => t.album.clone().unwrap_or_default(),
            Field::AlbumArtist => t.album_artist.clone().unwrap_or_default(),
            Field::Genre => t.genre.clone().unwrap_or_default(),
            Field::Year => t.year.clone().unwrap_or_default(),
            Field::Track => n(t.track_number),
            Field::TrackTotal => n(t.track_total),
            Field::Disc => n(t.disc_number),
            Field::DiscTotal => n(t.disc_total),
            Field::Lyrics => t.lyrics.clone().unwrap_or_default(),
        }
    }

    fn set(self, e: &mut TagEdits, v: Option<String>) {
        match self {
            Field::Title => e.title = v,
            Field::Artist => e.artist = v,
            Field::Album => e.album = v,
            Field::AlbumArtist => e.album_artist = v,
            Field::Genre => e.genre = v,
            Field::Year => e.year = v,
            Field::Track => e.track_number = v,
            Field::TrackTotal => e.track_total = v,
            Field::Disc => e.disc_number = v,
            Field::DiscTotal => e.disc_total = v,
            Field::Lyrics => e.lyrics = v,
        }
    }
}

/// What is wrong with `value` in `field`, in the phone's words; none when it can be saved.
pub fn problem(field: Field, value: &str) -> Option<&'static str> {
    let v = value.trim();
    if v.is_empty() {
        return None;
    }
    if field.is_number() && TagNumbers::strict(v).is_none() {
        return Some(s::tag_bad_number());
    }
    if field == Field::Year && !TagNumbers::is_year_or_date(v) {
        return Some(s::tag_bad_year());
    }
    None
}

/// The phone's words for a file the editor leaves alone.
pub fn refusal_words(r: TagRefusal) -> &'static str {
    match r {
        TagRefusal::UnsupportedFormat => s::tag_unsupported(),
        _ => s::tag_damaged(),
    }
}

/// One file's form.
#[derive(Clone, Debug)]
pub struct TagForm {
    pub path: PathBuf,
    pub id: String,
    pub original: [String; 11],
    pub value: [String; 11],
    /// Why the file cannot be edited, when it cannot.
    pub refused: Option<&'static str>,
}

impl TagForm {
    pub fn new(path: PathBuf, id: String, snap: &TagSnapshot) -> TagForm {
        let original = Field::ALL.map(|f| f.of(snap));
        TagForm {
            path,
            id,
            value: original.clone(),
            original,
            refused: snap.refusal.map(refusal_words),
        }
    }

    pub fn get(&self, f: Field) -> &str {
        &self.value[f.index()]
    }

    pub fn set(&mut self, f: Field, v: String) {
        self.value[f.index()] = v;
    }

    pub fn error(&self, f: Field) -> Option<&'static str> {
        problem(f, self.get(f))
    }

    pub fn changed(&self) -> bool {
        Field::ALL
            .iter()
            .any(|f| self.value[f.index()] != self.original[f.index()])
    }

    pub fn can_save(&self) -> bool {
        self.refused.is_none()
            && self.changed()
            && Field::ALL.iter().all(|f| self.error(*f).is_none())
    }

    /// Only what changed: an emptied field is removed, the others set (trimmed; lyrics as typed).
    pub fn edits(&self) -> TagEdits {
        let mut e = TagEdits::default();
        for f in Field::ALL {
            let (a, b) = (&self.original[f.index()], &self.value[f.index()]);
            if a != b {
                let v = if f == Field::Lyrics {
                    b.clone()
                } else {
                    b.trim().to_string()
                };
                f.set(&mut e, Some(v));
            }
        }
        e
    }
}

/// One field of the several-files form.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BulkField {
    /// What every file holds; none when they differ.
    pub common: Option<String>,
    pub value: String,
    /// "Remove from every file".
    pub removed: bool,
}

impl BulkField {
    pub fn changed(&self) -> bool {
        if self.removed {
            return self.common.as_deref() != Some("");
        }
        match &self.common {
            Some(c) => c != &self.value,
            // Different values stay unless something is typed.
            None => !self.value.trim().is_empty(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct BulkForm {
    pub files: Vec<(PathBuf, String)>,
    pub fields: Vec<(Field, BulkField)>,
    /// Files whose tags cannot be edited; left out of the save.
    pub refused: usize,
}

impl BulkForm {
    pub fn new(files: Vec<(PathBuf, String, TagSnapshot)>) -> BulkForm {
        let refused = files.iter().filter(|f| !f.2.editable()).count();
        let ok: Vec<&(PathBuf, String, TagSnapshot)> =
            files.iter().filter(|f| f.2.editable()).collect();
        let fields = Field::BULK
            .iter()
            .map(|&f| {
                let mut vals = ok.iter().map(|x| f.of(&x.2));
                let first = vals.next().unwrap_or_default();
                let same = ok.iter().all(|x| f.of(&x.2) == first);
                let common = same.then_some(first);
                (
                    f,
                    BulkField {
                        value: common.clone().unwrap_or_default(),
                        common,
                        removed: false,
                    },
                )
            })
            .collect();
        BulkForm {
            files: ok.iter().map(|x| (x.0.clone(), x.1.clone())).collect(),
            fields,
            refused,
        }
    }

    pub fn field_mut(&mut self, f: Field) -> Option<&mut BulkField> {
        self.fields.iter_mut().find(|x| x.0 == f).map(|x| &mut x.1)
    }

    pub fn error(&self, f: Field) -> Option<&'static str> {
        let b = self.fields.iter().find(|x| x.0 == f)?;
        if b.1.removed {
            None
        } else {
            problem(f, &b.1.value)
        }
    }

    pub fn changed_count(&self) -> usize {
        self.fields.iter().filter(|x| x.1.changed()).count()
    }

    pub fn can_save(&self) -> bool {
        !self.files.is_empty()
            && self.changed_count() > 0
            && Field::BULK.iter().all(|f| self.error(*f).is_none())
    }

    pub fn edits(&self) -> TagEdits {
        let mut e = TagEdits::default();
        for (f, b) in &self.fields {
            if !b.changed() {
                continue;
            }
            f.set(
                &mut e,
                Some(if b.removed {
                    String::new()
                } else {
                    b.value.trim().to_string()
                }),
            );
        }
        e
    }
}

/// How one save ended, for the window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Saved {
    Done,
    Nothing,
    Failed(String),
}

/// Reads a file's tags; a Matroska or WebM file's come refused (shown, never saved).
pub fn read(path: &Path) -> Result<TagSnapshot, String> {
    let src = lj_tags::FileSource::open(path).map_err(|_| s::tag_unreadable().to_string())?;
    match lj_tags::read_tags_to_show(&src) {
        Ok(Some(t)) => Ok(t),
        Ok(None) => Err(s::tag_unsupported().to_string()),
        Err(_) => Err(s::tag_unreadable().to_string()),
    }
}

/// Saves `edits` into the file at `path` through lj-tags' durable writer: the write is
/// journalled in `recovery` (the app's own folder), verified (tags read back, audio CRC), and
/// a failed one leaves the file as it was.
pub fn save(recovery: &Path, path: &Path, key: &str, edits: &TagEdits) -> Saved {
    if !edits.numbers_are_valid() {
        return Saved::Failed(s::tag_bad_number().to_string());
    }
    if !edits.year_is_valid() {
        return Saved::Failed(s::tag_bad_year().to_string());
    }
    if std::fs::create_dir_all(recovery).is_err() {
        return Saved::Failed(s::tag_failed().to_string());
    }
    let dir = FileRecoveryDirectory::new(recovery);
    let file = match std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .and_then(FileTargetFile::new)
    {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Saved::Failed(s::tag_missing().to_string())
        }
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            return Saved::Failed(s::tag_read_only().to_string())
        }
        Err(_) => return Saved::Failed(s::tag_unreadable().to_string()),
    };
    let mut n = 0u64;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let writer = DurableWriter::new(
        &dir,
        move || {
            n += 1;
            format!("{stamp:x}-{n}")
        },
        None,
    );
    let path_text = path.to_string_lossy();
    match writer.write(key, &file, edits, None, Some(&path_text)) {
        WriteResult::Saved { .. } => Saved::Done,
        WriteResult::NoChange => Saved::Nothing,
        WriteResult::Refused(r) => Saved::Failed(refusal_words(r).to_string()),
        WriteResult::NotEnoughSpace => Saved::Failed(s::tag_no_space().to_string()),
        WriteResult::Failed { .. } => Saved::Failed(s::tag_failed().to_string()),
        WriteResult::RecoveryPending(_) => Saved::Failed(s::tag_recovery_pending().to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lj_tags::TagFormat;

    fn snap() -> TagSnapshot {
        let mut t = TagSnapshot::new(TagFormat::Flac, "FLAC");
        t.title = Some("Clocks".into());
        t.artist = Some("Coldplay".into());
        t.year = Some("2002".into());
        t.track_number = Some(5);
        t
    }

    #[test]
    fn only_changed_fields_are_edited() {
        let mut f = TagForm::new("/x.flac".into(), "x".into(), &snap());
        assert!(!f.changed() && !f.can_save());
        f.set(Field::Title, " Clocks (Live) ".into());
        f.set(Field::Artist, String::new());
        let e = f.edits();
        assert_eq!(e.title.as_deref(), Some("Clocks (Live)"));
        assert_eq!(e.artist.as_deref(), Some(""), "emptied = removed");
        assert_eq!(e.album, None, "untouched = kept");
        assert!(f.can_save());
    }

    #[test]
    fn bad_numbers_and_years_block_the_save() {
        let mut f = TagForm::new("/x.flac".into(), "x".into(), &snap());
        f.set(Field::Year, "20200".into());
        assert_eq!(f.error(Field::Year), Some(s::tag_bad_year()));
        assert!(!f.can_save());
        f.set(Field::Year, "2020-05-03".into());
        assert!(f.error(Field::Year).is_none());
        f.set(Field::Track, "0".into());
        assert_eq!(f.error(Field::Track), Some(s::tag_bad_number()));
        f.set(Field::Track, "1000".into());
        assert!(f.error(Field::Track).is_some());
        f.set(Field::Track, "12".into());
        assert!(f.can_save());
    }

    #[test]
    fn a_refused_file_cannot_be_saved() {
        let t = TagSnapshot::refused(TagFormat::Mp3, "ID3v2.2", TagRefusal::Id3UnsupportedVersion);
        let mut f = TagForm::new("/x.mp3".into(), "x".into(), &t);
        f.set(Field::Title, "New".into());
        assert_eq!(f.refused, Some(s::tag_damaged()));
        assert!(!f.can_save());
    }

    #[test]
    fn bulk_keeps_different_values_unless_typed() {
        let mut a = snap();
        a.album = Some("A".into());
        let mut b = snap();
        b.artist = Some("Someone else".into());
        b.album = Some("A".into());
        let bad = TagSnapshot::refused(TagFormat::Mp3, "x", TagRefusal::Truncated);
        let mut form = BulkForm::new(vec![
            ("/a".into(), "a".into(), a),
            ("/b".into(), "b".into(), b),
            ("/c".into(), "c".into(), bad),
        ]);
        assert_eq!(form.files.len(), 2);
        assert_eq!(form.refused, 1);
        let artist = form.fields.iter().find(|x| x.0 == Field::Artist).unwrap();
        assert_eq!(artist.1.common, None);
        assert_eq!(form.changed_count(), 0);
        form.field_mut(Field::Genre).unwrap().removed = true;
        assert_eq!(
            form.changed_count(),
            0,
            "removing what no file has changes nothing"
        );
        form.field_mut(Field::Album).unwrap().value = "B".into();
        form.field_mut(Field::Year).unwrap().removed = true;
        let e = form.edits();
        assert_eq!(e.album.as_deref(), Some("B"));
        assert_eq!(e.year.as_deref(), Some(""));
        assert_eq!(e.artist, None);
        assert_eq!(form.changed_count(), 2);
        form.field_mut(Field::DiscTotal).unwrap().value = "x".into();
        assert!(!form.can_save());
    }
}
