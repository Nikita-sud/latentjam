// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! A synchronous, read-only accelerator for up to three full analysis windows.
//! Unsupported sources and partial output belong to the existing Android decoder.

mod pcm;

use lj_codec_aac::{AacDecoder, AacReader};
use lj_codec_mp3::{header::Layer, Mp3Decoder};
use lj_core::{Decoder, SeekWarmup};
use std::ffi::c_void;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::os::fd::BorrowedFd;
use std::os::unix::fs::FileExt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

const OUTPUT: usize = 320_000;
const RATE: u32 = 32_000;
const MAX_FILE: u64 = 512 << 20;
const MAX_READ: u64 = 64 << 20;
// An MP3 position is found by walking the frames before it, at about twice their size in reads,
// and a file without a frame count has its first 16 MiB walked once more when it is opened. Below
// this size a fresh reader reaches the analysis windows (the last at 80 %) within its own read
// limit (32 + 58 MiB at most), so a track prefetched as a batch and one decoded window by window
// get the same decoder.
const MAX_MP3: u64 = 36 << 20;
const MAX_MP3_READ: u64 = 96 << 20;
// The byte, call and block limits decide which decoder a window gets, so that the same file has
// the same analysis on any phone. The clock only stops a source that has all but stalled.
const DEADLINE: Duration = Duration::from_secs(8);
type Cancelled = unsafe extern "C" fn(*mut c_void) -> i32;

type Emit = unsafe extern "C" fn(*mut c_void, *const f32) -> i32;

struct Budget {
    start: Instant,
    // The reader borrows this clock. Each new seek gets the same limits as a fresh decoder.
    window_start_ns: AtomicU64,
    cancelled: Option<Cancelled>,
    // The desktop Decoder trait requires Send, but this adapter never sends a decoder
    // or calls back off the invoking thread. No callback context outlives the FFI call.
    context: usize,
}

impl Budget {
    fn next_window(&self) {
        self.window_start_ns
            .store(self.start.elapsed().as_nanos() as u64, Ordering::Relaxed);
    }

    fn check(&self) -> io::Result<()> {
        let elapsed = self.start.elapsed().saturating_sub(Duration::from_nanos(
            self.window_start_ns.load(Ordering::Relaxed),
        ));
        if elapsed >= DEADLINE
            || self.cancelled.is_some_and(|f| {
                // SAFETY: the callback and its opaque value are valid throughout this call.
                unsafe { f(self.context as *mut c_void) != 0 }
            })
        {
            // Interrupted would make std::io helpers retry cancelled reads.
            Err(io::ErrorKind::TimedOut.into())
        } else {
            Ok(())
        }
    }
}

// The AssetFileDescriptor can denote a subrange of a container. Use positioned
// reads only. A dup also shares the cursor with MediaExtractor.
struct Region<'a> {
    file: File,
    base: u64,
    len: u64,
    pos: u64,
    window_start_ns: u64,
    limit: u64,
    remaining: u64,
    calls: u32,
    budget: &'a Budget,
}

impl<'a> Region<'a> {
    fn new(file: File, offset: i64, length: i64, budget: &'a Budget) -> Option<Self> {
        budget.check().ok()?;
        let stat = file.metadata().ok()?;
        if !stat.is_file() || stat.len() > i64::MAX as u64 {
            return None;
        }
        let base = u64::try_from(offset).ok()?;
        let len = match length {
            -1 if base == 0 => stat.len(),
            n => u64::try_from(n).ok()?,
        };
        if !(1..=MAX_FILE).contains(&len) || base.checked_add(len)? > stat.len() {
            return None;
        }
        Some(Self {
            file,
            base,
            len,
            pos: 0,
            window_start_ns: 0,
            limit: MAX_READ,
            remaining: MAX_READ,
            calls: 0,
            budget,
        })
    }
}

impl Read for Region<'_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.pos == self.len || out.is_empty() {
            return Ok(0);
        }
        let window_start_ns = self.budget.window_start_ns.load(Ordering::Relaxed);
        if self.window_start_ns != window_start_ns {
            self.remaining = self.limit;
            self.calls = 0;
            self.window_start_ns = window_start_ns;
        }
        if self.remaining == 0 || self.calls >= 8192 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        if self.calls & 3 == 0 {
            self.budget.check()?;
        }
        self.calls += 1;
        let n = out
            .len()
            .min((self.len - self.pos).min(self.remaining) as usize)
            .min(128 << 10);
        let used = self.file.read_at(&mut out[..n], self.base + self.pos)?;
        if used == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        self.remaining -= used as u64;
        self.pos += used as u64;
        Ok(used)
    }
}

