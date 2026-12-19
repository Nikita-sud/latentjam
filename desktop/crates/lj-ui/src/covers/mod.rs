// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Cover pictures, away from the window's thread. A request names a file and a size in device
//! pixels; a few low-priority workers read the embedded picture (lj-tags), decode it (JPEG or
//! PNG here; WebP, GIF, BMP and HEIC through `lj_platform::pictures`), scale it, round its
//! corners in the pixels (tiny-skia does not clip images to a radius) and keep the result on disk, keyed by the file's path, size and modification time, so a
//! changed file gets new thumbnails and an unchanged one never decodes again. The window keeps a
//! bounded set of ready images in memory.

pub mod sampler;

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};

use iced::futures::channel::mpsc::{self, UnboundedReceiver, UnboundedSender};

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
    wake: Condvar,
}

#[derive(Default)]
struct Queue {
    /// Newest last; workers take from the end (what was asked for last is what is on screen).
    jobs: VecDeque<Job>,
    queued: HashSet<Thumb>,
    /// Files found to have no picture. The window asks here instead of being told: a message
    /// per file was a frame per file, and nothing on screen changes (the placeholder stays).
    none: HashSet<FileKey>,
    stop: bool,
}

/// How long the queue stays empty before freed memory is handed back.
const TRIM_AFTER: std::time::Duration = std::time::Duration::from_secs(2);

/// Jobs past this are dropped from the old end: they scrolled out of view long ago.
const QUEUE_LIMIT: usize = 512;

/// The service. Dropping it stops the workers once their current job is done.
pub struct Covers {
    shared: Arc<Shared>,
}

