// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The Edit tags forms as plain data: one file (every field) and several files (the fields they
//! share, BulkTagEditorSheet.kt). What changed, what is wrong with a value, and the [`TagEdits`]
//! a save asks lj-tags for. Saving itself goes through lj-tags' durable writer (`save`).

use std::cell::Cell;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use iced::advanced::widget::{operation, Id, Operation};
use iced::widget::text_editor::{Action, Content, Edit};
use iced::{Rectangle, Vector};
use lj_core::tag_saves::{Revision, TagSaves};
use lj_tags::tag_io::RandomAccessSource;
use lj_tags::tag_model::{CoverEdit, TagEdits, TagNumbers};
use lj_tags::write::{
    DurableWriter, FileRecoveryDirectory, FileTargetFile, TagRecovery, TargetFile, WriteResult,
};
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

    /// What `e` asks of this field; none when it leaves it as it is.
    fn edited(self, e: &TagEdits) -> Option<&String> {
        match self {
            Field::Title => e.title.as_ref(),
            Field::Artist => e.artist.as_ref(),
            Field::Album => e.album.as_ref(),
            Field::AlbumArtist => e.album_artist.as_ref(),
            Field::Genre => e.genre.as_ref(),
            Field::Year => e.year.as_ref(),
            Field::Track => e.track_number.as_ref(),
            Field::TrackTotal => e.track_total.as_ref(),
            Field::Disc => e.disc_number.as_ref(),
            Field::DiscTotal => e.disc_total.as_ref(),
            Field::Lyrics => e.lyrics.as_ref(),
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

/// A picture picked for the cover, made ready by the phone's rules (`coverpick::TAG_RULE`),
/// with its preview for the form.
#[derive(Clone)]
pub struct PickedCover {
    pub bytes: Vec<u8>,
    pub mime: &'static str,
    pub preview: Option<iced::widget::image::Handle>,
}

impl std::fmt::Debug for PickedCover {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "PickedCover({}, {} bytes)", self.mime, self.bytes.len())
    }
}

/// What a save does with the cover (TagEditorForm.kt `CoverChoice`).
#[derive(Clone, Debug, Default)]
pub enum CoverChoice {
    #[default]
    Keep,
    Remove,
    Replace(Arc<PickedCover>),
}

impl CoverChoice {
    pub fn is_keep(&self) -> bool {
        matches!(self, CoverChoice::Keep)
    }

    pub fn edit(&self) -> CoverEdit {
        match self {
            CoverChoice::Keep => CoverEdit::Keep,
            CoverChoice::Remove => CoverEdit::Remove,
            CoverChoice::Replace(c) => CoverEdit::Replace {
                bytes: c.bytes.clone(),
                mime: c.mime.to_string(),
            },
        }
    }
}

/// The form's cover row (TagEditorFields.kt `CoverEditRow`).
#[derive(Clone, Debug, Default)]
pub struct CoverField {
    pub choice: CoverChoice,
    /// A picked picture is being read; the row's buttons and Save wait.
    pub picking: bool,
    /// A file holds a cover, so "Remove" is offered.
    pub can_remove: bool,
    /// The file's other pictures, kept by every edit.
    pub others: i32,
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
        TagRefusal::UnsupportedImage => s::tag_bad_image(),
        _ => s::tag_damaged(),
    }
}

/// The lyrics' box: several lines, as the window's text editor holds them.
#[derive(Clone, Debug)]
pub struct LyricsBox {
    pub content: Content,
    /// What the box said when it was filled: while it still says so, nothing was changed, however
    /// the file breaks its lines.
    filled: String,
}

impl LyricsBox {
    fn new(lyrics: &str) -> LyricsBox {
        let content = Content::with_text(lyrics);
        LyricsBox {
            filled: content.text(),
            content,
        }
    }

    /// Types, pastes or moves in the box. Pasted lines break as the ones already there do.
    fn perform(&mut self, action: Action) {
        let action = match action {
            Action::Edit(Edit::Paste(text)) => {
                let mut text = text.replace("\r\n", "\n").replace('\r', "\n");
                if self.filled.contains("\r\n") {
                    text = text.replace('\n', "\r\n");
                }
                Action::Edit(Edit::Paste(Arc::new(text)))
            }
            other => other,
        };
        self.content.perform(action);
    }
}