impl Seek for Region<'_> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let pos = match to {
            SeekFrom::Start(n) => Some(n),
            SeekFrom::End(n) => self.len.checked_add_signed(n),
            SeekFrom::Current(n) => self.pos.checked_add_signed(n),
        };
        self.pos = pos
            .filter(|&n| n <= self.len)
            .ok_or(io::ErrorKind::InvalidInput)?;
        Ok(self.pos)
    }
}

fn decode(
    mut input: Region<'_>,
    starts: &[i64],
    kind: i32,
    emit: &mut dyn FnMut(&[f32]) -> bool,
) -> Option<()> {
    // The Ogg decoder scans each page when finding chained logical streams.
    // Do not spend the entire read budget on an asset that cannot fit.
    if matches!(kind, 5 | 6) && input.len >= MAX_READ || kind == 1 && input.len > MAX_MP3 {
        return None;
    }
    let budget = input.budget;
    if kind == 1 {
        input.limit = MAX_MP3_READ;
        input.remaining = MAX_MP3_READ;
    }
    match kind {
        1 => {
            let reader = lj_codec_mp3::reader_from(input).ok()?;
            if reader.info().layer != Layer::III || reader.info().free_format {
                return None;
            }
            let d = Mp3Decoder::new(reader);
            windows(d, budget, starts, Samples::Rounded, emit, |d| {
                d.reader().damaged_frames() == 0
            })
        }
        2 | 7 => {
            // AAC keeps its perceptual noise generator and some SBR state across seeks.
            // Reopen its reader for each crop to match independent seed decoding exactly.
            // The descriptor, positioned I/O, Android extractor and JNI call remain shared.
            for (i, ms) in starts.iter().enumerate() {
                if i != 0 {
                    budget.next_window();
                    input.rewind().ok()?;
                }
                let mp4 = lj_mp4::Mp4Demuxer::new(&mut input).ok()?;
                let track = mp4.track();
                if track.entry_count != 1
                    || track.entry.fourcc != if kind == 7 { *b"alac" } else { *b"mp4a" }
                    || track.entry.original_format.is_some()
                    || mp4.file_info().fragmented
                {
                    return None;
                }
                if kind == 7 {
                    let reader = lj_codec_alac::AlacReader::new_mp4(mp4).ok()?;
                    let d = lj_codec_alac::AlacDecoder::new(reader);
                    return windows(d, budget, starts, Samples::Float, emit, |_| true);
                }
                let reader = AacReader::new_mp4(mp4).ok()?;
                if reader.lead_packet() != 0 {
                    return None;
                }
                let d = AacDecoder::new(reader);
                windows(
                    d,
                    budget,
                    std::slice::from_ref(ms),
                    Samples::Rounded,
                    emit,
                    |d| d.reader().damaged_packets() == 0,
                )?;
            }
            Some(())
        }
        3 => {
            let mut reader = lj_codecs::flac::FlacReader::new(input).ok()?;
            reader.disable_md5();
            let d = lj_codecs::flac::FlacDecoder::new(reader);
            windows(d, budget, starts, Samples::Integer, emit, |d| {
                d.reader().damaged_frames() == 0
            })
        }
        4 => {
            let reader = lj_codecs::wav::reader_from(input).ok()?;
            let samples = if reader.layout().encoding.is_float() {
                Samples::Rounded
            } else {
                Samples::Integer
            };
            let d = lj_codecs::pcm::PcmDecoder::new(reader);
            windows(d, budget, starts, samples, emit, |_| true)
        }
        5 => {
            let reader = lj_codec_vorbis::VorbisReader::new(input).ok()?;
            let d = lj_codec_vorbis::VorbisDecoder::new(reader);
            windows(d, budget, starts, Samples::Rounded, emit, |d| {
                let r = d.reader();
                r.gaps() == 0
                    && r.discarded_packets() == 0
                    && r.bad_pages() == 0
                    && r.stop_reason().is_none()
            })
        }
        6 => {
            let reader = lj_codec_opus::OpusReader::new(input).ok()?;
            let d = lj_codec_opus::OpusFileDecoder::new(reader);
            windows(d, budget, starts, Samples::Rounded, emit, |d| {
                let r = d.reader();
                r.gaps() == 0
                    && r.bad_packets() == 0
                    && r.bad_pages() == 0
                    && r.stop_reason().is_none()
            })
        }
        _ => None,
    }
}

// The three conversions used by desktop lj-analysis::audio::decode::block_to_mono.
#[derive(Clone, Copy)]
enum Samples {
    Integer,
    Rounded,
    Float,
}

