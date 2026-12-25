// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The system's "Now Playing" panel and the media keys (keyboard, headphones, Control Centre).
//!
//! macOS routes the media keys to the app that last published "Now Playing" information and
//! declared itself playing, so both halves live here: [`MPNowPlayingInfoCenter`] for what is shown
//! and [`MPRemoteCommandCenter`] for the buttons.
//!
//! The system calls the button handlers on the main thread, so the process must run the main run
//! loop (the window toolkit does). Publishing may happen from any thread.

use std::ptr::NonNull;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use block2::RcBlock;
use lj_core::{Artwork, MediaButton, MediaControls, NowPlaying};
use objc2::encode::{Encode, Encoding};
use objc2::rc::{autoreleasepool, Allocated, Retained};
use objc2::runtime::AnyObject;
use objc2::{class, msg_send};
use objc2_foundation::{NSDictionary, NSNumber, NSString};
use objc2_media_player::{
    MPChangePlaybackPositionCommandEvent, MPMediaItemPropertyAlbumTitle, MPMediaItemPropertyArtist,
    MPMediaItemPropertyArtwork, MPMediaItemPropertyPlaybackDuration, MPMediaItemPropertyTitle,
    MPNowPlayingInfoCenter, MPNowPlayingInfoPropertyElapsedPlaybackTime,
    MPNowPlayingInfoPropertyPlaybackRate, MPNowPlayingPlaybackState, MPRemoteCommand,
    MPRemoteCommandCenter, MPRemoteCommandEvent, MPRemoteCommandHandlerStatus,
};

/// The system extrapolates the position from the last published one and the playback rate, so a
/// position is published again only when it is further than this from where the system already
/// thinks the track is (a seek, a stall).
const POSITION_SLACK_MS: u64 = 1500;

type Handler = Arc<Mutex<Option<Box<dyn Fn(MediaButton) + Send>>>>;

/// "Now Playing" and the media keys of this Mac.
pub struct SystemMediaControls {
    handler: Handler,
    buttons_registered: bool,
    published: Option<(NowPlaying, Instant)>,
    cover: Option<Cover>,
}

/// The playing track's cover as the system wants it (an `MPMediaItemArtwork`).
struct Cover(Retained<AnyObject>);

// SAFETY: the artwork object and the image inside it are never changed after `cover_from` made
// them; they are only handed to the info centre, which may ask for the image from any thread, as
// the framework's contract for the request handler already allows.
unsafe impl Send for Cover {}

/// `CGSize`, spelled out here so the crate does not need the geometry bindings for one struct.
#[repr(C)]
#[derive(Clone, Copy)]
struct Size {
    width: f64,
    height: f64,
}

// SAFETY: the same layout and name as `CGSize` on 64-bit macOS: two doubles.
unsafe impl Encode for Size {
    const ENCODING: Encoding = Encoding::Struct("CGSize", &[f64::ENCODING, f64::ENCODING]);
}

/// The cover for the system from a picture file's bytes. `None` when the system cannot read the
/// picture.
fn cover_from(artwork: &Artwork) -> Option<Cover> {
    // SAFETY: `dataWithBytes:length:` copies the bytes; `initWithData:` returns nil for data that
    // is not a picture; `size` returns a CGSize; the handler block returns the image it keeps
    // alive, which is what `initWithBoundsSize:requestHandler:` asks of it.
    unsafe {
        let data: Retained<AnyObject> = msg_send![
            class!(NSData),
            dataWithBytes: artwork.bytes.as_ptr().cast::<std::ffi::c_void>(),
            length: artwork.bytes.len(),
        ];
        let image: Allocated<AnyObject> = msg_send![class!(NSImage), alloc];
        let image: Option<Retained<AnyObject>> = msg_send![image, initWithData: &*data];
        let image = image?;
        let size: Size = msg_send![&*image, size];
        if !(size.width > 0.0 && size.height > 0.0) {
            return None;
        }
        let handler = RcBlock::new(move |_wanted: Size| -> *mut AnyObject {
            Retained::as_ptr(&image).cast_mut()
        });
        let cover: Allocated<AnyObject> = msg_send![class!(MPMediaItemArtwork), alloc];
        let cover: Option<Retained<AnyObject>> =
            msg_send![cover, initWithBoundsSize: size, requestHandler: &*handler];
        cover.map(Cover)
    }
}