/// One file's form.
#[derive(Clone, Debug)]
pub struct TagForm {
    pub path: PathBuf,
    pub id: String,
    pub original: [String; 11],
    pub value: [String; 11],
    pub lyrics: LyricsBox,
    /// Why the file cannot be edited, when it cannot.
    pub refused: Option<&'static str>,
    pub cover: CoverField,
    /// The tags the form was filled from: a save checks the file still shows them (`save`).
    pub seen: TagSnapshot,
}

impl TagForm {
    pub fn new(path: PathBuf, id: String, snap: &TagSnapshot) -> TagForm {
        let original = Field::ALL.map(|f| f.of(snap));
        TagForm {
            path,
            id,
            lyrics: LyricsBox::new(&original[Field::Lyrics.index()]),
            value: original.clone(),
            original,
            refused: snap.refusal.map(refusal_words),
            cover: CoverField {
                can_remove: snap.cover.is_some(),
                others: snap.other_pictures.max(0),
                ..CoverField::default()
            },
            seen: snap.clone(),
        }
    }

    pub fn get(&self, f: Field) -> &str {
        &self.value[f.index()]
    }

    pub fn set(&mut self, f: Field, v: String) {
        self.value[f.index()] = v;
    }

    pub fn edit_lyrics(&mut self, action: Action) {
        let typed = action.is_edit();
        self.lyrics.perform(action);
        if typed {
            let now = self.lyrics.content.text();
            let i = Field::Lyrics.index();
            self.value[i] = if now == self.lyrics.filled {
                self.original[i].clone()
            } else {
                now
            };
        }
    }

    /// What is wrong with a typed value. The file's own stays as it is, so it is never a problem
    /// (a date with the time of day, as the iTunes Store writes it).
    pub fn error(&self, f: Field) -> Option<&'static str> {
        if self.value[f.index()] == self.original[f.index()] {
            return None;
        }
        problem(f, self.get(f))
    }

    pub fn changed(&self) -> bool {
        !self.cover.choice.is_keep()
            || Field::ALL
                .iter()
                .any(|f| self.value[f.index()] != self.original[f.index()])
    }

    pub fn can_save(&self) -> bool {
        self.refused.is_none()
            && !self.cover.picking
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
        e.cover = self.cover.choice.edit();
        e
    }
}

/// One field of the several-files form.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BulkField {
    /// What every file holds, but for the spaces around it; none when they differ.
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
        // An empty box keeps what the files hold (BulkTagForm.kt `edit`): one emptied by hand
        // must not take the field out of every file, only "Remove from every file" does.
        let typed = self.value.trim();
        !typed.is_empty() && self.common.as_deref().map(str::trim) != Some(typed)
    }
}

/// How a save of several files ended (BulkTagForm.kt `BulkResult`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BulkResult {
    /// The files that hold the edit now; one that already did counts.
    pub saved: usize,
    pub total: usize,
    /// The other files (id, why).
    pub not_changed: Vec<(String, String)>,
}

#[derive(Clone, Debug)]
pub struct BulkForm {
    pub files: Vec<(PathBuf, String)>,
    pub fields: Vec<(Field, BulkField)>,
    /// Files whose tags cannot be read or edited (id, why); left out of the save.
    pub left_out: Vec<(String, String)>,
    /// How many files the save under way has gone through.
    pub done: usize,
    /// Asks the save under way to stop before its next file.
    pub stop: Arc<AtomicBool>,
    /// The save ended without some of the files: what the editor shows from then on.
    pub result: Option<BulkResult>,
    pub cover: CoverField,
    /// The tags each of `files` was filled from, in the same order (`save`).
    pub seen: Vec<TagSnapshot>,
    /// The files that carry a year agree on it ("1999" and "1999-05-01" do; one without a year
    /// abstains). Only then does a new year move the original release dates too: a year put over
    /// files of different years is the compilation's, and each file's original date is its own.
    pub years_agree: bool,
}

