// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
//
// Same code as lj-codec-vorbis/src/oggin.rs (LatentJam's own); kept as a copy because this crate
// may depend only on lj-core and lj-codecs.

//! Packets of one logical stream within one link of a (possibly chained or multiplexed) Ogg
//! file, on top of `lj_codecs::ogg::PageReader` (which finds and CRC-checks pages).
//!
//! `lj_codecs::ogg::PacketReader` is not used because it stops at the first link and does not
//! say which packet ended an end-of-stream page; Opus needs both too.

use std::collections::VecDeque;
use std::io::{Read, Seek};

use lj_codecs::ogg::{Page, PageReader, MAX_PACKET, NO_GRANULE};
use lj_core::Result;

/// One reassembled packet.
#[derive(Debug, Clone, Default)]
pub(crate) struct Pkt {
    pub data: Vec<u8>,
    /// The page's granule position when this is the last packet finished on its page.
    pub granule: Option<i64>,
    /// The last packet finished on an end-of-stream page.
    pub eos: bool,
    /// Packets were lost right before this one.
    pub after_gap: bool,
    /// Offset of the page on which the packet started.
    pub start_page: u64,
}

pub(crate) struct OggIn<R> {
    pages: PageReader<R>,
    page: Page,
    serial: u32,
    /// Pages at or past this offset belong to a later link.
    end: u64,
    partial: Vec<u8>,
    partial_start: u64,
    in_packet: bool,
    expect_seq: Option<u32>,
    queue: VecDeque<Pkt>,
    ended: bool,
    gap_pending: bool,
}

/// A granule position, or `None` for "no packet ends here" and for values past `i64::MAX`.
pub(crate) fn granule_of(g: u64) -> Option<i64> {
    if g == NO_GRANULE {
        None
    } else {
        i64::try_from(g).ok()
    }
}

impl<R: Read + Seek> OggIn<R> {
    pub(crate) fn new(pages: PageReader<R>) -> Self {
        OggIn {
            pages,
            page: Page::default(),
            serial: 0,
            end: u64::MAX,
            partial: Vec::new(),
            partial_start: 0,
            in_packet: false,
            expect_seq: None,
            queue: VecDeque::new(),
            ended: true,
            gap_pending: false,
        }
    }

    pub(crate) fn pages(&mut self) -> &mut PageReader<R> {
        &mut self.pages
    }

    /// Follows `serial` from byte `offset` (a page start) up to byte `end`. A packet continued
    /// from before `offset` is dropped without counting as a loss.
    pub(crate) fn start(&mut self, serial: u32, offset: u64, end: u64) -> Result<()> {
        self.serial = serial;
        self.end = end;
        self.pages.seek_to(offset)?;
        self.partial.clear();
        self.in_packet = false;
        self.queue.clear();
        self.expect_seq = None;
        self.ended = false;
        self.gap_pending = false;
        Ok(())
    }

    fn mark_lost(&mut self) {
        self.gap_pending = true;
    }

    fn process_page(&mut self) {
        let mid_stream = self.expect_seq.is_some();
        if let Some(seq) = self.expect_seq {
            if self.page.sequence != seq {
                self.mark_lost();
                self.partial.clear();
                self.in_packet = false;
            }
        }
        self.expect_seq = Some(self.page.sequence.wrapping_add(1));
        let before = self.queue.len();
        if !self.page.continued() && self.in_packet {
            // The previous packet never finished.
            self.mark_lost();
            self.partial.clear();
            self.in_packet = false;
        }
        // A continued page without the packet's start: skip to the first packet start. Right
        // after a seek this is expected; mid-stream it means lost data.
        let mut skipping = self.page.continued() && !self.in_packet;
        if skipping && mid_stream && !self.gap_pending {
            self.mark_lost();
        }
        let body = std::mem::take(&mut self.page.body);
        let mut pos = 0usize;
        for i in 0..self.page.lacing.len() {
            let l = self.page.lacing[i] as usize;
            let seg = body.get(pos..pos + l).unwrap_or(&[]);
            pos += l;
            if !skipping {
                if self.partial.len() + seg.len() > MAX_PACKET {
                    self.mark_lost();
                    self.partial.clear();
                    self.in_packet = false;
                    skipping = true;
                } else {
                    if !self.in_packet {
                        self.partial_start = self.page.offset;
                    }
                    self.partial.extend_from_slice(seg);
                    self.in_packet = true;
                }
            }
            if l < 255 {
                if !skipping {
                    let data = std::mem::take(&mut self.partial);
                    let after_gap = std::mem::take(&mut self.gap_pending);
                    self.queue.push_back(Pkt {
                        data,
                        granule: None,
                        eos: false,
                        after_gap,
                        start_page: self.partial_start,
                    });
                }
                skipping = false;
                self.in_packet = false;
            }
        }
        self.page.body = body;
        if self.queue.len() > before {
            if let Some(last) = self.queue.back_mut() {
                last.granule = granule_of(self.page.granule);
                last.eos = self.page.eos();
            }
        }
        if self.page.eos() {
            self.ended = true;
        }
    }

    /// The next packet of the stream in this link, or `None` at its end.
    pub(crate) fn next_packet(&mut self) -> Result<Option<Pkt>> {
        loop {
            if let Some(p) = self.queue.pop_front() {
                return Ok(Some(p));
            }
            if self.ended {
                return Ok(None);
            }
            if !self.pages.next_page(&mut self.page)? || self.page.offset >= self.end {
                if self.in_packet {
                    self.mark_lost();
                }
                self.ended = true;
                continue;
            }
            if self.page.serial != self.serial {
                continue;
            }
            if self.page.bos() && self.expect_seq.is_some() {
                // The serial starting again is a new link.
                self.ended = true;
                continue;
            }
            self.process_page();
        }
    }
}
