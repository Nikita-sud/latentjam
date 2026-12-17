// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Opens queue rows for the session: the app's decoders, converted to the session's format
//! through a [`Chain`], so the next track of a gapless join goes through the same resampler.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use lj_core::{Decoder, DecoderFactory, Error, PcmFormat, Result};
use lj_playback::model::TrackDescriptor;
use lj_playback::session::{OpenedSource, SourceOpener};
use lj_playback::source::DecoderPump;

use crate::chain::{Chain, SegmentReader, WeakChain};

/// The app's decoders as the session's [`SourceOpener`].
pub struct AppOpener {
    factory: Arc<dyn DecoderFactory + Sync>,
    format: PcmFormat,
    ring_frames: usize,
    /// The opener's names for the tracks it opened ([`OpenedSource::link`]): their chain and their
    /// place in it. Entries of chains that are gone are dropped at the next open.
    links: HashMap<u64, (WeakChain, u64)>,
    next_link: u64,
}

impl AppOpener {
    /// Opens files with `factory` and delivers `format`, with `ring_frames` frames decoded ahead.
    pub fn new(
        factory: Arc<dyn DecoderFactory + Sync>,
        format: PcmFormat,
        ring_frames: usize,
    ) -> AppOpener {
        AppOpener {
            factory,
            format,
            ring_frames,
            links: HashMap::new(),
            next_link: 1,
        }
    }

    fn decoder(&self, track: &TrackDescriptor) -> Result<Box<dyn Decoder>> {
        let path = track
            .audio_uri
            .as_deref()
            .ok_or_else(|| Error::Unsupported("the track has no file".into()))?;
        self.factory.open(Path::new(path))
    }

    fn opened(
        &mut self,
        reader: SegmentReader,
        duration_ms: Option<i64>,
        start_ms: i64,
    ) -> Result<OpenedSource> {
        let (chain, segment) = reader.chain();
        let (mut pump, source) =
            DecoderPump::with_producer(Box::new(reader), self.format, self.ring_frames)?;
        // The first block now, so the renderer has sound as soon as the track is handed over.
        pump.pump();
        self.links.retain(|_, (chain, _)| chain.upgrade().is_some());
        let link = self.next_link;
        self.next_link += 1;
        self.links.insert(link, (chain.downgrade(), segment));
        Ok(OpenedSource {
            source: Box::new(source),
            pump: Some(pump),
            duration_ms,
            start_ms,
            link: Some(link),
        })
    }
}

fn duration_of(decoder: &dyn Decoder, track: &TrackDescriptor) -> Option<i64> {
    decoder
        .duration_ms()
        .map(|ms| ms.min(i64::MAX as u64) as i64)
        .or(track.duration_ms)
}

impl SourceOpener for AppOpener {
    fn open(&mut self, track: &TrackDescriptor, start_ms: i64) -> Result<OpenedSource> {
        let mut decoder = self.decoder(track)?;
        let duration_ms = duration_of(decoder.as_ref(), track);
        let start_ms = if start_ms > 0 {
            decoder.seek(start_ms as u64)?.min(i64::MAX as u64) as i64
        } else {
            0
        };
        let chain = Chain::with_layout(decoder.format(), decoder.channel_layout(), self.format)?;
        let reader = chain.attach(decoder);
        self.opened(reader, duration_ms, start_ms)
    }

    fn open_after(&mut self, track: &TrackDescriptor, link: u64) -> Result<OpenedSource> {
        let decoder = self.decoder(track)?;
        let duration_ms = duration_of(decoder.as_ref(), track);
        let joined = self
            .links
            .get(&link)
            .and_then(|(chain, segment)| Some((chain.upgrade()?, *segment)))
            .filter(|(chain, segment)| {
                chain.can_join(*segment, decoder.format(), decoder.channel_layout())
            })
            .map(|(chain, _)| chain);
        let chain: Chain = match joined {
            Some(chain) => chain,
            None => Chain::with_layout(decoder.format(), decoder.channel_layout(), self.format)?,
        };
        let reader = chain.attach(decoder);
        self.opened(reader, duration_ms, 0)
    }
}

/// The format of `track`'s file, without reading its audio (for choosing the device's format).
pub fn probe_format(factory: &dyn DecoderFactory, track: &TrackDescriptor) -> Option<PcmFormat> {
    let path = track.audio_uri.as_deref()?;
    factory.open(Path::new(path)).ok().map(|d| d.format())
}