/// The four digits a year or a date starts with.
fn leading_year(value: &str) -> Option<&str> {
    let year = value.trim_start().get(..4)?;
    year.bytes().all(|b| b.is_ascii_digit()).then_some(year)
}

impl BulkForm {
    pub fn new(files: Vec<(PathBuf, String, TagSnapshot)>) -> BulkForm {
        let left_out = (files.iter().filter(|f| !f.2.editable()))
            .map(|f| {
                let why = f.2.refusal.map_or(s::tag_failed(), refusal_words);
                (f.1.clone(), why.to_string())
            })
            .collect();
        let ok: Vec<&(PathBuf, String, TagSnapshot)> =
            files.iter().filter(|f| f.2.editable()).collect();
        let fields = Field::BULK
            .iter()
            .map(|&f| {
                let mut vals = ok.iter().map(|x| f.of(&x.2).trim().to_string());
                let first = vals.next().unwrap_or_default();
                let same = vals.all(|v| v == first);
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
        let mut years = ok
            .iter()
            .filter_map(|x| x.2.year.as_deref().and_then(leading_year));
        let first_year = years.next();
        let years_agree = years.all(|y| Some(y) == first_year);
        BulkForm {
            years_agree,
            files: ok.iter().map(|x| (x.0.clone(), x.1.clone())).collect(),
            seen: ok.iter().map(|x| x.2.clone()).collect(),
            fields,
            left_out,
            done: 0,
            stop: Arc::default(),
            result: None,
            cover: CoverField {
                can_remove: ok.iter().any(|x| x.2.cover.is_some()),
                ..CoverField::default()
            },
        }
    }

    /// The files' results in their order; a file past the last one was not come to (Stop).
    pub fn result_of(&self, results: &[Saved]) -> BulkResult {
        let mut out = BulkResult {
            total: self.files.len(),
            ..BulkResult::default()
        };
        for (i, (_, id)) in self.files.iter().enumerate() {
            match results.get(i) {
                Some(Saved::Done | Saved::Nothing) => out.saved += 1,
                Some(Saved::Failed(why)) => out.not_changed.push((id.clone(), why.clone())),
                None => (out.not_changed).push((id.clone(), s::tag_stopped().to_string())),
            }
        }
        out
    }

    pub fn field_mut(&mut self, f: Field) -> Option<&mut BulkField> {
        self.fields.iter_mut().find(|x| x.0 == f).map(|x| &mut x.1)
    }

    pub fn error(&self, f: Field) -> Option<&'static str> {
        let b = self.fields.iter().find(|x| x.0 == f)?;
        if b.1.removed || !b.1.changed() {
            None
        } else {
            problem(f, &b.1.value)
        }
    }

    /// How many fields a save writes, the cover included (BulkTagForm.kt `changedFieldCount`).
    pub fn changed_count(&self) -> usize {
        self.fields.iter().filter(|x| x.1.changed()).count()
            + usize::from(!self.cover.choice.is_keep())
    }

    /// The fields in the order the entry point suggests: an album leads with the album, any
    /// other choice of tracks with the artist (BulkTagEditorSheet.kt `BulkFields`).
    pub fn ordered(&self, album: bool) -> Vec<&(Field, BulkField)> {
        let lead: &[Field] = if album {
            &[
                Field::Album,
                Field::AlbumArtist,
                Field::Artist,
                Field::Genre,
            ]
        } else {
            &[
                Field::Artist,
                Field::Album,
                Field::AlbumArtist,
                Field::Genre,
            ]
        };
        let mut out: Vec<&(Field, BulkField)> = lead
            .iter()
            .filter_map(|f| self.fields.iter().find(|x| x.0 == *f))
            .collect();
        out.extend(self.fields.iter().filter(|x| !lead.contains(&x.0)));
        out
    }

    pub fn can_save(&self) -> bool {
        !self.files.is_empty()
            && !self.cover.picking
            && self.changed_count() > 0
            && Field::BULK.iter().all(|f| self.error(*f).is_none())
    }

    pub fn edits(&self) -> TagEdits {
        let mut e = TagEdits {
            original_follows_year: self.years_agree,
            ..TagEdits::default()
        };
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
        e.cover = self.cover.choice.edit();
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

/// A file's name, as [`last_words`] says it.
pub fn name_of(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// What the next start says of a save (`results`, in the order of its files `names`) that ended
/// after the window had gone; nothing when every file has its edit.
pub fn last_words(results: &[Saved], names: &[String]) -> Option<String> {
    let failed: Vec<(&String, &String)> = names
        .iter()
        .zip(results)
        .filter_map(|(name, r)| match r {
            Saved::Failed(why) => Some((name, why)),
            _ => None,
        })
        .collect();
    let not_saved = failed.len() + names.len().saturating_sub(results.len());
    if not_saved == 0 {
        return None;
    }
    let mut lines = Vec::new();
    if names.len() > 1 {
        lines.push(s::bulk_result(names.len() - not_saved, names.len()));
    }
    // One reason stands for the rest: the note is a few lines, not the editor's list.
    if let Some((name, why)) = failed.first() {
        lines.push(s::bulk_file_reason(name, why));
    }
    Some(lines.join("\n"))
}

/// Whether `e` says that the file cannot be written where it is: no right to, or its volume takes
/// no writes at all.
pub fn is_read_only(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem
    )
}

/// Why a file could not be opened for a save.
fn not_opened(e: &io::Error) -> &'static str {
    if e.kind() == io::ErrorKind::NotFound {
        s::tag_missing()
    } else if is_read_only(e) {
        s::tag_read_only()
    } else if lj_platform::in_use::is(e) {
        s::file_in_use()
    } else {
        s::tag_unreadable()
    }
}

/// A file that remembers whether the system refused any use of it because another program has
/// it: what reads and writes tags puts such an error into words, or takes it for the file's end.
/// Opened for a save, it also notes the save's beginning ([`Begin`]).
struct Watched<'a, F> {
    file: F,
    in_use: Cell<bool>,
    begin: Option<Begin<'a>>,
}

/// The beginning of a save, noted just before its first byte is written.
struct Begin<'a> {
    saves: TagSaves,
    key: &'a str,
    path: &'a Path,
    /// The file before anything of it was read for the save.
    before: Option<Revision>,
    written: Cell<bool>,
    /// What the file was when the first byte was written: `before`, or nothing when another
    /// program changed it meanwhile, and the save then holds a sound nobody knows.
    old: Cell<Option<Revision>>,
}

