// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Opens queue rows for the session: the app's decoders, converted to the session's format
//! through a [`Chain`], so the next track of a gapless join goes through the same resampler.
//!
//! The track to follow the one that plays is opened on a thread of its own, there for that one
//! open: a disk that has to spin up, or a share that no longer answers, would else hold up the
//! thread that feeds the current one. One file at a time is opened so. One that never comes back
//! is given up after a while ([`WANTED_FOR`], [`UNWANTED_FOR`]) and its thread left to itself.

use std::collections::HashMap;
use std::path::Path;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::Arc;
use std::time::Duration;

use lj_core::{ChannelLayout, Decoder, DecoderFactory, Error, PcmFormat, Result, SeekWarmup, Wake};
use lj_playback::model::TrackDescriptor;
use lj_playback::session::{OpenedSource, SourceOpener};
use lj_playback::source::{DecoderPump, RingSource};

use crate::chain::{Chain, WeakChain};

/// How long the track to follow may take to open before the row after it is tried. A disk spins up
/// in some seconds; a long MP3 file without a frame count is read whole, on a slow share for much
/// of a minute. Doubled for every open given up that has not come back: a drive that is gone gets
/// ever fewer threads. Not with nothing to hear, though: then the next row has its turn sooner.
const WANTED_FOR: Duration = Duration::from_secs(60);
/// How long one that is no longer wanted may hold up the one that is; and how long one may keep
/// the player silent once another open has been given up.
const UNWANTED_FOR: Duration = Duration::from_secs(10);
/// With this many opens that never came back the silence no longer hurries the next one: a long
/// queue on a drive that is gone would else leave a thread behind every few seconds.
const MANY_LOST: usize = 32;
/// The most one step of time counts for: a longer one is a computer that slept, or a player at
/// rest, which nobody asks for the time.
const LONGEST_STEP: Duration = Duration::from_secs(1);

/// The app's decoders as the session's [`SourceOpener`].
pub struct AppOpener {
    factory: Arc<dyn DecoderFactory + Sync>,
    format: PcmFormat,
    ring_frames: usize,
    /// The opener's names for the tracks it opened ([`OpenedSource::link`]): their chain and their
    /// place in it. Entries of chains that are gone are dropped at the next open.
    links: HashMap<u64, (WeakChain, u64)>,
    next_link: u64,
    /// Tells the player's thread that a file is open.
    wake: Option<Wake>,
    under_way: Option<UnderWay>,
    /// Asked for while another file was being opened.
    waiting: Option<Order>,
    /// The opens given up that have not come back.
    lost: Vec<Lost>,
}

struct Lost {
    answer: Receiver<Result<Ahead>>,
    /// The file, when it had all the time there is for one that is wanted: it is not asked for
    /// again until that open comes back.
    file: Option<String>,
}

/// A track to be opened ahead: the number it was asked for under, and the source it is joined onto.
struct Order {
    request: u64,
    track: TrackDescriptor,
    after: Option<u64>,
}

/// The open going on now.
struct UnderWay {
    request: u64,
    after: Option<u64>,
    answer: Receiver<Result<Ahead>>,
    file: Option<String>,
    ran: Duration,
    /// How long of it nothing has been heard.
    silent: Duration,
    wanted: bool,
}

/// What the opening thread gives.
enum Ahead {
    /// Of the kind the track before it is: it can go through the same chain.
    Joins(Box<dyn Decoder>, Option<i64>),
    Alone(Converted),
}

/// A track being converted, the start of it already in its ring.
struct Converted {
    source: RingSource,
    pump: DecoderPump,
    chain: WeakChain,
    segment: u64,
    duration_ms: Option<i64>,
    start_ms: i64,
}

/// Queues `decoder` into `chain` and makes its first sound, so the renderer has some as soon as
/// the track is handed over.
fn convert(
    chain: &Chain,
    decoder: Box<dyn Decoder>,
    (format, ring_frames): (PcmFormat, usize),
    duration_ms: Option<i64>,
    start_ms: i64,
) -> Result<Converted> {
    let reader = chain.attach(decoder);
    let (_, segment) = reader.chain();
    let (mut pump, source) = DecoderPump::with_producer(Box::new(reader), format, ring_frames)?;
    pump.pump();
    Ok(Converted {
        source,
        pump,
        chain: chain.downgrade(),
        segment,
        duration_ms,
        start_ms,
    })
}

/// A chain of its own for the tracks `decoder` is the first of.
fn chain_for(decoder: &dyn Decoder, format: PcmFormat) -> Result<Chain> {
    Chain::with_layout(decoder.format(), decoder.channel_layout(), format)
}

