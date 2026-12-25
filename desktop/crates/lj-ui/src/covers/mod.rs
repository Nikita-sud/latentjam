// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Cover pictures, away from the window's thread. A request names a file and a size in device
//! pixels; a few low-priority workers read the embedded picture (lj-tags), decode it (JPEG or
//! PNG here; WebP, GIF, BMP and HEIC through `lj_platform::pictures`), scale it, round its
//! corners in the pixels (tiny-skia does not clip images to a radius) and keep the result on disk, keyed by the file's path, size and modification time, so a
//! changed file gets new thumbnails and an unchanged one never decodes again. The window keeps a
//! bounded set of ready images in memory.
//!
//! A track that holds no picture shows the one its folder keeps (`cover.jpg`:
//! `lj_core::library::folder_picture`). That one is kept on disk under the picture's own key,
//! once for the whole album, and sent under the track's. What was found beside the tracks is
//! remembered and looked at again when the library was read anew ([`Covers::look_again`]), and so
//! is a file that could not be read (its drive asleep or away).

pub mod sampler;

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, SystemTime};

use iced::futures::channel::mpsc::{self, UnboundedReceiver, UnboundedSender};
use image::ImageDecoder as _;

/// What identifies a file's picture: its path, size and modification time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FileKey(pub u64);

/// FNV-1a, 64 bit: stable across runs and builds (std's hasher is not), so it can name files.
fn fnv(bytes: &[u8], mut h: u64) -> u64 {
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01B3);
    }
    h
}

impl FileKey {
    pub fn of(path: &Path, size: u64, mtime_ms: i64) -> FileKey {
        let mut h = fnv(path.as_os_str().as_encoded_bytes(), 0xCBF2_9CE4_8422_2325);
        h = fnv(&[0], h);
        h = fnv(&size.to_le_bytes(), h);
        h = fnv(&mtime_ms.to_le_bytes(), h);
        FileKey(h)
    }
}

/// A thumbnail: square, `px` device pixels a side, corners rounded at `radius` device pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Thumb {
    pub key: FileKey,
    pub px: u16,
    pub radius: u16,
}

impl Thumb {
    fn file_name(&self) -> String {
        format!("{:016x}-{}-{}.rgba", self.key.0, self.px, self.radius)
    }
}

/// What the workers send back.
#[derive(Clone, Debug)]
pub enum Done {
    /// The picture at that size, RGBA, `px` × `px`.
    Image { thumb: Thumb, rgba: Arc<Vec<u8>> },
    /// The file has no picture (or none that decodes).
    None { key: FileKey },
    /// The accent picked from the picture (`None`: a picture without a usable colour).
    Accent { key: FileKey, seed: Option<[u8; 3]> },
    /// The picture in these tracks' folder came, went or changed, or the files could not be read
    /// before: what is known of them is old.
    Changed { keys: Vec<FileKey> },
}

struct Job {
    thumb: Thumb,
    path: PathBuf,
    /// Also work out the accent.
    accent: bool,
    /// The file is a picture itself (a playlist's cover), not a track holding one.
    plain: bool,
}

struct Shared {
    queue: Mutex<Queue>,
    /// By folder: the picture it keeps, and the tracks that were given that answer.
    beside: Mutex<HashMap<PathBuf, Beside>>,
    wake: Condvar,
}

struct Beside {
    picture: Option<(PathBuf, FileKey)>,
    tracks: HashSet<FileKey>,
}

#[derive(Default)]
struct Queue {
    /// Newest last; workers take from the end (what was asked for last is what is on screen).
    jobs: VecDeque<Job>,
    /// Waiting or being read, and whether what is found will be told.
    queued: HashMap<Thumb, bool>,
    /// Files found to have no picture. The window asks here instead of being told: a message
    /// per file was a frame per file, and nothing on screen changes (the placeholder stays).
    none: HashSet<FileKey>,
    /// Files that could not be read when their picture was asked for: asked for again when the
    /// library was read anew.
    unread: HashSet<FileKey>,
    /// The folders' pictures, and the files not read, are to be looked at again.
    again: bool,
    stop: bool,
}

/// How long the queue stays empty before freed memory is handed back.
const TRIM_AFTER: Duration = Duration::from_secs(2);

/// Jobs past this are dropped from the old end: they scrolled out of view long ago.
const QUEUE_LIMIT: usize = 512;

/// The covers' folder in the cache folder.
pub const DIR: &str = "covers-v2";
/// Its earlier names: v1 had photographed covers as they were stored, not upright.
pub const OLD_DIRS: [&str; 1] = ["covers-v1"];

/// The service. Dropping it stops the workers once their current job is done.
pub struct Covers {
    shared: Arc<Shared>,
}

impl Covers {
    /// Starts the workers; results arrive on the returned receiver.
    pub fn start(cache_dir: &Path) -> (Covers, UnboundedReceiver<Done>) {
        Covers::start_with(cache_dir, KEPT_BYTES, TRIM_WRITTEN)
    }

    /// Keeps the folder to `room` bytes: looked at once a worker has written `every` more.
    fn start_with(cache_dir: &Path, room: u64, every: u64) -> (Covers, UnboundedReceiver<Done>) {
        let dir = cache_dir.join(DIR);
        let _ = fs::create_dir_all(&dir);
        let shared = Arc::new(Shared {
            queue: Mutex::new(Queue::default()),
            beside: Mutex::default(),
            wake: Condvar::new(),
        });
        let (tx, rx) = mpsc::unbounded();
        for i in 0..worker_count() {
            let shared = shared.clone();
            let tx = tx.clone();
            let dir = dir.clone();
            let _ = std::thread::Builder::new()
                .name(format!("lj-covers-{i}"))
                .spawn(move || {
                    crate::prio::lower_this_thread();
                    worker(&shared, &dir, &tx, room, every);
                });
        }
        (Covers { shared }, rx)
    }

    /// Asks for a thumbnail. Repeated requests for one that is waiting move it to the front.
    pub fn request(&self, thumb: Thumb, path: &Path, accent: bool) {
        self.ask(thumb, path, accent, false)
    }

    /// Asks for a thumbnail of a picture file (a playlist's own cover).
    pub fn request_picture(&self, thumb: Thumb, path: &Path) {
        self.ask(thumb, path, false, true)
    }

    fn ask(&self, thumb: Thumb, path: &Path, accent: bool, plain: bool) {
        let mut q = self.shared.queue.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(told) = q.queued.get_mut(&thumb) {
            let was = std::mem::replace(told, *told || accent);
            if let Some(i) = q.jobs.iter().position(|j| j.thumb == thumb) {
                if let Some(mut job) = q.jobs.remove(i) {
                    job.accent |= accent;
                    q.jobs.push_back(job);
                }
                return;
            }
            // Being read: what it finds is told only if that was asked for too.
            if was || !accent {
                return;
            }
        }
        q.queued.insert(thumb, accent);
        q.jobs.push_back(Job {
            thumb,
            path: path.to_path_buf(),
            accent,
            plain,
        });
        while q.jobs.len() > QUEUE_LIMIT {
            if let Some(old) = q.jobs.pop_front() {
                q.queued.remove(&old.thumb);
            }
        }
        drop(q);
        self.shared.wake.notify_one();
    }
}

impl Covers {
    /// The library was read anew: a worker looks whether the pictures the folders keep are still
    /// the ones shown, and tells of those that are not, and of the files that could not be read
    /// ([`Done::Changed`]).
    pub fn look_again(&self) {
        self.shared
            .queue
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .again = true;
        self.shared.wake.notify_one();
    }

    /// Whether the file is known to have no picture.
    pub fn has_no_picture(&self, key: FileKey) -> bool {
        self.shared
            .queue
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .none
            .contains(&key)
    }
}

impl Drop for Covers {
    fn drop(&mut self) {
        self.shared
            .queue
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .stop = true;
        self.shared.wake.notify_all();
    }
}

/// Half the cores, one to three: covers must never compete with the sound or the window.
fn worker_count() -> usize {
    let cores = std::thread::available_parallelism().map_or(2, |n| n.get());
    (cores / 2).clamp(1, 3)
}