impl Begin<'_> {
    fn at_write(&self) {
        if self.written.replace(true) {
            return;
        }
        if let Some(before) = self.before.filter(|b| Revision::of(self.path) == Some(*b)) {
            self.old.set(Some(before));
            self.saves.begin(self.key, before);
        }
    }
}

impl<'a, F> Watched<'a, F> {
    fn new(file: F, begin: Option<Begin<'a>>) -> Self {
        Self {
            file,
            in_use: Cell::new(false),
            begin,
        }
    }

    fn at_write(&self) {
        if let Some(begin) = &self.begin {
            begin.at_write();
        }
    }

    fn see<T>(&self, done: io::Result<T>) -> io::Result<T> {
        if done.as_ref().is_err_and(lj_platform::in_use::is) {
            self.in_use.set(true);
        }
        done
    }
}

impl<F: RandomAccessSource> RandomAccessSource for Watched<'_, F> {
    fn len(&self) -> u64 {
        self.file.len()
    }
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        self.see(self.file.read_at(offset, buf))
    }
}

impl<F: TargetFile> TargetFile for Watched<'_, F> {
    fn write_at(&self, offset: u64, bytes: &[u8]) -> io::Result<()> {
        self.at_write();
        self.see(self.file.write_at(offset, bytes))
    }
    fn set_len(&self, length: u64) -> io::Result<()> {
        self.at_write();
        self.see(self.file.set_len(length))
    }
    fn force(&self) -> io::Result<()> {
        self.see(self.file.force())
    }
}