// A failed seek, damaged frame or rejected callback stops the batch. Android keeps the
// completed prefix and retries the remaining windows with independent decoder instances.
fn windows<D: Decoder>(
    mut d: D,
    budget: &Budget,
    starts: &[i64],
    samples: Samples,
    emit: &mut dyn FnMut(&[f32]) -> bool,
    clean: impl Fn(&mut D) -> bool,
) -> Option<()> {
    for (i, &ms) in starts.iter().enumerate() {
        if i != 0 {
            budget.next_window();
        }
        let pcm = window(&mut d, budget, ms as u64, samples)?;
        if !clean(&mut d) || pcm.len() != OUTPUT || !emit(&pcm) {
            return None;
        }
    }
    Some(())
}

// Do not emit the partial or concealed PCM that a playback decoder may accept.
fn window(d: &mut dyn Decoder, budget: &Budget, ms: u64, samples: Samples) -> Option<Vec<f32>> {
    let format = d.format();
    let channels = usize::from(format.channels);
    let rate = format.sample_rate;
    if !(1..=2).contains(&channels) || !(8000..=48000).contains(&rate) {
        return None;
    }
    d.set_seek_warmup(SeekWarmup::Frozen);
    budget.check().ok()?;
    if ms > 0 && d.seek(ms).ok()? != ms {
        return None;
    }
    let needed = (rate * 10 + rate / 10) as usize;
    let mut mono = Vec::new();
    mono.try_reserve_exact(needed + 8192).ok()?;
    let mut block = Vec::new();
    for i in 0..2048 {
        if i % 32 == 0 {
            budget.check().ok()?;
        }
        let frames = d.read(&mut block).ok()?;
        if frames == 0 {
            break;
        }
        if frames > 8192 || block.len() != frames * channels {
            return None;
        }
        for frame in block.chunks_exact(channels) {
            let mut sum = 0.0f32;
            for &s in frame {
                if !s.is_finite() {
                    return None;
                }
                sum += match samples {
                    Samples::Integer => f32::from(pcm::to_pcm16_truncating(s)) / 32768.0,
                    Samples::Rounded => f32::from(pcm::to_pcm16(s)) / 32768.0,
                    Samples::Float => s,
                };
            }
            mono.push((sum / channels as f32).clamp(-1.0, 1.0));
        }
        if mono.len() >= needed {
            break;
        }
    }
    budget.check().ok()?;
    let (out, n) = pcm::resample_linear(&mono, rate, RATE, OUTPUT);
    budget.check().ok()?;
    (n == OUTPUT).then_some(out)
}

/// Emit up to three complete windows of 320000 mono floats each, in order.
///
/// # Safety
/// The caller keeps fd, the array of count start positions, both callbacks and
/// their context valid for this synchronous call. Callbacks must not unwind.
/// The emitter copies the samples before returning and never retains their address.
#[no_mangle]
pub unsafe extern "C" fn lj_analyze_windows_fd(
    fd: i32,
    offset: i64,
    length: i64,
    starts: *const i64,
    count: i32,
    kind: i32,
    cancelled: Option<Cancelled>,
    emit: Option<Emit>,
    opaque: *mut c_void,
) {
    let Some(emit) = emit else { return };
    if starts.is_null() || fd < 0 || !(1..=3).contains(&count) || !(1..=7).contains(&kind) {
        return;
    }
    // SAFETY: supplied by the caller for this call.
    let starts = unsafe { std::slice::from_raw_parts(starts, count as usize) };
    // Only the initial window can start at zero (no seek on a fresh decoder).
    if starts.iter().any(|ms| !(0..=86_400_000).contains(ms))
        || starts.windows(2).any(|pair| pair[0] >= pair[1])
    {
        return;
    }
    let _ = std::panic::catch_unwind(|| {
        let budget = Budget {
            start: Instant::now(),
            window_start_ns: AtomicU64::new(0),
            cancelled,
            context: opaque as usize,
        };
        // SAFETY: borrowed until the end of this synchronous invocation.
        let file = File::from(
            unsafe { BorrowedFd::borrow_raw(fd) }
                .try_clone_to_owned()
                .ok()?,
        );
        let input = Region::new(file, offset, length, &budget)?;
        decode(input, starts, kind, &mut |pcm| {
            // SAFETY: pcm holds one validated, contiguous OUTPUT-sized block for this call.
            unsafe { emit(opaque, pcm.as_ptr()) != 0 }
        })
    });
}

#[cfg(test)]
mod tests;