fn worker(shared: &Shared, dir: &Path, tx: &UnboundedSender<Done>, room: u64, every: u64) {
    // A picture was decoded since the heap was last trimmed.
    let mut decoded = false;
    // Thumbnails written since the folder was last trimmed, in bytes.
    let mut written = 0;
    loop {
        let job = {
            let mut q = shared.queue.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if q.stop {
                    return;
                }
                if std::mem::take(&mut q.again) {
                    drop(q);
                    let mut keys = changed_beside(shared);
                    q = shared.queue.lock().unwrap_or_else(|e| e.into_inner());
                    keys.extend(q.unread.drain());
                    if !keys.is_empty() {
                        q.none.retain(|k| !keys.contains(k));
                        let keys = keys.into_iter().collect();
                        if tx.unbounded_send(Done::Changed { keys }).is_err() {
                            return;
                        }
                    }
                    continue;
                }
                if let Some(job) = q.jobs.pop_back() {
                    break job;
                }
                if decoded {
                    // Once the burst is over (scrolling stopped): not between two steps of it.
                    let (back, wait) = shared
                        .wake
                        .wait_timeout(q, TRIM_AFTER)
                        .unwrap_or_else(|e| e.into_inner());
                    q = back;
                    if wait.timed_out() && q.jobs.is_empty() && !q.stop {
                        drop(q);
                        crate::prio::give_back_freed_memory();
                        decoded = false;
                        if written >= every {
                            written = 0;
                            trim_to(dir, room, KEPT_UNUSED);
                        }
                        q = shared.queue.lock().unwrap_or_else(|e| e.into_inner());
                    }
                    continue;
                }
                q = shared.wake.wait(q).unwrap_or_else(|e| e.into_inner());
            }
        };
        let thumb = job.thumb;
        let mut made = false;
        let (results, unread) = run_or_beside(&job, shared, dir, &mut made);
        decoded |= made;
        for d in results.iter().filter(|_| made) {
            if let Done::Image { rgba, .. } = d {
                written += rgba.len() as u64;
            }
        }
        // Off the waiting set before the window sees the result: a request made after that (the
        // image was dropped from memory again) must queue a new job, not be taken for this one.
        {
            let mut q = shared.queue.lock().unwrap_or_else(|e| e.into_inner());
            if !q.jobs.iter().any(|j| j.thumb == thumb) {
                q.queued.remove(&thumb);
            }
            if unread {
                q.unread.insert(thumb.key);
            }
            for d in &results {
                if let Done::None { key } = d {
                    q.none.insert(*key);
                }
            }
        }
        for done in results {
            // A file without a picture is news only for the accent (the playing track) and where
            // the next song's is shown instead (both ask with `accent`); a row
            // keeps its placeholder and asks `has_no_picture` on its next frame.
            if matches!(done, Done::None { .. }) && !job.accent {
                continue;
            }
            if tx.unbounded_send(done).is_err() {
                return;
            }
        }
    }
}

/// The per-file facts kept beside the thumbnails: has a picture or not, and its accent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Meta {
    NoPicture,
    Picture(Option<[u8; 3]>),
}

/// The note of a file without a picture. Its number goes up whenever [`lj_tags::read_cover`] finds
/// pictures it did not find before, so files noted by an older version are looked at once more.
const NO_PICTURE: &str = "none 2";

fn meta_path(dir: &Path, key: FileKey) -> PathBuf {
    dir.join(format!("{:016x}.meta", key.0))
}

fn read_meta(dir: &Path, key: FileKey) -> Option<Meta> {
    let mut f = fs::File::open(meta_path(dir, key)).ok()?;
    mark_used(&meta_path(dir, key), &f);
    let mut s = String::new();
    f.read_to_string(&mut s).ok()?;
    let s = s.trim();
    if s == NO_PICTURE {
        return Some(Meta::NoPicture);
    }
    let rest = s.strip_prefix("picture ")?;
    if rest == "-" {
        return Some(Meta::Picture(None));
    }
    let v = u32::from_str_radix(rest, 16).ok()?;
    Some(Meta::Picture(Some([
        (v >> 16) as u8,
        (v >> 8) as u8,
        v as u8,
    ])))
}

fn write_meta(dir: &Path, key: FileKey, meta: Meta) {
    let s = match meta {
        Meta::NoPicture => NO_PICTURE.to_string(),
        Meta::Picture(None) => "picture -".to_string(),
        Meta::Picture(Some([r, g, b])) => format!("picture {r:02x}{g:02x}{b:02x}"),
    };
    let _ = write_atomic(&meta_path(dir, key), s.as_bytes());
}

fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let tmp = path.with_extension("tmp");
    let written = fs::write(&tmp, bytes).and_then(|()| fs::rename(&tmp, path));
    if written.is_err() {
        // On a full disk it would hold the last of the room.
        let _ = fs::remove_file(&tmp);
    }
    written
}

const MAGIC: &[u8; 4] = b"LJC1";

fn read_thumb(path: &Path, px: u16) -> Option<Vec<u8>> {
    let mut f = fs::File::open(path).ok()?;
    mark_used(path, &f);
    let mut head = [0u8; 8];
    f.read_exact(&mut head).ok()?;
    if &head[..4] != MAGIC || u32::from_le_bytes(head[4..8].try_into().ok()?) != px as u32 {
        return None;
    }
    let mut rgba = Vec::with_capacity(px as usize * px as usize * 4);
    f.read_to_end(&mut rgba).ok()?;
    (rgba.len() == px as usize * px as usize * 4).then_some(rgba)
}

/// How much the thumbnails may take on the disk, and how long one stays that nothing asked for.
/// A thumbnail is its raw pixels: 25 KB for a row's cover on a 2x screen, 590 KB for an album's
/// tile, so this holds well over a thousand albums. One that went is made again from its file when
/// it is next shown.
const KEPT_BYTES: u64 = 1 << 30;
const KEPT_UNUSED: Duration = Duration::from_secs(90 * 86_400);

/// How much one worker writes before it trims the folder again in a run that lasts for weeks: a
/// sixteenth of the room, so reading the folder is rare.
const TRIM_WRITTEN: u64 = KEPT_BYTES / 16;

/// How old a thumbnail's date gets before its use is noted: at most one small write a month.
const USE_NOTED_AFTER: Duration = Duration::from_secs(30 * 86_400);

/// Dates a thumbnail or its note used now anew, when its date is old: [`trim`] goes by it.
fn mark_used(path: &Path, open: &fs::File) {
    let now = SystemTime::now();
    let old = (open.metadata().and_then(|m| m.modified()).ok())
        .and_then(|at| now.duration_since(at).ok())
        .is_some_and(|age| age >= USE_NOTED_AFTER);
    if old {
        // Best effort: a cache folder that cannot be written loses its thumbnails sooner.
        let _ = (fs::OpenOptions::new().write(true).open(path)).and_then(|f| f.set_modified(now));
    }
}

/// Removes the thumbnails not used for a long time (their songs are gone or changed, or shown in
/// another size now), and the longest unused of the others while they take too much room. How many
/// went. Reads the folder once: for a start, off the window's thread.
pub fn trim(cache_dir: &Path) -> usize {
    trim_to(&cache_dir.join(DIR), KEPT_BYTES, KEPT_UNUSED)
}

fn trim_to(dir: &Path, bytes: u64, unused: Duration) -> usize {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let now = SystemTime::now();
    // Only names this module makes; a link or a folder is not one of its files.
    let ours = |p: &Path| p.extension().is_some_and(|e| e == "rgba" || e == "meta");
    let mut files: Vec<(Duration, u64, PathBuf)> = entries
        .flatten()
        .filter(|e| ours(Path::new(&e.file_name())))
        .filter_map(|e| {
            let m = e.metadata().ok().filter(|m| m.is_file())?;
            let age = now.duration_since(m.modified().ok()?).unwrap_or_default();
            Some((age, m.len(), e.path()))
        })
        .collect();
    // The last used first.
    files.sort();
    let mut kept = 0;
    let mut removed = 0;
    for (age, len, path) in files {
        kept += len;
        if (age >= unused || kept > bytes) && fs::remove_file(path).is_ok() {
            removed += 1;
        }
    }
    removed
}