/// Reads a file's tags; those of a Matroska, WebM, WAV or AIFF file come refused
/// (shown, never saved).
pub fn read(path: &Path) -> Result<TagSnapshot, String> {
    let src = lj_tags::FileSource::open(path).map_err(|e| {
        if lj_platform::in_use::is(&e) {
            s::file_in_use().to_string()
        } else {
            s::tag_unreadable().to_string()
        }
    })?;
    let src = Watched::new(src, None);
    match lj_tags::read_tags_to_show(&src) {
        Ok(Some(t)) => Ok(t),
        _ if src.in_use.get() => Err(s::file_in_use().to_string()),
        Ok(None) => Err(s::tag_unsupported().to_string()),
        Err(_) => Err(s::tag_unreadable().to_string()),
    }
}

/// Whether the file still shows what the form was filled from (`seen`) in everything `edits`
/// leaves as it is: every field it does not set and, when it keeps the cover, the pictures. A
/// file that cannot be read is left to the writer to answer for.
fn still_shows(file: &dyn RandomAccessSource, edits: &TagEdits, seen: &TagSnapshot) -> bool {
    let Ok(Some(now)) = lj_tags::read_tags_to_show(file) else {
        return true;
    };
    Field::ALL
        .iter()
        .all(|f| f.edited(edits).is_some() || f.of(&now) == f.of(seen))
        && (edits.cover != CoverEdit::Keep
            || (now.cover == seen.cover && now.other_pictures == seen.other_pictures))
}

/// Saves `edits` into the file at `path` through lj-tags' durable writer: the write is
/// journalled in `recovery` (the app's own folder), verified (tags read back, audio CRC), and
/// a failed one leaves the file as it was. `seen`: the tags the form was filled from.
///
/// What ends in the file is what the form showed plus what was changed in it, or nothing is
/// saved. An earlier save of the file that was interrupted is first closed the way the file
/// already is (`interrupted::settle_key`): a whole file keeps what it holds, the edit or the
/// original, and only a file that is neither is finished or undone. Then, and on every save, the
/// file must still show `seen` in each field the save leaves alone; one that does not (an
/// interrupted save was finished into it, or another program changed it) is not saved into, and
/// the form is to be opened again.
///
/// `moved` is told of the file once its bytes may lie elsewhere in it than before (it was
/// written anew, not only patched), however the save ended: a decoder that has it open must open
/// it again.
pub fn save_and_tell(
    recovery: &Path,
    path: &Path,
    key: &str,
    edits: &TagEdits,
    seen: &TagSnapshot,
    moved: &dyn Fn(&Path),
) -> Saved {
    if !edits.numbers_are_valid() {
        return Saved::Failed(s::tag_bad_number().to_string());
    }
    if !edits.year_is_valid() {
        return Saved::Failed(s::tag_bad_year().to_string());
    }
    if std::fs::create_dir_all(recovery).is_err() {
        return Saved::Failed(s::tag_failed().to_string());
    }
    // Saves, recoveries and the journal's sweep never overlap (`TagWriteStoreLock`).
    let _lock = super::interrupted::store();
    let dir = FileRecoveryDirectory::new(recovery);
    let open = || {
        std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
            .and_then(FileTargetFile::new)
            .map_err(|e| Saved::Failed(not_opened(&e).to_string()))
    };
    // An earlier save of this file was interrupted: it is closed first, then this one is saved on
    // a fresh handle (TagWriteCoordinator.kt `attempt`). A store that cannot be listed is left to
    // the writer, which fails the save.
    let waiting = TagRecovery::new(&dir, None)
        .pending()
        .is_ok_and(|all| all.iter().any(|r| r.target == key));
    let mut finished_forward = false;
    if waiting {
        use super::interrupted::{settle_key, Finished};
        let settled = settle_key(recovery, key, path);
        moved(path);
        match settled {
            Finished::Waiting => return Saved::Failed(s::tag_recovery_pending().to_string()),
            Finished::Recovered => finished_forward = true,
            _ => {}
        }
    }
    match open() {
        Ok(file) => {
            let (saved, anew) = write_into(file, &dir, path, key, edits, seen, finished_forward);
            if anew {
                moved(path);
            }
            saved
        }
        Err(saved) => saved,
    }
}