fn decoder_of(factory: &dyn DecoderFactory, track: &TrackDescriptor) -> Result<Box<dyn Decoder>> {
    let path = track
        .audio_uri
        .as_deref()
        .ok_or_else(|| Error::Unsupported("the track has no file".into()))?;
    let mut decoder = factory.open(Path::new(path))?;
    decoder.set_seek_warmup(SeekWarmup::Full);
    Ok(decoder)
}

/// Opens `track`, on any thread. `joins`: what it has to be like to go on in the chain of the
/// track before it.
fn open_ahead(
    factory: &dyn DecoderFactory,
    track: &TrackDescriptor,
    joins: Option<(PcmFormat, ChannelLayout)>,
    to: (PcmFormat, usize),
) -> Result<Ahead> {
    let decoder = decoder_of(factory, track)?;
    let duration_ms = duration_of(decoder.as_ref(), track);
    if joins == Some((decoder.format(), decoder.channel_layout())) {
        return Ok(Ahead::Joins(Box::new(Begun::new(decoder)), duration_ms));
    }
    let chain = chain_for(decoder.as_ref(), to.0)?;
    convert(&chain, decoder, to, duration_ms, 0).map(Ahead::Alone)
}

/// A decoder whose first block has been read.
struct Begun {
    decoder: Box<dyn Decoder>,
    first: Option<Result<usize>>,
    block: Vec<f32>,
}

impl Begun {
    fn new(mut decoder: Box<dyn Decoder>) -> Begun {
        let mut block = Vec::new();
        let first = Some(decoder.read(&mut block));
        Begun {
            decoder,
            first,
            block,
        }
    }
}

impl Decoder for Begun {
    fn format(&self) -> PcmFormat {
        self.decoder.format()
    }
    fn duration_ms(&self) -> Option<u64> {
        self.decoder.duration_ms()
    }
    fn read(&mut self, out: &mut Vec<f32>) -> Result<usize> {
        match self.first.take() {
            Some(first) => {
                *out = std::mem::take(&mut self.block);
                first
            }
            None => self.decoder.read(out),
        }
    }
    fn seek(&mut self, ms: u64) -> Result<u64> {
        self.first = None;
        self.decoder.seek(ms)
    }
    fn channel_layout(&self) -> ChannelLayout {
        self.decoder.channel_layout()
    }
    fn set_seek_warmup(&mut self, warmup: SeekWarmup) {
        self.decoder.set_seek_warmup(warmup);
    }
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
            wake: None,
            under_way: None,
            waiting: None,
            lost: Vec::new(),
        }
    }

    /// From now on the track to follow is opened on a thread of its own, which calls `wake` when
    /// it is done. Without a wake there is nobody to tell, and it is opened where it is asked for.
    pub fn set_wake(&mut self, wake: Wake) {
        self.wake = Some(wake);
    }

    /// `step` has passed since the last call, for the limits on an open that does not come back.
    /// `silent`: the song before has run out, and all wait for it.
    pub fn time_passed(&mut self, step: Duration, silent: bool) {
        if let Some(open) = self.under_way.as_mut() {
            let step = step.min(LONGEST_STEP);
            open.ran += step;
            if silent {
                open.silent += step;
            }
        }
    }

    /// The opens that came back after they were given up: their files are closed here.
    fn forget_returned(&mut self) {
        self.lost
            .retain(|lost| matches!(lost.answer.try_recv(), Err(TryRecvError::Empty)));
    }

    fn opened(&mut self, converted: Converted) -> OpenedSource {
        self.links.retain(|_, (chain, _)| chain.upgrade().is_some());
        let link = self.next_link;
        self.next_link += 1;
        self.links
            .insert(link, (converted.chain, converted.segment));
        OpenedSource {
            source: Box::new(converted.source),
            pump: Some(converted.pump),
            duration_ms: converted.duration_ms,
            start_ms: converted.start_ms,
            link: Some(link),
        }
    }

    /// `decoder` behind the source `after`: in its chain if it can still join that one.
    fn joined(
        &mut self,
        decoder: Box<dyn Decoder>,
        duration_ms: Option<i64>,
        after: Option<u64>,
    ) -> Result<OpenedSource> {
        let joined = after
            .and_then(|link| self.links.get(&link))
            .and_then(|(chain, segment)| Some((chain.upgrade()?, *segment)))
            .filter(|(chain, segment)| {
                chain.can_join(*segment, decoder.format(), decoder.channel_layout())
            })
            .map(|(chain, _)| chain);
        let chain: Chain = match joined {
            Some(chain) => chain,
            None => chain_for(decoder.as_ref(), self.format)?,
        };
        let to = (self.format, self.ring_frames);
        let converted = convert(&chain, decoder, to, duration_ms, 0)?;
        Ok(self.opened(converted))
    }

    /// Opens the file on a thread of its own; when there can be none, here.
    fn start(&mut self, order: Order, wake: Wake) -> Option<Result<OpenedSource>> {
        self.forget_returned();
        let file = order.track.audio_uri.clone();
        if file.is_some() && self.lost.iter().any(|lost| lost.file == file) {
            return Some(Err(given_up()));
        }
        let joins = order.after.and_then(|link| self.links.get(&link));
        let joins = joins.and_then(|(chain, _)| chain.upgrade());
        let joins = joins.map(|chain| chain.takes());
        let (tell, answer) = mpsc::channel();
        let (factory, track) = (self.factory.clone(), order.track.clone());
        let to = (self.format, self.ring_frames);
        let thread = std::thread::Builder::new()
            .name("next-song".into())
            .spawn(move || {
                // Without the player nobody listens any more.
                if tell
                    .send(open_ahead(factory.as_ref(), &track, joins, to))
                    .is_ok()
                {
                    wake();
                }
            });
        if thread.is_err() {
            return Some(self.open_here(&order.track, order.after));
        }
        self.under_way = Some(UnderWay {
            request: order.request,
            after: order.after,
            answer,
            file,
            ran: Duration::ZERO,
            silent: Duration::ZERO,
            wanted: true,
        });
        None
    }

    fn open_here(&mut self, track: &TrackDescriptor, after: Option<u64>) -> Result<OpenedSource> {
        match after {
            Some(link) => self.open_after(track, link),
            None => self.open(track, 0),
        }
    }
}