fn write_thumb(path: &Path, px: u16, rgba: &[u8]) {
    let mut bytes = Vec::with_capacity(8 + rgba.len());
    bytes.extend_from_slice(MAGIC);
    bytes.extend_from_slice(&(px as u32).to_le_bytes());
    bytes.extend_from_slice(rgba);
    let _ = write_atomic(path, &bytes);
}

/// The picture kept beside the track at `path`, and its key.
fn look_beside(path: &Path) -> Option<(PathBuf, FileKey)> {
    let picture = lj_core::library::folder_picture(path)?;
    let md = fs::metadata(&picture).ok()?;
    let mtime_ms = md
        .modified()
        .ok()
        .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_millis() as i64);
    let key = FileKey::of(&picture, md.len(), mtime_ms);
    Some((picture, key))
}

/// The tracks whose folder no longer answers as it did; the new answers are kept.
fn changed_beside(shared: &Shared) -> HashSet<FileKey> {
    let lock = || shared.beside.lock().unwrap_or_else(|e| e.into_inner());
    let folders: Vec<PathBuf> = lock().keys().cloned().collect();
    let mut keys = HashSet::new();
    for folder in folders {
        // Looked at without the lock: a sleeping drive must not hold the other workers.
        let now = look_beside(&folder.join("track"));
        if let Some(b) = lock().get_mut(&folder) {
            if b.picture != now {
                b.picture = now;
                keys.extend(b.tracks.drain());
            }
        }
    }
    keys
}

/// The job's own picture, else the one its folder keeps, sent as the track's; and whether one of
/// them could not be read.
fn run_or_beside(job: &Job, shared: &Shared, dir: &Path, decoded: &mut bool) -> (Vec<Done>, bool) {
    let track = job.thumb.key;
    let own = run(job, dir, decoded);
    let unread = own.is_err();
    let own = own.unwrap_or_else(|_| vec![Done::None { key: track }]);
    if job.plain || !matches!(own[..], [Done::None { .. }]) {
        return (own, unread);
    }
    let Some(folder) = job.path.parent() else {
        return (own, unread);
    };
    let lock = || shared.beside.lock().unwrap_or_else(|e| e.into_inner());
    let known = lock().get_mut(folder).map(|b| {
        b.tracks.insert(track);
        b.picture.clone()
    });
    let picture = known.unwrap_or_else(|| {
        let picture = look_beside(&job.path);
        let mut all = lock();
        let b = all.entry(folder.to_path_buf()).or_insert(Beside {
            picture,
            tracks: HashSet::new(),
        });
        b.tracks.insert(track);
        b.picture.clone()
    });
    let Some((path, key)) = picture else {
        return (own, unread);
    };
    let beside = Job {
        thumb: Thumb { key, ..job.thumb },
        path,
        accent: job.accent,
        plain: true,
    };
    let Ok(shown) = run(&beside, dir, decoded) else {
        return (own, true);
    };
    let shown = (shown.into_iter())
        .map(|d| match d {
            Done::Image { rgba, .. } => Done::Image {
                thumb: job.thumb,
                rgba,
            },
            Done::Accent { seed, .. } => Done::Accent { key: track, seed },
            _ => Done::None { key: track },
        })
        .collect();
    (shown, unread)
}

/// An error when the file could not be read: whether it has a picture is not known then.
fn run(job: &Job, dir: &Path, decoded: &mut bool) -> io::Result<Vec<Done>> {
    let key = job.thumb.key;
    let meta = read_meta(dir, key);
    if meta == Some(Meta::NoPicture) {
        return Ok(vec![Done::None { key }]);
    }
    let mut out = Vec::new();
    let file = dir.join(job.thumb.file_name());
    if let (Some(Meta::Picture(seed)), Some(rgba)) = (meta, read_thumb(&file, job.thumb.px)) {
        if job.accent {
            out.push(Done::Accent { key, seed });
        }
        out.push(Done::Image {
            thumb: job.thumb,
            rgba: Arc::new(rgba),
        });
        return Ok(out);
    }
    *decoded = true;
    let img = if job.plain {
        decode_picture(&job.path)?
    } else {
        decode(&job.path)?
    };
    let Some(img) = img else {
        write_meta(dir, key, Meta::NoPicture);
        return Ok(vec![Done::None { key }]);
    };
    let seed = match meta {
        Some(Meta::Picture(seed)) => seed,
        _ => {
            let small = fit(&img, sampler::SAMPLE_SIDE);
            let seed = sampler::accent(small.as_raw());
            write_meta(dir, key, Meta::Picture(seed));
            seed
        }
    };
    if job.accent {
        out.push(Done::Accent { key, seed });
    }
    let rgba = square(&img, job.thumb.px as u32, job.thumb.radius as f32);
    write_thumb(&file, job.thumb.px, &rgba);
    out.push(Done::Image {
        thumb: job.thumb,
        rgba: Arc::new(rgba),
    });
    Ok(out)
}

/// The picture in a track; `None` when it has none that decodes, an error when the file could not
/// be read.
fn decode(path: &Path) -> io::Result<Option<image::RgbaImage>> {
    let source = lj_tags::FileSource::open(path)?;
    let picture = match lj_tags::read_cover(&source, lj_tags::MAX_COVER_BYTES) {
        Ok(picture) => picture,
        // The system's own error is of the reading; any other is of what was read.
        Err(e) if e.raw_os_error().is_some() => return Err(e),
        Err(_) => None,
    };
    Ok(picture.and_then(|p| decode_bytes(&p.bytes)))
}

/// A picture file of its own, no larger than an embedded cover may be.
fn decode_picture(path: &Path) -> io::Result<Option<image::RgbaImage>> {
    let length = fs::metadata(path)?.len();
    if length > lj_tags::MAX_COVER_BYTES as u64 {
        return Ok(None);
    }
    Ok(decode_bytes(&fs::read(path)?))
}

/// An embedded cover, or a picture file of its own, as the window keeps it
/// ([`decode_within`] with the tag readers' bound).
fn decode_bytes(bytes: &[u8]) -> Option<image::RgbaImage> {
    decode_within(bytes, lj_tags::MAX_COVER_BYTES as usize)
}

/// JPEG and PNG by our own decoder; WebP, GIF (its first frame), BMP and HEIC through the
/// system's where it has one (`lj_platform::pictures`), bounded the same: what is kept is at most
/// [`MAX_EDGE`] on its longer side (the phone's ceiling). A larger JPEG or PNG is decoded scaled
/// down by the system's decoder (macOS, Windows), else ([`Plan`]) at full size only when that
/// is at most twice the ceiling, and scaled down at once; past that, for a damaged picture and
/// for a JPEG or PNG cut short (whose missing rows a decoder may give blank:
/// `lj_platform::pictures::whole`), nothing (the placeholder shows). More than `max_input`
/// bytes is refused unread. Every picture the window shows goes through here: covers in the
/// files and the pictures picked for a cover (`app::coverpick`).
pub(crate) fn decode_within(bytes: &[u8], max_input: usize) -> Option<image::RgbaImage> {
    if bytes.len() > max_input {
        return None;
    }
    match image::guess_format(bytes) {
        Ok(format @ (image::ImageFormat::Jpeg | image::ImageFormat::Png)) => {
            if lj_platform::pictures::whole::cut_short(bytes) {
                return None;
            }
            let reader = || image::ImageReader::with_format(io::Cursor::new(bytes), format);
            let (w, h) = reader().into_dimensions().ok()?;
            let img = match plan(w, h) {
                Plan::Refuse => None,
                Plan::Own => own(reader(), MAX_EDGE),
                Plan::Larger => match lj_platform::pictures::decode_scaled(bytes, max_input) {
                    Some(p) => image::RgbaImage::from_raw(p.width, p.height, p.rgba),
                    None => own(reader(), 2 * MAX_EDGE).map(|img| fit(&img, MAX_EDGE)),
                },
            }?;
            Some(upright(img, reader()))
        }
        _ => {
            let p = lj_platform::pictures::decode(bytes, max_input)?;
            image::RgbaImage::from_raw(p.width, p.height, p.rgba)
        }
    }
}