/// A field's name stands this high over it, and what may stand under it is as high.
const FIELD_ROOM: f32 = 26.0;

/// Finds how far down the list `list` is to be for the field with the keyboard to be seen, its
/// name too; nothing when it is.
pub fn focused_in(list: Id) -> impl Operation<f32> {
    FocusedIn {
        list,
        inside: None,
        to: None,
    }
}

struct FocusedIn {
    list: Id,
    /// The list's height, its content's top and its offset, while the traversal is inside it.
    inside: Option<(f32, f32, f32)>,
    to: Option<f32>,
}

impl Operation<f32> for FocusedIn {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<f32>)) {
        operate(self);
    }

    fn scrollable(
        &mut self,
        id: Option<&Id>,
        bounds: Rectangle,
        content: Rectangle,
        by: Vector,
        _state: &mut dyn operation::Scrollable,
    ) {
        self.inside = (id == Some(&self.list)).then_some((bounds.height, content.y, by.y));
    }

    fn focusable(
        &mut self,
        _id: Option<&Id>,
        bounds: Rectangle,
        state: &mut dyn operation::Focusable,
    ) {
        let Some((height, top, now)) = self.inside.filter(|_| state.is_focused()) else {
            return;
        };
        let from = (bounds.y - top - FIELD_ROOM).max(0.0);
        let to = bounds.y - top + bounds.height + FIELD_ROOM;
        if from < now || to - from > height {
            self.to = Some(from);
        } else if to > now + height {
            self.to = Some(to - height);
        }
    }

    fn finish(&self) -> operation::Outcome<f32> {
        self.to
            .map_or(operation::Outcome::None, operation::Outcome::Some)
    }
}

/// [`save_and_tell`] with nobody to tell.
#[cfg(test)]
pub fn save(
    recovery: &Path,
    path: &Path,
    key: &str,
    edits: &TagEdits,
    seen: &TagSnapshot,
) -> Saved {
    save_and_tell(recovery, path, key, edits, seen, &|_| {})
}

/// The last part of [`save_and_tell`], on the open file, and whether the file was written anew.
/// `finished_forward`: an earlier save of it was just closed as done.
///
/// The save is noted beside `dir` ([`lj_core::tag_saves`]): the file's size and time change with
/// it, the song's analysis and loudness do not.
fn write_into(
    file: impl TargetFile,
    dir: &FileRecoveryDirectory,
    path: &Path,
    key: &str,
    edits: &TagEdits,
    seen: &TagSnapshot,
    finished_forward: bool,
) -> (Saved, bool) {
    let saves = super::interrupted::tag_saves(dir.root());
    let begin = Begin {
        saves: saves.clone(),
        key,
        path,
        before: Revision::of(path),
        written: Cell::new(false),
        old: Cell::new(None),
    };
    let file = Watched::new(file, Some(begin));
    if !still_shows(&file, edits, seen) {
        return (Saved::Failed(s::tag_changed_since().to_string()), false);
    }
    let mut n = 0u64;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let writer = DurableWriter::new(
        dir,
        move || {
            n += 1;
            format!("{stamp:x}-{n}")
        },
        None,
    );
    let path_text = path.to_string_lossy();
    let written = writer.write(key, &file, edits, None, Some(&path_text));
    let anew = matches!(
        written,
        WriteResult::Saved {
            rewritten: true,
            ..
        } | WriteResult::Failed { touched: true, .. }
            | WriteResult::RecoveryPending(_)
    );
    let pending = matches!(written, WriteResult::RecoveryPending(_));
    let saved = match written {
        WriteResult::Saved { .. } => Saved::Done,
        // The earlier save, closed as done, already holds this edit.
        WriteResult::NoChange if finished_forward => Saved::Done,
        WriteResult::NoChange => Saved::Nothing,
        // The file is as it was: another program would not let it be read or written.
        WriteResult::Refused(_) | WriteResult::Failed { .. } if file.in_use.get() => {
            Saved::Failed(s::file_in_use().to_string())
        }
        WriteResult::Refused(r) => Saved::Failed(refusal_words(r).to_string()),
        WriteResult::NotEnoughSpace => Saved::Failed(s::tag_no_space().to_string()),
        WriteResult::Failed { .. } => Saved::Failed(s::tag_failed().to_string()),
        WriteResult::RecoveryPending(_) => Saved::Failed(s::tag_recovery_pending().to_string()),
    };
    let old = file.begin.as_ref().and_then(|b| b.old.get());
    // Windows tells the time of the last write only once the file is closed.
    drop(file);
    // Written to and not left to be finished: it is the verified edit, or its original put back.
    if let Some(old) = old.filter(|_| !pending) {
        if let Some(new) = Revision::of(path) {
            saves.saved(key, old, new);
        }
    }
    (saved, anew)
}

