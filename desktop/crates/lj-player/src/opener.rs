// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Opens queue rows for the session: the app's decoders, converted to the session's format
//! through a [`Chain`], so the next track of a gapless join goes through the same resampler.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use lj_core::{Decoder, DecoderFactory, Error, PcmFormat, Result, SeekWarmup};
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
        let mut decoder = self.factory.open(Path::new(path))?;
        decoder.set_seek_warmup(SeekWarmup::Full);
        Ok(decoder)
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

#[cfg(test)]
mod tests {
    use super::*;
    use lj_codec_aac::testenc;

    /// A track opened in its middle, which is what a seek is, starts in stereo although the
    /// file's last parametric stereo header lies well before that place.
    #[test]
    fn a_seek_in_he_aac_v2_starts_in_stereo() {
        let path = std::env::temp_dir().join(format!("lj-opener-{}.aac", std::process::id()));
        std::fs::write(&path, testenc::adts(&testenc::stream(120, 5, Some(50)))).unwrap();
        let format = PcmFormat {
            sample_rate: 44_100,
            channels: 2,
        };
        let mut opener = AppOpener::new(Arc::new(lj_audio::AppDecoders), format, 8_192);
        let mut track = TrackDescriptor::titled("a", "a");
        track.audio_uri = Some(path.to_string_lossy().into_owned());
        // Packet 86 of 2048 frames; the header is in packet 50.
        let opened = opener.open(&track, 4_000);
        let _ = std::fs::remove_file(&path);
        let mut opened = opened.unwrap();
        assert_eq!(opened.start_ms, 4_000);
        let mut out = vec![0.0; 2 * 1_000];
        assert_eq!(opened.source.read(&mut out), out.len());
        assert!(out.chunks(2).any(|c| c[0] != c[1]), "mono after the seek");
    }
}