/// `img` turned as its EXIF says (a phone stores a photo as its sensor had it). The turn is read
/// from the header of `file` and done on the decoded picture, which no system decoder has turned
/// (ImageIO's and WIC's are asked for the pixels as stored).
fn upright(img: image::RgbaImage, file: image::ImageReader<io::Cursor<&[u8]>>) -> image::RgbaImage {
    use image::metadata::Orientation::NoTransforms;
    let turn = file.into_decoder().and_then(|mut d| d.orientation());
    match turn.unwrap_or(NoTransforms) {
        NoTransforms => img,
        turn => {
            let mut img = image::DynamicImage::ImageRgba8(img);
            img.apply_orientation(turn);
            img.into_rgba8()
        }
    }
}

/// The longest side of a cover kept: the phone's (`lj_platform::pictures::MAX_EDGE`).
const MAX_EDGE: u32 = lj_platform::pictures::MAX_EDGE;

/// What becomes of a JPEG or PNG of a size its header declares, decided before any pixel is made.
#[derive(Debug, PartialEq, Eq)]
enum Plan {
    /// Small enough to keep: decoded here.
    Own,
    /// Larger than kept: scaled down while decoded by the system's decoder; where there is none,
    /// decoded here when its longer side is at most twice [`MAX_EDGE`] (the phone's first
    /// sampling step, `inSampleSize` 2, AndroidTrackArtwork.kt:227) and scaled down after.
    Larger,
    /// Empty, or past what the phone decodes at all (`MAX_SOURCE_EDGE`, AndroidTrackArtwork.kt:225).
    Refuse,
}

fn plan(width: u32, height: u32) -> Plan {
    let source = lj_platform::pictures::MAX_SOURCE_EDGE;
    if width == 0 || height == 0 || width > source || height > source {
        Plan::Refuse
    } else if width.max(height) <= MAX_EDGE {
        Plan::Own
    } else {
        Plan::Larger
    }
}

/// Our own decode of a JPEG or PNG no larger than `edge` on either side. The decoder checks the
/// declared size against these limits before it makes any pixel; its buffer is held to `edge`²
/// pixels of eight bytes (16-bit RGBA, the widest it gives) for a picture we keep, of four (8-bit
/// RGBA) for one twice the ceiling, which is scaled down at once.
fn own(mut reader: image::ImageReader<io::Cursor<&[u8]>>, edge: u32) -> Option<image::RgbaImage> {
    let bytes_per_pixel = if edge <= MAX_EDGE { 8 } else { 4 };
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(edge);
    limits.max_image_height = Some(edge);
    limits.max_alloc = Some(u64::from(edge) * u64::from(edge) * bytes_per_pixel);
    reader.limits(limits);
    Some(reader.decode().ok()?.into_rgba8())
}

/// Scaled so its longer side is at most `side`.
fn fit(img: &image::RgbaImage, side: u32) -> image::RgbaImage {
    let (w, h) = img.dimensions();
    if w.max(h) <= side {
        return img.clone();
    }
    let s = side as f32 / w.max(h) as f32;
    let (nw, nh) = (
        ((w as f32 * s).round() as u32).max(1),
        ((h as f32 * s).round() as u32).max(1),
    );
    image::imageops::resize(img, nw, nh, image::imageops::FilterType::Triangle)
}

/// The picture cropped to its centre square, scaled to `px`, its corners rounded at `radius`.
pub fn square(img: &image::RgbaImage, px: u32, radius: f32) -> Vec<u8> {
    let (w, h) = img.dimensions();
    let side = w.min(h);
    // A view of the centre, not a copy: the full-size copy was the largest moment of a decode.
    let crop = image::imageops::crop_imm(img, (w - side) / 2, (h - side) / 2, side, side);
    let mut out = if side == px {
        crop.to_image()
    } else {
        image::imageops::resize(&*crop, px, px, image::imageops::FilterType::Triangle)
    };
    round_corners(out.as_mut(), px, radius);
    out.into_raw()
}