impl Covers {
    /// Starts the workers; results arrive on the returned receiver.
    pub fn start(cache_dir: &Path) -> (Covers, UnboundedReceiver<Done>) {
        let dir = cache_dir.join("covers-v1");
        let _ = fs::create_dir_all(&dir);
        let shared = Arc::new(Shared {
            queue: Mutex::new(Queue::default()),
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
                    worker(&shared, &dir, &tx);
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
        if q.queued.contains(&thumb) {
            if let Some(i) = q.jobs.iter().position(|j| j.thumb == thumb) {
                if let Some(mut job) = q.jobs.remove(i) {
                    job.accent |= accent;
                    q.jobs.push_back(job);
                }
            }
            return;
        }
        q.queued.insert(thumb);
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

fn worker(shared: &Shared, dir: &Path, tx: &UnboundedSender<Done>) {
    // A picture was decoded since the heap was last trimmed.
    let mut decoded = false;
    loop {
        let job = {
            let mut q = shared.queue.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if q.stop {
                    return;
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
                        q = shared.queue.lock().unwrap_or_else(|e| e.into_inner());
                    }
                    continue;
                }
                q = shared.wake.wait(q).unwrap_or_else(|e| e.into_inner());
            }
        };
        let thumb = job.thumb;
        let results = run(&job, dir, &mut decoded);
        // Off the waiting set before the window sees the result: a request made after that (the
        // image was dropped from memory again) must queue a new job, not be taken for this one.
        {
            let mut q = shared.queue.lock().unwrap_or_else(|e| e.into_inner());
            q.queued.remove(&thumb);
            for d in &results {
                if let Done::None { key } = d {
                    q.none.insert(*key);
                }
            }
        }
        for done in results {
            // A file without a picture is news only for the accent (the playing track); a row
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

fn meta_path(dir: &Path, key: FileKey) -> PathBuf {
    dir.join(format!("{:016x}.meta", key.0))
}

fn read_meta(dir: &Path, key: FileKey) -> Option<Meta> {
    let s = fs::read_to_string(meta_path(dir, key)).ok()?;
    let s = s.trim();
    if s == "none" {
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
        Meta::NoPicture => "none".to_string(),
        Meta::Picture(None) => "picture -".to_string(),
        Meta::Picture(Some([r, g, b])) => format!("picture {r:02x}{g:02x}{b:02x}"),
    };
    let _ = write_atomic(&meta_path(dir, key), s.as_bytes());
}

fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let tmp = path.with_extension("tmp");
    {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(bytes)?;
    }
    fs::rename(tmp, path)
}

const MAGIC: &[u8; 4] = b"LJC1";

fn read_thumb(path: &Path, px: u16) -> Option<Vec<u8>> {
    let mut f = fs::File::open(path).ok()?;
    let mut head = [0u8; 8];
    f.read_exact(&mut head).ok()?;
    if &head[..4] != MAGIC || u32::from_le_bytes(head[4..8].try_into().ok()?) != px as u32 {
        return None;
    }
    let mut rgba = Vec::with_capacity(px as usize * px as usize * 4);
    f.read_to_end(&mut rgba).ok()?;
    (rgba.len() == px as usize * px as usize * 4).then_some(rgba)
}

fn write_thumb(path: &Path, px: u16, rgba: &[u8]) {
    let mut bytes = Vec::with_capacity(8 + rgba.len());
    bytes.extend_from_slice(MAGIC);
    bytes.extend_from_slice(&(px as u32).to_le_bytes());
    bytes.extend_from_slice(rgba);
    let _ = write_atomic(path, &bytes);
}

fn run(job: &Job, dir: &Path, decoded: &mut bool) -> Vec<Done> {
    let key = job.thumb.key;
    let meta = read_meta(dir, key);
    if meta == Some(Meta::NoPicture) {
        return vec![Done::None { key }];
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
        return out;
    }
    *decoded = true;
    let img = if job.plain {
        decode_picture(&job.path)
    } else {
        decode(&job.path)
    };
    let Some(img) = img else {
        write_meta(dir, key, Meta::NoPicture);
        return vec![Done::None { key }];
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
    out
}

fn decode(path: &Path) -> Option<image::RgbaImage> {
    let source = lj_tags::FileSource::open(path).ok()?;
    let picture = lj_tags::read_cover(&source, lj_tags::MAX_COVER_BYTES).ok()??;
    decode_bytes(&picture.bytes)
}

/// A picture file of its own, no larger than an embedded cover may be.
fn decode_picture(path: &Path) -> Option<image::RgbaImage> {
    let length = fs::metadata(path).ok()?.len();
    if length > lj_tags::MAX_COVER_BYTES as u64 {
        return None;
    }
    decode_bytes(&fs::read(path).ok()?)
}

/// JPEG and PNG by our own decoder; WebP, GIF (its first frame), BMP and HEIC through the
/// system's where it has one (`lj_platform::pictures`), bounded the same.
fn decode_bytes(bytes: &[u8]) -> Option<image::RgbaImage> {
    match image::guess_format(bytes) {
        Ok(format @ (image::ImageFormat::Jpeg | image::ImageFormat::Png)) => {
            let img = image::load_from_memory_with_format(bytes, format).ok()?;
            Some(img.to_rgba8())
        }
        _ => {
            let p = lj_platform::pictures::decode(bytes, lj_tags::MAX_COVER_BYTES as usize)?;
            image::RgbaImage::from_raw(p.width, p.height, p.rgba)
        }
    }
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

/// Ready images in the window, bounded by their bytes; the least recently drawn go first, and of
/// one picture only the newest large size is kept.
pub struct Memory {
    map: HashMap<Thumb, (iced::widget::image::Handle, usize, std::cell::Cell<u64>)>,
    bytes: usize,
    limit: usize,
    tick: std::cell::Cell<u64>,
}

impl Memory {
    pub fn new(limit: usize) -> Memory {
        Memory {
            map: HashMap::new(),
            bytes: 0,
            limit,
            tick: std::cell::Cell::new(0),
        }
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
            for (_, k) in by_age {
                if self.bytes <= self.limit * 3 / 4 {
                    break;
                }
                if let Some(v) = self.map.remove(&k) {
                    self.bytes -= v.1;
                }
            }
        }
    }

    #[cfg(test)]
    pub fn bytes(&self) -> usize {
        self.bytes
    }
}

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