#[cfg(test)]
#[path = "tagform_tests.rs"]
mod fault_tests;

#[cfg(test)]
#[path = "tag_saves_tests.rs"]
mod noted_tests;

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

    /// A volume that takes no writes (a locked card, a disc): the refusal says that, for a save
    /// and for "Finish now".
    #[test]
    fn a_volume_that_takes_no_writes_is_told_as_read_only() {
        // EROFS; ERROR_WRITE_PROTECT.
        let refused = io::Error::from_raw_os_error(if cfg!(windows) { 19 } else { 30 });
        assert_eq!(not_opened(&refused), s::tag_read_only());
        assert!(is_read_only(&refused));
        assert_eq!(
            not_opened(&io::ErrorKind::PermissionDenied.into()),
            s::tag_read_only()
        );
        assert_eq!(
            not_opened(&io::ErrorKind::NotFound.into()),
            s::tag_missing()
        );
        assert_eq!(not_opened(&io::Error::other("x")), s::tag_unreadable());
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

    /// The iTunes Store's date, untouched, keeps nothing else from being saved.
    #[test]
    fn a_date_the_form_would_not_take_stays_as_the_file_has_it() {
        let mut t = snap();
        t.year = Some("2010-06-08T07:00:00Z".into());
        let mut f = TagForm::new("/x.m4a".into(), "x".into(), &t);
        f.set(Field::Title, "New".into());
        assert_eq!(f.error(Field::Year), None);
        assert!(f.can_save());
        assert_eq!(f.edits().year, None);
        f.set(Field::Year, "20200".into());
        assert!(!f.can_save());

        let of = |n: &str| (n.into(), n.into(), t.clone());
        let mut form = BulkForm::new(vec![of("/a"), of("/b")]);
        form.field_mut(Field::Album).unwrap().value = "New".into();
        assert_eq!(form.error(Field::Year), None);
        assert!(form.can_save());
        assert_eq!(form.edits().year, None);
        form.field_mut(Field::Year).unwrap().value = "20200".into();
        assert!(!form.can_save());
    }

    #[test]
    fn a_refused_file_cannot_be_saved() {
        let t = TagSnapshot::refused(TagFormat::Mp3, "ID3v2.2", TagRefusal::Id3UnsupportedVersion);
        let mut f = TagForm::new("/x.mp3".into(), "x".into(), &t);
        f.set(Field::Title, "New".into());
        assert_eq!(f.refused, Some(s::tag_damaged()));
        assert!(!f.can_save());
    }

    fn picked() -> CoverChoice {
        CoverChoice::Replace(Arc::new(PickedCover {
            bytes: vec![1, 2, 3],
            mime: "image/png",
            preview: None,
        }))
    }

    #[test]
    fn the_cover_is_an_edit_of_its_own() {
        let mut t = snap();
        t.cover = Some(lj_tags::tag_model::CoverInfo::of(&[9], "image/jpeg"));
        t.other_pictures = 2;
        let mut f = TagForm::new("/x.flac".into(), "x".into(), &t);
        assert!(f.cover.can_remove && f.cover.others == 2);
        assert_eq!(f.edits().cover, CoverEdit::Keep);
        f.cover.choice = CoverChoice::Remove;
        assert!(f.changed() && f.can_save());
        assert_eq!(f.edits().cover, CoverEdit::Remove);
        assert_eq!(f.edits().title, None, "the fields stay as they are");
        f.cover.choice = picked();
        assert_eq!(
            f.edits().cover,
            CoverEdit::Replace {
                bytes: vec![1, 2, 3],
                mime: "image/png".into()
            }
        );
        // While a picked picture is read, Save waits.
        f.cover.picking = true;
        assert!(!f.can_save());
        let bare = TagForm::new("/y.flac".into(), "y".into(), &snap());
        assert!(!bare.cover.can_remove);
        assert_eq!(
            refusal_words(TagRefusal::UnsupportedImage),
            s::tag_bad_image()
        );
    }

    #[test]
    fn the_bulk_cover_counts_as_a_field_and_the_album_leads_an_album() {
        let mut a = snap();
        a.cover = Some(lj_tags::tag_model::CoverInfo::of(&[9], "image/jpeg"));
        let mut form = BulkForm::new(vec![
            ("/a".into(), "a".into(), a),
            ("/b".into(), "b".into(), snap()),
        ]);
        assert!(form.cover.can_remove);
        assert_eq!(form.changed_count(), 0);
        form.cover.choice = picked();
        assert_eq!(form.changed_count(), 1);
        assert!(form.can_save());
        assert!(matches!(form.edits().cover, CoverEdit::Replace { .. }));
        let order = |album| -> Vec<Field> { form.ordered(album).iter().map(|x| x.0).collect() };
        assert_eq!(
            order(true),
            [
                Field::Album,
                Field::AlbumArtist,
                Field::Artist,
                Field::Genre,
                Field::Year,
                Field::TrackTotal,
                Field::Disc,
                Field::DiscTotal
            ]
        );
        assert_eq!(
            order(false)[..3],
            [Field::Artist, Field::Album, Field::AlbumArtist]
        );
        assert_eq!(order(false).len(), Field::BULK.len());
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
        assert_eq!(
            form.left_out,
            [("c".to_string(), s::tag_damaged().to_string())]
        );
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

    #[test]
    fn bulk_values_that_differ_in_the_spaces_around_them_are_one() {
        let of = |n: &str, artist: &str| {
            let mut t = snap();
            t.artist = Some(artist.into());
            (n.into(), n.into(), t)
        };
        let mut form = BulkForm::new(vec![of("/a", "Coldplay "), of("/b", " Coldplay")]);
        let artist = form.field_mut(Field::Artist).unwrap();
        assert_eq!(artist.common.as_deref(), Some("Coldplay"));
        assert_eq!(artist.value, "Coldplay");
        assert_eq!(form.changed_count(), 0);
    }

    #[test]
    fn a_bulk_box_emptied_by_hand_keeps_the_field_in_every_file() {
        let of = |n: &str| (n.into(), n.into(), snap());
        let mut form = BulkForm::new(vec![of("/a"), of("/b")]);
        let shared = form.field_mut(Field::Artist).unwrap();
        assert!(shared.common.as_deref().is_some_and(|v| !v.is_empty()));
        for empty in ["", "  "] {
            shared.value = empty.into();
            assert!(!shared.changed());
        }
        assert_eq!(form.edits().artist, None);
        assert!(!form.can_save());
        form.field_mut(Field::Artist).unwrap().removed = true;
        assert_eq!(form.edits().artist.as_deref(), Some(""));
        assert!(form.can_save());
    }

    #[test]
    fn a_bulk_year_moves_original_dates_only_when_the_files_agree_on_the_year() {
        let follows = |years: &[Option<&str>]| {
            let files = years.iter().map(|y| {
                let mut t = snap();
                t.year = y.map(str::to_string);
                ("/a".into(), "a".into(), t)
            });
            let mut form = BulkForm::new(files.collect());
            form.field_mut(Field::Year).unwrap().value = "2020".into();
            let e = form.edits();
            assert_eq!(e.year.as_deref(), Some("2020"));
            e.original_follows_year
        };
        assert!(follows(&[Some("1999"), Some("1999-05-01"), None]));
        assert!(follows(&[None, None]));
        assert!(!follows(&[Some("1999"), Some("2001")]));
        assert!(!follows(&[Some("1999"), None, Some("2001-01-01")]));
    }
}