impl SystemMediaControls {
    pub fn new() -> Self {
        Self {
            handler: Arc::new(Mutex::new(None)),
            buttons_registered: false,
            published: None,
            cover: None,
        }
    }

    fn register_buttons(&mut self) {
        // SAFETY: plain property reads on the shared command centre; the blocks own everything
        // they capture and the command centre keeps the target objects it returns alive.
        unsafe {
            let center = MPRemoteCommandCenter::sharedCommandCenter();
            self.add(&center.playCommand(), |_| Some(MediaButton::Play));
            self.add(&center.pauseCommand(), |_| Some(MediaButton::Pause));
            self.add(&center.togglePlayPauseCommand(), |_| {
                Some(MediaButton::Toggle)
            });
            self.add(&center.nextTrackCommand(), |_| Some(MediaButton::Next));
            self.add(&center.previousTrackCommand(), |_| {
                Some(MediaButton::Previous)
            });
            self.add(&center.stopCommand(), |_| Some(MediaButton::Stop));
            // The scrubber in the "Now Playing" panel. This command's events are always of the
            // position subclass.
            self.add(&center.changePlaybackPositionCommand(), |event| {
                let event = event.cast::<MPChangePlaybackPositionCommandEvent>();
                seconds_to_ms(event.as_ref().positionTime()).map(MediaButton::SeekTo)
            });
        }
        self.buttons_registered = true;
    }

    /// # Safety
    /// `to_button` receives the event the system passed to the handler of `command`.
    unsafe fn add(
        &self,
        command: &MPRemoteCommand,
        to_button: impl Fn(NonNull<MPRemoteCommandEvent>) -> Option<MediaButton> + 'static,
    ) {
        let handler = Arc::clone(&self.handler);
        let block = RcBlock::new(move |event: NonNull<MPRemoteCommandEvent>| {
            let Some(button) = to_button(event) else {
                return MPRemoteCommandHandlerStatus::CommandFailed;
            };
            match handler.lock() {
                Ok(guard) => match guard.as_ref() {
                    Some(f) => {
                        f(button);
                        MPRemoteCommandHandlerStatus::Success
                    }
                    None => MPRemoteCommandHandlerStatus::NoActionableNowPlayingItem,
                },
                Err(_) => MPRemoteCommandHandlerStatus::CommandFailed,
            }
        });
        command.setEnabled(true);
        let _target = command.addTargetWithHandler(&block);
    }
}

impl SystemMediaControls {
    fn publish(&mut self, now: Option<&NowPlaying>, at: Instant) {
        // With a pool of its own, as `set_artwork`: the player's thread has none, and what the
        // frameworks leave to one would stay for as long as the program runs.
        // SAFETY: the dictionary holds only the value types the documented keys expect (strings,
        // numbers and the artwork object), and the centre copies it.
        autoreleasepool(|_| unsafe {
            let center = MPNowPlayingInfoCenter::defaultCenter();
            match now {
                Some(now) => {
                    let cover = self.cover.as_ref().map(|c| &*c.0);
                    center.setNowPlayingInfo(Some(&info_dictionary(now, cover)));
                    center.setPlaybackState(if now.playing {
                        MPNowPlayingPlaybackState::Playing
                    } else {
                        MPNowPlayingPlaybackState::Paused
                    });
                }
                None => {
                    center.setNowPlayingInfo(None);
                    center.setPlaybackState(MPNowPlayingPlaybackState::Stopped);
                }
            }
        });
        self.published = now.map(|n| (n.clone(), at));
    }
}

impl Default for SystemMediaControls {
    fn default() -> Self {
        Self::new()
    }
}

impl MediaControls for SystemMediaControls {
    fn set_now_playing(&mut self, now: Option<&NowPlaying>) {
        let at = Instant::now();
        let previous = self
            .published
            .as_ref()
            .map(|(p, t)| (p, elapsed_ms(*t, at)));
        if !needs_publishing(previous, now) {
            return;
        }
        self.publish(now, at);
    }