fn given_up() -> Error {
    Error::Io(std::io::ErrorKind::TimedOut.into())
}

fn duration_of(decoder: &dyn Decoder, track: &TrackDescriptor) -> Option<i64> {
    decoder
        .duration_ms()
        .map(|ms| ms.min(i64::MAX as u64) as i64)
        .or(track.duration_ms)
}

impl SourceOpener for AppOpener {
    fn open(&mut self, track: &TrackDescriptor, start_ms: i64) -> Result<OpenedSource> {
        let mut decoder = decoder_of(self.factory.as_ref(), track)?;
        let duration_ms = duration_of(decoder.as_ref(), track);
        let start_ms = if start_ms > 0 {
            decoder.seek(start_ms as u64)?.min(i64::MAX as u64) as i64
        } else {
            0
        };
        let chain = chain_for(decoder.as_ref(), self.format)?;
        let to = (self.format, self.ring_frames);
        let converted = convert(&chain, decoder, to, duration_ms, start_ms)?;
        Ok(self.opened(converted))
    }

    fn open_after(&mut self, track: &TrackDescriptor, link: u64) -> Result<OpenedSource> {
        let decoder = decoder_of(self.factory.as_ref(), track)?;
        let duration_ms = duration_of(decoder.as_ref(), track);
        self.joined(decoder, duration_ms, Some(link))
    }

    fn open_ahead(
        &mut self,
        request: u64,
        track: &TrackDescriptor,
        after: Option<u64>,
    ) -> Option<Result<OpenedSource>> {
        let Some(wake) = self.wake.clone() else {
            return Some(self.open_here(track, after));
        };
        let order = Order {
            request,
            track: track.clone(),
            after,
        };
        if let Some(open) = self.under_way.as_mut() {
            open.wanted = false;
            self.waiting = Some(order);
            return None;
        }
        self.start(order, wake)
    }

    fn opened_ahead(&mut self) -> Option<(u64, Result<OpenedSource>)> {
        self.forget_returned();
        let answer = match self.under_way.as_ref()?.answer.try_recv() {
            Ok(answer) => Some(answer),
            Err(TryRecvError::Disconnected) => {
                Some(Err(Error::Decode("the file could not be opened".into())))
            }
            Err(TryRecvError::Empty) => None,
        };
        let open = self.under_way.take()?;
        if answer.is_none() {
            let limit = match open.wanted {
                true => WANTED_FOR * (1 << self.lost.len().min(6)),
                false => UNWANTED_FOR,
            };
            let held_up = open.wanted
                && (1..MANY_LOST).contains(&self.lost.len())
                && open.silent >= UNWANTED_FOR;
            if open.ran < limit && !held_up {
                self.under_way = Some(open);
                return None;
            }
            self.lost.push(Lost {
                answer: open.answer,
                file: open.file.filter(|_| open.wanted),
            });
        }
        if open.wanted {
            let opened = match answer.unwrap_or_else(|| Err(given_up())) {
                Ok(Ahead::Alone(converted)) => Ok(self.opened(converted)),
                Ok(Ahead::Joins(decoder, duration_ms)) => {
                    self.joined(decoder, duration_ms, open.after)
                }
                Err(error) => Err(error),
            };
            return Some((open.request, opened));
        }
        let (order, wake) = (self.waiting.take()?, self.wake.clone()?);
        let request = order.request;
        Some((request, self.start(order, wake)?))
    }

    fn forget_ahead(&mut self) {
        self.waiting = None;
        if let Some(open) = self.under_way.as_mut() {
            open.wanted = false;
        }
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