/// Multiplies alpha by the coverage of a rounded square of side `px`, one sample per pixel
/// centre with a 1 px soft edge (the same edge a vector renderer gives).
pub fn round_corners(rgba: &mut [u8], px: u32, radius: f32) {
    let r = radius.min(px as f32 / 2.0);
    if r <= 0.0 {
        return;
    }
    let n = px as f32;
    let corner = r.ceil() as u32 + 1;
    for y in 0..px {
        for x in 0..px {
            let in_x = x < corner || x >= px.saturating_sub(corner);
            let in_y = y < corner || y >= px.saturating_sub(corner);
            if !(in_x && in_y) {
                continue;
            }
            let (cx, cy) = (x as f32 + 0.5, y as f32 + 0.5);
            // Distance outside the rounded rectangle's edge (negative inside).
            let qx = (cx - n / 2.0).abs() - (n / 2.0 - r);
            let qy = (cy - n / 2.0).abs() - (n / 2.0 - r);
            let outside =
                (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - r;
            let cover = (0.5 - outside).clamp(0.0, 1.0);
            if cover < 1.0 {
                let i = ((y * px + x) * 4 + 3) as usize;
                rgba[i] = (rgba[i] as f32 * cover).round() as u8;
            }
        }
    }
}

/// A size of a picture from which on only one is kept: the big player's cover follows the
/// window's size, and each size a resize passes through is a picture of its own (up to 16 MiB at
/// 2048 px). Below it (rows, cards, the bar) the sizes in use stay side by side.
pub const LARGE: usize = 1 << 20;

/// Ready images in the window, bounded by their bytes; the least recently drawn go first, never
/// one on screen, and of one picture only the newest large size is kept.
pub struct Memory {
    map: HashMap<Thumb, (iced::widget::image::Handle, usize, std::cell::Cell<u64>)>,
    bytes: usize,
    limit: usize,
    tick: std::cell::Cell<u64>,
    /// The tick the last view began at: what was drawn since is on screen.
    view_from: std::cell::Cell<u64>,
}

impl Memory {
    pub fn new(limit: usize) -> Memory {
        Memory {
            map: HashMap::new(),
            bytes: 0,
            limit,
            tick: std::cell::Cell::new(0),
            view_from: std::cell::Cell::new(u64::MAX),
        }
    }

    /// The window is about to be drawn. A large screen's pictures may need more than the bound:
    /// one let go while it is shown would be read again, and push out the next, for ever.
    pub fn begin_view(&self) {
        self.view_from.set(self.tick.get());
    }

    /// The image, marked as used now.
    pub fn peek(&self, t: &Thumb) -> Option<&iced::widget::image::Handle> {
        self.map.get(t).map(|e| {
            self.tick.set(self.tick.get() + 1);
            e.2.set(self.tick.get());
            &e.0
        })
    }

    /// Another size of the same picture (same corner shape), the closest above `t`'s size, else
    /// the largest below: shown, scaled, while `t` itself is read.
    pub fn nearest(&self, t: &Thumb) -> Option<&iced::widget::image::Handle> {
        self.map
            .iter()
            .filter(|(k, _)| k.key == t.key && k.px != t.px)
            .min_by_key(|(k, _)| {
                if k.px >= t.px {
                    (0, k.px - t.px)
                } else {
                    (1, t.px - k.px)
                }
            })
            .map(|(_, v)| &v.0)
    }

    pub fn insert(&mut self, t: Thumb, rgba: Vec<u8>) {
        let size = rgba.len();
        let handle = iced::widget::image::Handle::from_rgba(t.px as u32, t.px as u32, rgba);
        self.tick.set(self.tick.get() + 1);
        let entry = (handle, size, std::cell::Cell::new(self.tick.get()));
        if let Some(old) = self.map.insert(t, entry) {
            self.bytes -= old.1;
        }
        self.bytes += size;
        if size >= LARGE {
            let stale: Vec<Thumb> = self
                .map
                .iter()
                .filter(|(k, v)| {
                    k.key == t.key && k.radius == t.radius && k.px != t.px && v.1 >= LARGE
                })
                .map(|(k, _)| *k)
                .collect();
            for k in stale {
                if let Some(v) = self.map.remove(&k) {
                    self.bytes -= v.1;
                }
            }
        }
        if self.bytes > self.limit {
            let mut by_age: Vec<(u64, Thumb)> =
                self.map.iter().map(|(k, v)| (v.2.get(), *k)).collect();
            by_age.sort_unstable_by_key(|e| e.0);
            for (age, k) in by_age {
                if self.bytes <= self.limit * 3 / 4 || age > self.view_from.get() {
                    break;
                }
                if let Some(v) = self.map.remove(&k) {
                    self.bytes -= v.1;
                }
            }
        }
    }

    /// Drops every size of these pictures.
    pub fn forget(&mut self, keys: &HashSet<FileKey>) {
        let bytes = &mut self.bytes;
        self.map.retain(|t, (_, size, _)| {
            let keep = !keys.contains(&t.key);
            if !keep {
                *bytes -= *size;
            }
            keep
        });
    }

    #[cfg(test)]
    pub fn bytes(&self) -> usize {
        self.bytes
    }
}

/// lj-platform's synthetic BMPs, GIFs and WebPs, built from the formats' descriptions.
#[cfg(test)]
#[path = "../../../lj-platform/tests/pictures_support/mod.rs"]
mod test_pictures;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_changes_with_size_and_time() {
        let p = Path::new("/music/a.flac");
        let k = FileKey::of(p, 1000, 5);
        assert_eq!(k, FileKey::of(p, 1000, 5));
        assert_ne!(k, FileKey::of(p, 1001, 5));
        assert_ne!(k, FileKey::of(p, 1000, 6));
        assert_ne!(k, FileKey::of(Path::new("/music/b.flac"), 1000, 5));
    }

    #[test]
    fn fnv_is_the_published_function() {
        // FNV-1a 64 of "a" is 0xaf63dc4c8601ec8c.
        assert_eq!(fnv(b"a", 0xCBF2_9CE4_8422_2325), 0xaf63_dc4c_8601_ec8c);
    }

    #[test]
    fn thumb_names_carry_size_and_radius() {
        let t = Thumb {
            key: FileKey(0xabc),
            px: 80,
            radius: 20,
        };
        assert_eq!(t.file_name(), "0000000000000abc-80-20.rgba");
        let other = Thumb { px: 112, ..t };
        assert_ne!(t.file_name(), other.file_name());
    }

    /// A page drawn again while a cover is being read asks for it again: it is read once, twice
    /// only where the first reading would not say what it found.
    #[test]
    fn a_cover_being_read_is_not_read_again() {
        let thumb = Thumb {
            key: FileKey(1),
            px: 80,
            radius: 20,
        };
        for (first, again) in [(true, 0), (false, 1)] {
            let shared = Arc::new(Shared {
                queue: Mutex::new(Queue::default()),
                beside: Mutex::default(),
                wake: Condvar::new(),
            });
            let covers = Covers {
                shared: shared.clone(),
            };
            let song = Path::new("/music/a.flac");
            covers.request(thumb, song, first);
            assert!(shared.queue.lock().unwrap().jobs.pop_back().is_some());
            covers.request(thumb, song, true);
            covers.request(thumb, song, true);
            assert_eq!(shared.queue.lock().unwrap().jobs.len(), again, "{first}");
        }
    }

    #[test]
    fn meta_round_trips() {
        let dir = std::env::temp_dir().join(format!("lj-covers-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        for (i, m) in [
            Meta::NoPicture,
            Meta::Picture(None),
            Meta::Picture(Some([216, 52, 63])),
        ]
        .into_iter()
        .enumerate()
        {
            let k = FileKey(i as u64);
            write_meta(&dir, k, m);
            assert_eq!(read_meta(&dir, k), Some(m));
        }
        let t = dir.join("t.rgba");
        write_thumb(&t, 2, &[1; 16]);
        assert_eq!(read_thumb(&t, 2), Some(vec![1; 16]));
        // A thumbnail of another size is not taken.
        assert_eq!(read_thumb(&t, 3), None);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_write_that_fails_leaves_nothing_behind() {
        let dir = std::env::temp_dir().join(format!("lj-covers-full-{}", std::process::id()));
        let target = dir.join("a.rgba");
        fs::create_dir_all(target.join("x")).unwrap();
        assert!(write_atomic(&target, &[1; 16]).is_err());
        assert!(!dir.join("a.tmp").exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    /// What was not used for long goes, then the longest unused past the room there is; a use
    /// counts, and nothing else in the folder is touched.
    #[test]
    fn thumbnails_long_unused_or_past_the_room_go() {
        let dir = std::env::temp_dir().join(format!("lj-covers-trim-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let day = |n: u64| Duration::from_secs(n * 86_400);
        let put = |name: &str, age: u64| {
            let path = dir.join(name);
            write_thumb(&path, 4, &[7; 64]);
            let f = fs::File::options().write(true).open(&path).unwrap();
            f.set_modified(SystemTime::now() - day(age)).unwrap();
            path
        };
        let today = put("1-4-0.rgba", 0);
        let week = put("2-4-0.rgba", 7);
        let used = put("3-4-0.rgba", 100);
        let gone = put("4-4-0.rgba", 100);
        let other = put("notes.txt", 400);
        let (note, old_note) = (FileKey(3), FileKey(4));
        for key in [note, old_note] {
            write_meta(&dir, key, Meta::NoPicture);
            let f = (fs::File::options().write(true).open(meta_path(&dir, key))).unwrap();
            f.set_modified(SystemTime::now() - day(100)).unwrap();
        }
        assert!(read_thumb(&used, 4).is_some());
        assert_eq!(read_meta(&dir, note), Some(Meta::NoPicture));
        assert_eq!(trim_to(&dir, 1 << 20, day(90)), 2);
        assert!(meta_path(&dir, note).exists() && !meta_path(&dir, old_note).exists());
        assert!(today.exists() && week.exists() && used.exists() && !gone.exists());
        // Room for two of 72 bytes and a note.
        assert_eq!(trim_to(&dir, 150, day(90)), 1);
        assert!(today.exists() && !week.exists() && used.exists() && other.exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    /// A run of weeks: the folder is kept to its room without a new start.
    #[test]
    fn the_folder_keeps_to_its_room_while_the_program_runs() {
        use iced::futures::StreamExt as _;
        let root = std::env::temp_dir().join(format!("lj-covers-room-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let picture = root.join("cover.png");
        image::RgbaImage::from_pixel(4, 4, image::Rgba([200, 30, 30, 255]))
            .save(&picture)
            .unwrap();
        // Each thumbnail takes 16 KB: room for two.
        const ROOM: u64 = 40_000;
        let (covers, mut done) = Covers::start_with(&root, ROOM, 1);
        for n in 0..6 {
            let thumb = Thumb {
                key: FileKey(n),
                px: 64,
                radius: 0,
            };
            covers.request_picture(thumb, &picture);
        }
        iced::futures::executor::block_on(async {
            for _ in 0..6 {
                assert!(matches!(done.next().await, Some(Done::Image { .. })));
            }
        });
        let kept = || -> u64 {
            (fs::read_dir(root.join(DIR)).unwrap().flatten())
                .filter_map(|e| Some(e.metadata().ok()?.len()))
                .sum()
        };
        crate::test_wait::wait_until("the trim", crate::test_wait::SLOW_MACHINE, || {
            kept() <= ROOM
        });
        assert!(kept() > 0);
        drop(covers);
        let _ = fs::remove_dir_all(&root);
    }

    /// An older version found no picture in some files that have one.
    #[test]
    fn a_file_noted_without_a_picture_by_an_older_version_is_looked_at_once_more() {
        let root = std::env::temp_dir().join(format!("lj-covers-noted-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let mut png = Vec::new();
        image::RgbaImage::from_pixel(4, 4, image::Rgba([200, 30, 30, 255]))
            .write_to(&mut io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        // The ID3v2.2 tag of an old iTunes, with a picture alone.
        let mut frame = b"\0PNG\x03\0".to_vec();
        frame.extend(&png);
        let mut tag = b"PIC".to_vec();
        tag.extend(&(frame.len() as u32).to_be_bytes()[1..]);
        tag.extend(&frame);
        let size = tag.len();
        let mut file = b"ID3\x02\0\0\0\0".to_vec();
        file.extend([(size >> 7) as u8, (size & 0x7F) as u8]);
        file.extend(&tag);
        file.extend(b"\xff\xfb\x90\x64");
        file.resize(file.len() + 600, 0);
        let job = Job {
            thumb: Thumb {
                key: FileKey(9),
                px: 8,
                radius: 0,
            },
            path: root.join("old.mp3"),
            accent: false,
            plain: false,
        };
        fs::write(&job.path, &file).unwrap();
        fs::write(meta_path(&root, FileKey(9)), "none").unwrap();
        let done = run(&job, &root, &mut false).unwrap();
        assert!(done.iter().any(|d| matches!(d, Done::Image { .. })));
        assert!(matches!(
            read_meta(&root, FileKey(9)),
            Some(Meta::Picture(_))
        ));
        fs::remove_dir_all(&root).unwrap();
    }

    /// A file that could not be read just then is not remembered as one without a picture.
    #[test]
    fn a_failed_read_is_not_kept_as_no_picture() {
        let root = std::env::temp_dir().join(format!("lj-covers-unread-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let mut job = Job {
            thumb: Thumb {
                key: FileKey(7),
                px: 8,
                radius: 0,
            },
            path: root.join("away.mp3"),
            accent: false,
            plain: false,
        };
        for plain in [false, true] {
            job.plain = plain;
            assert!(run(&job, &root, &mut false).is_err());
            assert_eq!(read_meta(&root, FileKey(7)), None);
        }
        job.plain = false;
        fs::write(&job.path, b"no tags here").unwrap();
        let done = run(&job, &root, &mut false).unwrap();
        assert!(matches!(done[..], [Done::None { .. }]));
        assert_eq!(read_meta(&root, FileKey(7)), Some(Meta::NoPicture));
        fs::remove_dir_all(&root).unwrap();
    }

    /// A file that could not be read is asked for again once the library was read anew, and one
    /// that holds no picture is not.
    #[test]
    fn an_unread_cover_is_looked_for_again_after_a_rescan() {
        let root = std::env::temp_dir().join(format!("lj-covers-back-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let (covers, mut told) = Covers::start(&root.join("cache"));
        let thumb = |n: u64| Thumb {
            key: FileKey(n),
            px: 8,
            radius: 0,
        };
        let until = |what: &str, done: &mut dyn FnMut() -> bool| {
            let start = std::time::Instant::now();
            while !done() {
                assert!(start.elapsed() < Duration::from_secs(30), "{what}");
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        let (away, bare) = (root.join("away.png"), root.join("bare.mp3"));
        fs::write(&bare, b"no tags here").unwrap();
        covers.request_picture(thumb(1), &away);
        covers.request(thumb(2), &bare, false);
        until("both answered", &mut || {
            covers.has_no_picture(FileKey(1)) && covers.has_no_picture(FileKey(2))
        });
        // At rest nothing is tried again.
        assert!(told.try_recv().is_err());

        image::RgbImage::from_pixel(9, 9, image::Rgb([200, 10, 10]))
            .save(&away)
            .unwrap();
        covers.look_again();
        let mut next = || {
            let mut got = None;
            until("an answer", &mut || {
                got = told.try_recv().ok();
                got.is_some()
            });
            got.unwrap()
        };
        assert!(matches!(next(), Done::Changed { keys } if keys == [FileKey(1)]));
        assert!(!covers.has_no_picture(FileKey(1)) && covers.has_no_picture(FileKey(2)));
        covers.request_picture(thumb(1), &away);
        assert!(matches!(next(), Done::Image { thumb: t, .. } if t == thumb(1)));
        drop(covers);
        let _ = fs::remove_dir_all(&root);
    }

    /// Two tracks without a picture, in an album's folder that gets one, then another, then none.
    #[test]
    fn a_track_without_a_picture_shows_its_folders_and_follows_it() {
        let root = std::env::temp_dir().join(format!("lj-covers-beside-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (dir, album) = (root.join("thumbs"), root.join("album"));
        fs::create_dir_all(&dir).unwrap();
        fs::create_dir_all(&album).unwrap();
        let shared = Shared {
            queue: Mutex::default(),
            beside: Mutex::default(),
            wake: Condvar::new(),
        };
        let job = |n: u64| {
            let path = album.join(format!("{n}.mp3"));
            fs::write(&path, b"no tags here").unwrap();
            Job {
                thumb: Thumb {
                    key: FileKey(n),
                    px: 8,
                    radius: 0,
                },
                path,
                accent: true,
                plain: false,
            }
        };
        let colour = |job: &Job| {
            let (done, unread) = run_or_beside(job, &shared, &dir, &mut false);
            assert!(!unread);
            match &done[..] {
                [Done::None { key }] if *key == job.thumb.key => None,
                [Done::Accent { key, .. }, Done::Image { thumb, rgba }] => {
                    assert_eq!((*key, *thumb), (job.thumb.key, job.thumb));
                    Some([rgba[0], rgba[1], rgba[2]])
                }
                other => panic!("{other:?}"),
            }
        };
        let paint = |name: &str, side: u32, c: [u8; 3]| {
            image::RgbImage::from_pixel(side, side, image::Rgb(c))
                .save(album.join(name))
                .unwrap()
        };
        let (a, b) = (job(1), job(2));
        assert_eq!(colour(&a), None);
        assert!(changed_beside(&shared).is_empty());

        // The answer stands until it is looked at again.
        paint("folder.png", 9, [200, 10, 10]);
        assert_eq!(colour(&b), None);
        assert_eq!(
            changed_beside(&shared),
            HashSet::from([FileKey(1), FileKey(2)])
        );
        assert_eq!(colour(&a), Some([200, 10, 10]));
        assert_eq!(colour(&b), Some([200, 10, 10]));
        assert!(changed_beside(&shared).is_empty());

        paint("cover.png", 10, [10, 10, 200]);
        assert_eq!(changed_beside(&shared).len(), 2);
        assert_eq!(colour(&a), Some([10, 10, 200]));

        fs::remove_file(album.join("cover.png")).unwrap();
        fs::remove_file(album.join("folder.png")).unwrap();
        // Only the track asked for since the last change is told of.
        assert_eq!(changed_beside(&shared), HashSet::from([FileKey(1)]));
        assert_eq!(colour(&a), None);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_forgotten_picture_leaves_no_bytes() {
        let mut m = Memory::new(1 << 20);
        for (key, px) in [(1, 2), (1, 4), (2, 2)] {
            let t = Thumb {
                key: FileKey(key),
                px,
                radius: 0,
            };
            m.insert(t, vec![0; px as usize * px as usize * 4]);
        }
        m.forget(&HashSet::from([FileKey(1)]));
        assert_eq!(m.bytes(), 16);
        assert_eq!(m.map.len(), 1);
    }

    #[test]
    fn a_bmp_cover_is_decoded_past_the_jpeg_and_png_path() {
        // 2 × 1, 24-bit, bottom-up: a red pixel and a blue one, the row padded to 8 bytes.
        let mut bmp = b"BM".to_vec();
        bmp.extend_from_slice(&(14u32 + 40 + 8).to_le_bytes());
        bmp.extend_from_slice(&[0; 4]);
        bmp.extend_from_slice(&(14u32 + 40).to_le_bytes());
        let mut info = [0u8; 40];
        info[0] = 40;
        info[4] = 2;
        info[8] = 1;
        info[12] = 1;
        info[14] = 24;
        bmp.extend_from_slice(&info);
        bmp.extend_from_slice(&[0, 0, 255, 255, 0, 0, 0, 0]);
        let img = decode_bytes(&bmp).expect("a BMP cover");
        assert_eq!((2, 1), img.dimensions());
        assert_eq!(img.as_raw(), &[255, 0, 0, 255, 0, 0, 255, 255]);
        // Not a picture at all: nothing, as before.
        assert!(decode_bytes(b"not a picture").is_none());
    }

    /// A PNG of its signature, an IHDR declaring `w` × `h` (8-bit RGB), an IDAT of an empty zlib
    /// stream and the end: 65 bytes, no pixels at all.
    fn png_header(w: u32, h: u32) -> Vec<u8> {
        fn crc(bytes: &[u8]) -> u32 {
            let mut c = !0u32;
            for &b in bytes {
                c ^= u32::from(b);
                for _ in 0..8 {
                    c = if c & 1 == 1 {
                        0xEDB8_8320 ^ (c >> 1)
                    } else {
                        c >> 1
                    };
                }
            }
            !c
        }
        let mut ihdr = b"IHDR".to_vec();
        ihdr.extend_from_slice(&w.to_be_bytes());
        ihdr.extend_from_slice(&h.to_be_bytes());
        ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
        let mut idat = b"IDAT".to_vec();
        idat.extend_from_slice(&[0x78, 0x9C, 0x03, 0x00, 0x00, 0x00, 0x00, 0x01]);
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        for chunk in [ihdr, idat, b"IEND".to_vec()] {
            png.extend_from_slice(&(chunk.len() as u32 - 4).to_be_bytes());
            png.extend_from_slice(&chunk);
            png.extend_from_slice(&crc(&chunk).to_be_bytes());
        }
        png
    }

    fn encoded(w: u32, h: u32, format: image::ImageFormat) -> Vec<u8> {
        let img = image::RgbImage::from_fn(w, h, |x, y| {
            image::Rgb([(x % 251) as u8, (y % 241) as u8, 90])
        });
        let mut out = io::Cursor::new(Vec::new());
        img.write_to(&mut out, format).expect("encoded");
        out.into_inner()
    }

    #[test]
    fn a_cover_is_kept_at_most_at_the_phones_ceiling() {
        // The phone's numbers: 2048 kept (AndroidTrackArtwork.kt:39), 100 000 read at all (:225).
        assert_eq!(MAX_EDGE, 2048);
        assert_eq!(plan(2048, 2048), Plan::Own);
        assert_eq!(plan(1, 1), Plan::Own);
        assert_eq!(plan(2049, 10), Plan::Larger);
        assert_eq!(plan(100_000, 1), Plan::Larger);
        assert_eq!(plan(100_001, 1), Plan::Refuse);
        assert_eq!(plan(0, 5), Plan::Refuse);
        // Larger JPEG and PNG covers show, scaled down to the ceiling on their longer side.
        for (format, (w, h), want) in [
            (image::ImageFormat::Png, (2500, 100), (2048, 82)),
            (image::ImageFormat::Jpeg, (3000, 24), (2048, 16)),
            (image::ImageFormat::Png, (40, 30), (40, 30)),
        ] {
            let img = decode_bytes(&encoded(w, h, format)).expect("a cover");
            assert_eq!(img.dimensions(), want, "{format:?} {w} x {h}");
        }
    }

    #[test]
    fn a_photographed_cover_is_shown_upright() {
        use crate::app::coverpick::tests::with_orientation;
        for ((w, h), want) in [((60, 20), (20, 60)), ((3000, 24), (16, 2048))] {
            let jpeg = encoded(w, h, image::ImageFormat::Jpeg);
            let turned = decode_bytes(&with_orientation(&jpeg, 6)).expect("a cover");
            assert_eq!(turned.dimensions(), want);
        }
    }

    #[test]
    fn a_cover_cut_short_shows_no_picture() {
        // Our own JPEG decoder gives a cut JPEG's missing rows grey, and the system's decoders
        // (macOS ImageIO: grey for JPEG, black for PNG; Windows: empty) do the same: each is
        // refused before any decoder is asked, small (our decoder) or large (the system's).
        for (format, w, h) in [
            (image::ImageFormat::Jpeg, 300, 200),
            (image::ImageFormat::Jpeg, 2500, 100),
            (image::ImageFormat::Png, 300, 200),
            (image::ImageFormat::Png, 2500, 100),
        ] {
            let whole = encoded(w, h, format);
            assert!(decode_bytes(&whole).is_some(), "{format:?} {w} x {h}");
            for cut in [whole.len() / 2, whole.len() - 3] {
                assert!(
                    decode_bytes(&whole[..cut]).is_none(),
                    "{format:?} {w} x {h} cut at {cut} of {}",
                    whole.len()
                );
            }
        }
        // The grey rows are real: our JPEG decoder alone takes the cut picture.
        let jpeg = encoded(300, 200, image::ImageFormat::Jpeg);
        let reader = image::ImageReader::with_format(
            io::Cursor::new(&jpeg[..jpeg.len() / 2]),
            image::ImageFormat::Jpeg,
        );
        assert!(
            own(reader, MAX_EDGE).is_some(),
            "the decoder alone is lenient"
        );
    }

    #[test]
    fn a_gif_bmp_or_webp_cut_short_shows_no_picture() {
        // Past JPEG and PNG the system's decoder reads the cover (ours on Linux): a cut one is
        // refused before it is asked, as a cut JPEG or PNG is (`lj_platform::pictures::whole`).
        use super::test_pictures as support;
        let rgba = support::pattern(40, 30, 5);
        let table: Vec<[u8; 3]> = (0..16u8).map(|i| [i * 16, 90, 255 - i * 16]).collect();
        let indices: Vec<u8> = (0..40 * 30).map(|i| (i * 7 % 16) as u8).collect();
        let gif_image = support::GifImage {
            left: 0,
            top: 0,
            w: 40,
            h: 30,
            indices: &indices,
            local: None,
            interlaced: false,
            transparent: None,
        };
        let webp = support::webp_solid(6, 4, [10, 200, 30, 255]);
        for (name, whole, decodes) in [
            (
                "bmp",
                support::bmp(40, 30, support::BmpPixels::Rgb24(&rgba), false),
                true,
            ),
            (
                "gif",
                support::gif((40, 30), Some(&table), &[gif_image]),
                true,
            ),
            // WebP: the system's decoder on macOS, maybe on Windows, none on Linux.
            ("webp", webp, cfg!(target_os = "macos")),
        ] {
            let got = decode_bytes(&whole);
            if decodes {
                assert!(got.is_some(), "{name}");
            }
            for cut in [whole.len() / 2, whole.len() - 2] {
                assert!(
                    decode_bytes(&whole[..cut]).is_none(),
                    "{name} cut at {cut} of {}",
                    whole.len()
                );
            }
        }
    }

    #[test]
    fn a_whole_cover_with_more_after_it_shows() {
        // Bytes after the end: an editor's leftovers, or a second picture (MPO) after the first.
        for format in [image::ImageFormat::Jpeg, image::ImageFormat::Png] {
            let mut more = encoded(120, 80, format);
            more.extend_from_slice(b"\0\0\xFF\xD8 leftovers");
            assert_eq!(decode_bytes(&more).unwrap().dimensions(), (120, 80));
        }
        let mut mpo = encoded(120, 80, image::ImageFormat::Jpeg);
        mpo.extend(encoded(60, 40, image::ImageFormat::Jpeg));
        assert_eq!(decode_bytes(&mpo).unwrap().dimensions(), (120, 80));
    }

    #[test]
    fn a_picture_written_for_the_media_controls_is_a_png_any_decoder_reads() {
        // lj-platform writes BMP, GIF, WebP and HEIC covers as PNG for the media controls; the
        // `image` crate's decoder (its check sums included) reads them back unchanged.
        for alpha in [255u8, 7] {
            let rgba: Vec<u8> = (0..70 * 300)
                .flat_map(|i: u32| [(i % 251) as u8, (i / 70) as u8, 40, alpha])
                .collect();
            let picture = lj_platform::pictures::Picture {
                width: 70,
                height: 300,
                rgba: rgba.clone(),
            };
            let png = lj_platform::pictures::png::encode(&picture).unwrap();
            let back = image::load_from_memory_with_format(&png, image::ImageFormat::Png)
                .expect("a PNG")
                .into_rgba8();
            assert_eq!(back.dimensions(), (70, 300));
            assert_eq!(back.into_raw(), rgba);
        }
    }

    #[test]
    fn a_huge_declared_size_is_refused_before_any_pixel_is_made() {
        // Past what the phone reads at all: refused on the header alone, on every system.
        let huge = png_header(120_000, 120_000);
        let (w, h) =
            image::ImageReader::with_format(io::Cursor::new(&huge[..]), image::ImageFormat::Png)
                .into_dimensions()
                .expect("the header reads");
        assert_eq!((plan(w, h), w, h), (Plan::Refuse, 120_000, 120_000));
        assert!(decode_bytes(&huge).is_none());
        // Larger than twice the ceiling with no pixels behind it: the system's decoder finds
        // nothing to scale, and ours refuses the declared size against its limits before
        // making the 60 000² picture (14 GB) it would need.
        // Windows' own decoder would give the missing pixels as a blank picture; a PNG whose
        // data cannot hold its declared size is refused before that decoder is asked.
        let large = png_header(60_000, 60_000);
        assert!(decode_bytes(&large).is_none());
        let mut limited =
            image::ImageReader::with_format(io::Cursor::new(&large[..]), image::ImageFormat::Png);
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(2 * MAX_EDGE);
        limits.max_image_height = Some(2 * MAX_EDGE);
        limited.limits(limits);
        assert!(matches!(
            limited.decode(),
            Err(image::ImageError::Limits(_))
        ));
    }

    #[test]
    fn corners_are_cut_and_the_middle_kept() {
        let px = 40;
        let mut rgba = vec![255u8; (px * px * 4) as usize];
        round_corners(&mut rgba, px, 10.0);
        let a = |x: u32, y: u32| rgba[((y * px + x) * 4 + 3) as usize];
        assert_eq!(a(0, 0), 0);
        assert_eq!(a(39, 39), 0);
        assert_eq!(a(20, 20), 255);
        assert_eq!(a(20, 0), 255);
        assert_eq!(a(0, 20), 255);
        // The arc is soft: a pixel on it is partly covered (the top row meets it near x = 6).
        let edge = (0..10).map(|x| a(x, 0)).find(|&v| v > 0 && v < 255);
        assert!(edge.is_some());
    }

    #[test]
    fn square_crops_the_centre() {
        let mut img = image::RgbaImage::new(30, 20);
        for (x, _, p) in img.enumerate_pixels_mut() {
            *p = if (5..25).contains(&x) {
                image::Rgba([200, 0, 0, 255])
            } else {
                image::Rgba([0, 0, 200, 255])
            };
        }
        let out = square(&img, 20, 0.0);
        assert_eq!(out.len(), 20 * 20 * 4);
        assert!(out
            .as_chunks::<4>()
            .0
            .iter()
            .all(|p| p[0] == 200 && p[2] == 0));
    }

    #[test]
    fn scaling_from_a_view_of_the_centre_matches_scaling_a_copy() {
        let mut img = image::RgbaImage::new(97, 61);
        let mut s = 0x9E37_79B9u32;
        for p in img.pixels_mut() {
            s ^= s << 13;
            s ^= s >> 17;
            s ^= s << 5;
            *p = image::Rgba([s as u8, (s >> 8) as u8, (s >> 16) as u8, 255]);
        }
        let copy = image::imageops::crop_imm(&img, 18, 0, 61, 61).to_image();
        let want = image::imageops::resize(&copy, 24, 24, image::imageops::FilterType::Triangle);
        assert_eq!(square(&img, 24, 0.0), want.into_raw());
    }

    #[test]
    fn memory_stays_bounded() {
        let mut m = Memory::new(10_000);
        for i in 0..20 {
            let t = Thumb {
                key: FileKey(i),
                px: 20,
                radius: 0,
            };
            m.insert(t, vec![0u8; 1600]);
            assert!(m.bytes() <= 10_000);
        }
        // The newest stays.
        assert!(m
            .peek(&Thumb {
                key: FileKey(19),
                px: 20,
                radius: 0
            })
            .is_some());
    }

    #[test]
    fn what_is_on_screen_stays_though_it_needs_more_room() {
        let mut m = Memory::new(10_000);
        let t = |key: u64| Thumb {
            key: FileKey(key),
            px: 20,
            radius: 0,
        };
        let mut asked = Vec::new();
        for _ in 0..4 {
            m.begin_view();
            let missing: Vec<Thumb> = (0..20).map(t).filter(|t| m.peek(t).is_none()).collect();
            asked.push(missing.len());
            for t in missing {
                m.insert(t, vec![0; 1600]);
            }
        }
        assert_eq!(asked[2..], [0, 0], "{asked:?}");
        // Another page: the old one's go.
        m.begin_view();
        m.insert(t(100), vec![0; 1600]);
        assert!(m.bytes() <= 10_000);
    }

    /// The walk to a group's first song with a picture ([`Covers::request`] with `accent`): the
    /// window is told of a file without one, also when a row asked for the same a moment before.
    #[test]
    fn a_file_without_a_picture_is_told_of_where_the_next_is_shown_instead() {
        let root = std::env::temp_dir().join(format!("lj-covers-walk-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let (covers, mut told) = Covers::start(&root.join("cache"));
        let bare = root.join("bare.mp3");
        fs::write(&bare, b"no tags here").unwrap();
        for n in 0..50 {
            let thumb = Thumb {
                key: FileKey(n),
                px: 8,
                radius: 0,
            };
            covers.request(thumb, &bare, false);
            covers.request(thumb, &bare, true);
            let start = std::time::Instant::now();
            loop {
                match told.try_recv() {
                    Ok(Done::None { key }) => {
                        assert_eq!(key, FileKey(n));
                        break;
                    }
                    Ok(other) => panic!("{other:?}"),
                    Err(_) => std::thread::sleep(Duration::from_millis(1)),
                }
                assert!(start.elapsed() < Duration::from_secs(30), "song {n}");
            }
        }
        drop(covers);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_picture_keeps_one_large_size() {
        let mut m = Memory::new(48 << 20);
        let t = |key: u64, px: u16, radius: u16| Thumb {
            key: FileKey(key),
            px,
            radius,
        };
        let px = |p: u16| vec![0u8; usize::from(p) * usize::from(p) * 4];
        // The bar's and a row's sizes, then a resize of the big player through five sizes.
        m.insert(t(1, 96, 0), px(96));
        m.insert(t(1, 320, 0), px(320));
        for p in [900, 940, 980, 1020, 1060] {
            m.insert(t(1, p, 0), px(p));
        }
        let small = 96 * 96 * 4 + 320 * 320 * 4;
        assert_eq!(m.bytes(), small + 1060 * 1060 * 4);
        assert!(m.peek(&t(1, 1060, 0)).is_some());
        assert!(m.peek(&t(1, 1020, 0)).is_none());
        assert!(m.peek(&t(1, 96, 0)).is_some() && m.peek(&t(1, 320, 0)).is_some());
        // Another picture's large size, and another corner shape of this one, stay.
        m.insert(t(2, 900, 0), px(900));
        m.insert(t(1, 900, 24), px(900));
        assert!(m.peek(&t(1, 1060, 0)).is_some());
        assert_eq!(m.bytes(), small + 1060 * 1060 * 4 + 2 * 900 * 900 * 4);
        // While the new size is read, the kept one stands in.
        assert_eq!(m.nearest(&t(1, 1100, 0)), m.peek(&t(1, 1060, 0)));
    }

    #[test]
    fn another_size_of_the_picture_stands_in() {
        let mut m = Memory::new(1 << 20);
        let t = |key: u64, px: u16| Thumb {
            key: FileKey(key),
            px,
            radius: 0,
        };
        m.insert(t(1, 20), vec![0u8; 20 * 20 * 4]);
        m.insert(t(1, 60), vec![0u8; 60 * 60 * 4]);
        m.insert(t(2, 40), vec![0u8; 40 * 40 * 4]);
        // Wanted 40: the larger 60 before the smaller 20; never another file's picture.
        let want = t(1, 40);
        assert!(m.peek(&want).is_none());
        let stand_in = m.nearest(&want).unwrap();
        assert_eq!(Some(stand_in), m.peek(&t(1, 60)));
        assert!(m.nearest(&t(3, 40)).is_none());
        // Larger than all: the largest there is.
        assert_eq!(m.nearest(&t(1, 200)), m.peek(&t(1, 60)));
    }
}