    fn set_artwork(&mut self, artwork: Option<Artwork>) {
        self.cover = autoreleasepool(|_| artwork.as_ref().and_then(cover_from));
        // The cover of a track comes after the track itself was published (it is read from the
        // file in the background), so what the system shows is published again with it, at the
        // position the track has reached by now.
        if let Some((mut shown, since)) = self.published.clone() {
            let at = Instant::now();
            if shown.playing {
                shown.position_ms = shown.position_ms.saturating_add(elapsed_ms(since, at));
            }
            self.publish(Some(&shown), at);
        }
    }

    fn set_button_handler(&mut self, handler: Box<dyn Fn(MediaButton) + Send>) {
        if let Ok(mut slot) = self.handler.lock() {
            *slot = Some(handler);
        }
        if !self.buttons_registered {
            self.register_buttons();
        }
    }
}

/// # Safety
/// Reads the framework's key constants; nothing else.
unsafe fn info_dictionary(
    now: &NowPlaying,
    cover: Option<&AnyObject>,
) -> Retained<NSDictionary<NSString, AnyObject>> {
    let title = NSString::from_str(&now.title);
    let artist = NSString::from_str(&now.artist);
    let album = NSString::from_str(&now.album);
    let duration = NSNumber::new_f64(now.duration_ms as f64 / 1000.0);
    let position = NSNumber::new_f64(now.position_ms as f64 / 1000.0);
    let rate = NSNumber::new_f64(if now.playing { 1.0 } else { 0.0 });

    let mut keys: Vec<&NSString> = Vec::with_capacity(7);
    let mut values: Vec<&AnyObject> = Vec::with_capacity(7);
    let mut put = |key: &'static NSString, value: &'_ AnyObject| {
        // The borrow of `value` lasts as long as the locals above.
        keys.push(key);
        values.push(unsafe { &*(value as *const AnyObject) });
    };
    put(MPMediaItemPropertyTitle, &title);
    if !now.artist.is_empty() {
        put(MPMediaItemPropertyArtist, &artist);
    }
    if !now.album.is_empty() {
        put(MPMediaItemPropertyAlbumTitle, &album);
    }
    if now.duration_ms > 0 {
        put(MPMediaItemPropertyPlaybackDuration, &duration);
    }
    put(MPNowPlayingInfoPropertyElapsedPlaybackTime, &position);
    put(MPNowPlayingInfoPropertyPlaybackRate, &rate);
    if let Some(cover) = cover {
        put(MPMediaItemPropertyArtwork, cover);
    }
    NSDictionary::from_slices(&keys, &values)
}

fn elapsed_ms(from: Instant, to: Instant) -> u64 {
    u64::try_from(to.saturating_duration_since(from).as_millis()).unwrap_or(u64::MAX)
}

/// A position from the system's scrubber, in whole milliseconds. `None` for values that are not a
/// position (negative, not a number).
fn seconds_to_ms(seconds: f64) -> Option<u64> {
    if !seconds.is_finite() || seconds < 0.0 {
        return None;
    }
    let ms = (seconds * 1000.0).round();
    (ms <= u64::MAX as f64).then_some(ms as u64)
}

