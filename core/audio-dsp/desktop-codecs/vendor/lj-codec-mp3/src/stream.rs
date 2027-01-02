// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Finding frames. A header is only believed when the frames after it line up: three in a row
//! to start a stream, two in a row to resynchronise after damage. In sync, a frame at the
//! expected place is taken when the next header also lines up; if it does not, the frame is
//! suspect and a confirmed frame just after it wins. A frame of another channel count than the
//! first one's starts a file joined on, or has a damaged header: it is taken when the header
//! behind it has that count too. Every decision depends only on the byte positions involved, so
//! walking from any frame the walker once returned repeats the same sequence; seeking relies on
//! that.

use std::io::{self, Read, Seek};

use crate::container::{end_tag_len, id3v2_len, Region};
use crate::header::{FrameHeader, Layer, MAX_FREE_FRAME};
use crate::source::Source;
use crate::xing;

/// Longest non-free frame: Layer II at 384 kbit/s and 32 kHz, padded, is 1729 bytes.
const MAX_FRAME: usize = 1729;
/// How far junk before the first frame may reach.
const MAX_LEADING_JUNK: u64 = 4 << 20;
/// Silence inserted for one stretch of lost frames is capped at about this many seconds.
const MAX_GAP_SECONDS: u64 = 10;

/// A frame the walker found.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Found {
    pub offset: u64,
    pub header: FrameHeader,
    pub len: usize,
    /// Frames estimated lost to damage between the previous frame and this one.
    pub lost: u64,
}

pub(crate) struct Walker<R> {
    pub src: Source<R>,
    pub region: Region,
    /// The first frame's header: the fields every frame of the stream shares.
    pub template: FrameHeader,
    /// The unpadded frame length of a free-format stream.
    pub free_base: Option<usize>,
    /// The first frame is found. Until then every frame must have the channel count of the one
    /// tried: it decides that of the whole output.
    opened: bool,
}

impl<R: Read + Seek> Walker<R> {
    /// Finds the first frame in `region` and returns the walker and that frame's offset.
    pub(crate) fn open(mut src: Source<R>, region: Region) -> io::Result<Option<(Self, u64)>> {
        let limit = region
            .end
            .min(region.start.saturating_add(MAX_LEADING_JUNK));
        let mut pos = region.start;
        while pos + 4 <= limit {
            let w = src.resident(pos, 4)?;
            if w.len() < 4 {
                break;
            }
            // Jump to the next byte that can start a frame or an ID3v2 tag.
            let Some(skip) = w.iter().position(|&b| b == 0xFF || b == b'I') else {
                pos += w.len() as u64;
                continue;
            };
            pos += skip as u64;
            if let Some(n) = id3v2_len(src.window(pos, 10)?) {
                pos = pos.saturating_add(n);
                continue;
            }
            if let Some(h) = FrameHeader::parse(src.window(pos, 4)?) {
                let mut walker = Walker {
                    src,
                    region,
                    template: h,
                    free_base: None,
                    opened: false,
                };
                if h.free_format() {
                    if let Some(base) = walker.find_free_base(pos, &h)? {
                        walker.free_base = Some(base);
                        walker.opened = true;
                        return Ok(Some((walker, pos)));
                    }
                } else if walker.chain(pos, 3)? {
                    walker.opened = true;
                    return Ok(Some((walker, pos)));
                }
                src = walker.src;
            }
            pos += 1;
        }
        Ok(None)
    }

    /// For a free-format first frame: the unpadded length that makes the next frames line up.
    fn find_free_base(&mut self, pos: u64, h: &FrameHeader) -> io::Result<Option<usize>> {
        let pad = h.padding as usize * h.slot_bytes();
        let min = 4 + if h.layer == Layer::III {
            h.side_info_len()
        } else {
            4
        };
        let w = self.src.window(pos, MAX_FREE_FRAME + 4)?.to_vec();
        for d in (min + pad)..w.len().saturating_sub(3) {
            if w[d] != 0xFF {
                continue;
            }
            let Some(n) = FrameHeader::parse(&w[d..]) else {
                continue;
            };
            if !n.same_stream(h) || n.channels() != h.channels() {
                continue;
            }
            let base = d - pad;
            if h.layer == Layer::I && !base.is_multiple_of(4) {
                continue;
            }
            self.free_base = Some(base);
            if self.chain(pos, 3)? {
                return Ok(Some(base));
            }
            self.free_base = None;
        }
        Ok(None)
    }

    /// The frame at `pos` if its header fits the stream and the whole frame is in the region.
    pub(crate) fn frame_at(&mut self, pos: u64) -> io::Result<Option<(FrameHeader, usize)>> {
        if pos + 4 > self.region.end {
            return Ok(None);
        }
        let Some(h) = FrameHeader::parse(self.src.window(pos, 4)?) else {
            return Ok(None);
        };
        if !h.same_stream(&self.template) {
            return Ok(None);
        }
        let len = match (h.frame_len(), self.free_base) {
            (Some(l), _) => l,
            (None, Some(b)) => h.len_with_base(b),
            (None, None) => return Ok(None),
        };
        if len < 4 || pos + len as u64 > self.region.end {
            return Ok(None);
        }
        if h.channels() != self.template.channels()
            && !(self.opened && self.count_confirmed(&h, pos + len as u64)?)
        {
            return Ok(None);
        }
        Ok(Some((h, len)))
    }

    /// Whether what stands at `next`, behind a frame with the header `h`, bears out its channel
    /// count: a header with the same count, the start of the next file, or the end.
    fn count_confirmed(&mut self, h: &FrameHeader, next: u64) -> io::Result<bool> {
        let at = self.after_tags(next)?;
        if at + 4 > self.region.end {
            return Ok(true);
        }
        let behind = FrameHeader::parse(self.src.window(at, 4)?);
        if behind.is_some_and(|n| n.same_stream(h) && n.channels() == h.channels()) {
            return Ok(true);
        }
        self.new_file_at(next)
    }

    /// Whether another file joined on starts at `pos`, where a frame ended: tags stand there
    /// before the next frame, or that frame is a tag frame.
    pub(crate) fn new_file_at(&mut self, pos: u64) -> io::Result<bool> {
        let at = self.after_tags(pos)?;
        if at + 4 > self.region.end {
            return Ok(false);
        }
        let Some(h) = FrameHeader::parse(self.src.window(at, 4)?) else {
            return Ok(false);
        };
        if !h.same_stream(&self.template) {
            return Ok(false);
        }
        if at > pos {
            return Ok(true);
        }
        let frame = self.src.window(at, h.frame_len().unwrap_or(0))?;
        Ok(xing::parse(&h, frame).is_some())
    }

    /// `pos`, or what follows the tags there that end a file: files joined byte to byte have
    /// them between their frames.
    fn after_end_tags(&mut self, mut pos: u64) -> io::Result<u64> {
        for _ in 0..16 {
            let tag = end_tag_len(self.src.window(pos, 32)?);
            match tag {
                Some(n) if pos + n <= self.region.end => pos += n,
                _ => break,
            }
        }
        Ok(pos)
    }

    /// [`Self::after_end_tags`], and past the ID3v2 tag a next file starts with.
    fn after_tags(&mut self, pos: u64) -> io::Result<u64> {
        let pos = self.after_end_tags(pos)?;
        let tag = id3v2_len(self.src.window(pos, 10)?);
        Ok(pos.saturating_add(tag.unwrap_or(0)))
    }

    /// True when a frame is at `pos` and `depth` more follow it back to back (or the stream
    /// ends cleanly first; tags between frames are stepped over).
    pub(crate) fn chain(&mut self, mut pos: u64, depth: usize) -> io::Result<bool> {
        for i in 0..=depth {
            let Some((_, len)) = self.frame_at(pos)? else {
                return Ok(i > 0 && self.ends_cleanly(pos)?);
            };
            pos = self.after_tags(pos + len as u64)?;
            if pos + 4 > self.region.end {
                return Ok(true);
            }
        }
        Ok(true)
    }

    /// Nothing but a tag or less than a header remains at `pos`.
    fn ends_cleanly(&mut self, pos: u64) -> io::Result<bool> {
        if pos + 4 > self.region.end {
            return Ok(true);
        }
        Ok(id3v2_len(self.src.window(pos, 10)?).is_some_and(|n| pos + n >= self.region.end))
    }

    /// The next frame at or after `pos`, the place the previous frame ended.
    pub(crate) fn next_from(&mut self, pos: u64) -> io::Result<Option<Found>> {
        let pos = self.after_end_tags(pos)?;
        if let Some((h, len)) = self.frame_at(pos)? {
            if self.chain(pos, 1)? {
                return Ok(Some(Found {
                    offset: pos,
                    header: h,
                    len,
                    lost: 0,
                }));
            }
            // The next header does not line up: this one may be damaged (a wrong bitrate gives a
            // wrong length). A confirmed frame close behind it means it was.
            let reach = 2 * self.max_len() as u64;
            if let Some(f) = self.resync(pos + 1, pos, Some(pos + reach))? {
                return Ok(Some(f));
            }
            return Ok(Some(Found {
                offset: pos,
                header: h,
                len,
                lost: 0,
            }));
        }
        self.resync(pos, pos, None)
    }

    /// A frame confirmed by the two after it, from `pos` on within a few frames' reach.
    pub(crate) fn confirmed_near(&mut self, pos: u64) -> io::Result<Option<Found>> {
        self.resync(pos, pos, Some(pos + 4 * self.max_len() as u64))
    }

    fn max_len(&self) -> usize {
        match self.free_base {
            Some(b) => b + 4,
            None => MAX_FRAME,
        }
    }

    /// Searches from `from` for a frame confirmed by the two after it; `gap_start` is where the
    /// lost stretch began, for the estimate of lost frames.
    fn resync(
        &mut self,
        from: u64,
        gap_start: u64,
        limit: Option<u64>,
    ) -> io::Result<Option<Found>> {
        let end = limit.unwrap_or(self.region.end).min(self.region.end);
        let mut pos = from;
        let mut tag_bytes = 0u64;
        while pos + 4 <= end {
            let w = self.src.resident(pos, 4)?;
            if w.len() < 4 {
                break;
            }
            let Some(skip) = w.iter().position(|&b| b == 0xFF || b == b'I') else {
                pos += w.len() as u64;
                continue;
            };
            pos += skip as u64;
            if let Some(n) = id3v2_len(self.src.window(pos, 10)?) {
                // A tag between two streams: not audio, not lost.
                pos = pos.saturating_add(n);
                tag_bytes = tag_bytes.saturating_add(n);
                continue;
            }
            if let Some((h, len)) = self.frame_at(pos)? {
                if self.chain(pos, 2)? {
                    let gap = (pos - gap_start).saturating_sub(tag_bytes);
                    let rate_cap =
                        MAX_GAP_SECONDS * h.sample_rate as u64 / h.samples_per_frame() as u64;
                    let lost = ((gap + len as u64 / 2) / len as u64).min(rate_cap);
                    return Ok(Some(Found {
                        offset: pos,
                        header: h,
                        len,
                        lost,
                    }));
                }
            }
            pos += 1;
        }
        Ok(None)
    }
}