/// Whether `now` differs from what the system already shows. `previous` is the last published
/// state with the time that has passed since.
fn needs_publishing(previous: Option<(&NowPlaying, u64)>, now: Option<&NowPlaying>) -> bool {
    let (Some((old, since_ms)), Some(now)) = (previous, now) else {
        return previous.is_some() || now.is_some();
    };
    if old.title != now.title
        || old.artist != now.artist
        || old.album != now.album
        || old.duration_ms != now.duration_ms
        || old.playing != now.playing
    {
        return true;
    }
    if !old.playing {
        // At rest only a seek moves the position, however short.
        return old.position_ms != now.position_ms;
    }
    let expected = old.position_ms.saturating_add(since_ms);
    expected.abs_diff(now.position_ms) > POSITION_SLACK_MS
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(position_ms: u64, playing: bool) -> NowPlaying {
        NowPlaying {
            title: "Song".into(),
            artist: "Artist".into(),
            album: "Album".into(),
            duration_ms: 200_000,
            position_ms,
            playing,
        }
    }

    #[test]
    fn first_track_and_clearing_are_published() {
        assert!(needs_publishing(None, Some(&track(0, true))));
        assert!(needs_publishing(Some((&track(0, true), 10)), None));
        assert!(!needs_publishing(None, None));
    }

    #[test]
    fn a_position_that_only_ran_on_is_not_published_again() {
        let old = track(10_000, true);
        assert!(!needs_publishing(
            Some((&old, 5_000)),
            Some(&track(15_000, true))
        ));
        assert!(!needs_publishing(
            Some((&old, 5_000)),
            Some(&track(15_900, true))
        ));
    }

    #[test]
    fn a_seek_is_published() {
        let old = track(10_000, true);
        assert!(needs_publishing(
            Some((&old, 5_000)),
            Some(&track(60_000, true))
        ));
        assert!(needs_publishing(Some((&old, 5_000)), Some(&track(0, true))));
    }

    #[test]
    fn a_paused_track_does_not_run_on() {
        let old = track(10_000, false);
        assert!(!needs_publishing(
            Some((&old, 60_000)),
            Some(&track(10_000, false))
        ));
        assert!(needs_publishing(
            Some((&old, 60_000)),
            Some(&track(70_000, false))
        ));
        assert!(needs_publishing(
            Some((&old, 60_000)),
            Some(&track(10_800, false))
        ));
    }

    #[test]
    fn pause_and_a_new_track_are_published() {
        let old = track(10_000, true);
        assert!(needs_publishing(
            Some((&old, 0)),
            Some(&track(10_000, false))
        ));
        let mut next = track(10_000, true);
        next.title = "Other".into();
        assert!(needs_publishing(Some((&old, 0)), Some(&next)));
    }

    /// A 2x2 picture the system can read, built here (BMP has no checksums to get wrong).
    fn tiny_picture() -> Vec<u8> {
        let pixels = [0u8; 16]; // two rows of two 24-bit pixels, each row padded to 8 bytes
        let mut b = Vec::new();
        b.extend_from_slice(b"BM");
        b.extend_from_slice(&(54u32 + 16).to_le_bytes());
        b.extend_from_slice(&0u32.to_le_bytes());
        b.extend_from_slice(&54u32.to_le_bytes());
        b.extend_from_slice(&40u32.to_le_bytes());
        b.extend_from_slice(&2i32.to_le_bytes());
        b.extend_from_slice(&2i32.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&24u16.to_le_bytes());
        b.extend_from_slice(&0u32.to_le_bytes());
        b.extend_from_slice(&16u32.to_le_bytes());
        b.extend_from_slice(&[0u8; 16]);
        b.extend_from_slice(&pixels);
        b
    }

    fn art(bytes: Vec<u8>) -> Artwork {
        Artwork {
            bytes: bytes.into(),
            mime: "image/png".into(),
        }
    }

    #[test]
    fn a_picture_becomes_a_cover_and_other_bytes_do_not() {
        assert!(cover_from(&art(tiny_picture())).is_some());
        assert!(cover_from(&art(b"not a picture".to_vec())).is_none());
        assert!(cover_from(&art(Vec::new())).is_none());
    }

    #[test]
    fn the_cover_goes_into_what_the_system_is_told() {
        let cover = cover_from(&art(tiny_picture())).expect("a readable picture");
        // SAFETY: as in `publish`.
        let (with, without) = unsafe {
            (
                info_dictionary(&track(0, true), Some(&cover.0)),
                info_dictionary(&track(0, true), None),
            )
        };
        assert_eq!(with.len(), without.len() + 1);
    }

    #[test]
    fn scrubber_positions_become_milliseconds() {
        assert_eq!(seconds_to_ms(0.0), Some(0));
        assert_eq!(seconds_to_ms(12.3456), Some(12_346));
        assert_eq!(seconds_to_ms(-1.0), None);
        assert_eq!(seconds_to_ms(f64::NAN), None);
        assert_eq!(seconds_to_ms(f64::INFINITY), None);
    }
}
