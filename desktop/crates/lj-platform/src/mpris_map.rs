// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! What the app hands the media controls, as MPRIS shows it, and what MPRIS clients ask, as the
//! app's buttons and commands. No D-Bus here, so it is tested on every system; `linux_mpris.rs`
//! puts it on the bus.

use lj_core::{MediaButton, MediaCommand, MediaDetails, MediaRepeat, NowPlaying};
use lj_dbus::mpris::{
    file_uri, track_object_path, LoopStatus, Metadata, PlaybackStatus, PlayerState, Request,
    RootState,
};

/// The name MPRIS clients show for the program.
pub const IDENTITY: &str = "LatentJam";

/// The `.desktop` file a Linux package installs (`latentjam.desktop`), which gives clients the
/// program's icon and name. No package installs one yet; the name follows the program's own
/// (`/usr/bin/latentjam`, `share/latentjam`).
pub const DESKTOP_ENTRY: &str = "latentjam";

/// The MIME types of the files the app plays, for each extension it opens
/// (`lj_core::library::AUDIO_EXTENSIONS`), under the names shared-mime-info gives them and the
/// older aliases players still send.
const MIME_TYPES: &[(&str, &[&str])] = &[
    ("mp3", &["audio/mpeg", "audio/mp3"]),
    ("flac", &["audio/flac", "audio/x-flac"]),
    ("ogg", &["audio/ogg", "audio/x-vorbis+ogg"]),
    ("oga", &["audio/ogg"]),
    ("opus", &["audio/x-opus+ogg", "audio/opus"]),
    ("m4a", &["audio/mp4", "audio/x-m4a"]),
    ("mp4", &["audio/mp4"]),
    ("aac", &["audio/aac", "audio/x-aac"]),
    ("wav", &["audio/wav", "audio/x-wav"]),
    ("aif", &["audio/x-aiff", "audio/aiff"]),
    ("aiff", &["audio/x-aiff", "audio/aiff"]),
    ("aifc", &["audio/x-aifc"]),
    // Matroska and WebM: only the audio types, since the app plays the sound of a video file
    // but should not be offered as a video player.
    ("mka", &["audio/x-matroska"]),
    ("mkv", &["audio/x-matroska"]),
    ("webm", &["audio/webm"]),
];

/// Every MIME type the app plays, each once.
pub fn mime_types() -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for (_, types) in MIME_TYPES {
        for t in *types {
            if !out.iter().any(|o| o == t) {
                out.push(t.to_string());
            }
        }
    }
    out
}

/// The program's side of MPRIS. Raising and quitting are offered once the window handles them.
pub fn root_state(window_connected: bool) -> RootState {
    RootState {
        identity: IDENTITY.into(),
        desktop_entry: Some(DESKTOP_ENTRY.into()),
        can_quit: window_connected,
        can_raise: window_connected,
        uri_schemes: vec!["file".into()],
        mime_types: mime_types(),
    }
}

/// The player's state as MPRIS shows it.
pub fn player_state(
    now: Option<&NowPlaying>,
    details: Option<&MediaDetails>,
    art_url: Option<&str>,
) -> PlayerState {
    let defaults = MediaDetails::default();
    let d = details.unwrap_or(&defaults);
    let Some(now) = now else {
        return PlayerState {
            loop_status: loop_status(d.repeat),
            shuffle: d.shuffle,
            volume: volume(d.volume),
            ..PlayerState::default()
        };
    };
    let us = |ms: u64| i64::try_from(ms.saturating_mul(1000)).unwrap_or(i64::MAX);
    let artists = if !d.artists.is_empty() {
        d.artists.clone()
    } else if !now.artist.is_empty() {
        vec![now.artist.clone()]
    } else {
        Vec::new()
    };
    let number = |n: Option<u32>| n.map(|n| i32::try_from(n).unwrap_or(i32::MAX));
    let metadata = Metadata {
        track_id: track_object_path(&track_key(now, details)),
        length_us: (now.duration_ms > 0).then(|| us(now.duration_ms)),
        art_url: art_url.map(str::to_string),
        title: Some(now.title.clone()).filter(|t| !t.is_empty()),
        artists,
        album: Some(now.album.clone()).filter(|a| !a.is_empty()),
        album_artists: d.album_artists.clone(),
        genres: d.genres.clone(),
        track_number: number(d.track_number),
        disc_number: number(d.disc_number),
        url: d.path.as_deref().and_then(file_uri),
    };
    PlayerState {
        status: if now.playing {
            PlaybackStatus::Playing
        } else {
            PlaybackStatus::Paused
        },
        loop_status: loop_status(d.repeat),
        shuffle: d.shuffle,
        metadata: Some(metadata),
        volume: volume(d.volume),
        position_us: us(now.position_ms),
        can_go_next: d.can_go_next,
        can_go_previous: d.can_go_previous,
        can_play: true,
        can_pause: true,
        can_seek: now.duration_ms > 0,
    }
}

/// `now` as it is `ran_ms` later: the position runs on while playing, up to the track's end.
pub fn advanced(now: &NowPlaying, ran_ms: u64) -> NowPlaying {
    let mut n = now.clone();
    if n.playing {
        n.position_ms = n.position_ms.saturating_add(ran_ms);
        if n.duration_ms > 0 {
            n.position_ms = n.position_ms.min(n.duration_ms);
        }
    }
    n
}

/// The track's key for its MPRIS id: the app's id when the details give it, else one made of what
/// `NowPlaying` says (two tracks alike in title, artist, album and length share it then).
fn track_key(now: &NowPlaying, details: Option<&MediaDetails>) -> String {
    if let Some(id) = details
        .map(|d| d.track_id.as_str())
        .filter(|i| !i.is_empty())
    {
        return id.to_string();
    }
    // FNV-1a, 64 bits: stable across runs and builds, unlike the standard library's hasher.
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for part in [
        now.title.as_bytes(),
        now.artist.as_bytes(),
        now.album.as_bytes(),
        &now.duration_ms.to_le_bytes(),
    ] {
        for &b in part.iter().chain(&[0xFF]) {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    format!("h{h:016x}")
}

fn loop_status(repeat: MediaRepeat) -> LoopStatus {
    match repeat {
        MediaRepeat::Off => LoopStatus::None,
        MediaRepeat::All => LoopStatus::Playlist,
        MediaRepeat::One => LoopStatus::Track,
    }
}

fn volume(v: f32) -> f64 {
    if v.is_finite() {
        f64::from(v.max(0.0))
    } else {
        1.0
    }
}

/// What a client's request comes to in the app.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Button(MediaButton),
    Command(MediaCommand),
}

pub fn action(request: Request) -> Action {
    use Action::{Button, Command};
    match request {
        Request::Play => Button(MediaButton::Play),
        Request::Pause => Button(MediaButton::Pause),
        Request::PlayPause => Button(MediaButton::Toggle),
        Request::Stop => Button(MediaButton::Stop),
        Request::Next => Button(MediaButton::Next),
        Request::Previous => Button(MediaButton::Previous),
        Request::SetPosition(us) => {
            Button(MediaButton::SeekTo(u64::try_from(us / 1000).unwrap_or(0)))
        }
        Request::SetLoop(l) => Command(MediaCommand::SetRepeat(match l {
            LoopStatus::None => MediaRepeat::Off,
            LoopStatus::Playlist => MediaRepeat::All,
            LoopStatus::Track => MediaRepeat::One,
        })),
        Request::SetShuffle(on) => Command(MediaCommand::SetShuffle(on)),
        Request::SetVolume(v) => Command(MediaCommand::SetVolume(
            v.clamp(0.0, f64::from(f32::MAX)) as f32,
        )),
        Request::OpenFile(path) => Command(MediaCommand::OpenFile(path)),
        Request::Raise => Command(MediaCommand::Raise),
        Request::Quit => Command(MediaCommand::Quit),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lj_dbus::Value;
    use std::path::PathBuf;

    fn now(playing: bool) -> NowPlaying {
        NowPlaying {
            title: "Song".into(),
            artist: "A, B".into(),
            album: "Album".into(),
            duration_ms: 200_000,
            position_ms: 12_345,
            playing,
        }
    }

    #[test]
    fn details_give_lists_numbers_and_the_file() {
        let details = MediaDetails {
            track_id: "k1".into(),
            path: Some(PathBuf::from("/music/a b.flac")),
            artists: vec!["A".into(), "B".into()],
            album_artists: vec!["A".into()],
            genres: MediaDetails::split_joined("Rock; Pop"),
            track_number: Some(3),
            disc_number: Some(1),
            repeat: MediaRepeat::One,
            shuffle: true,
            volume: 0.25,
            can_go_next: false,
            can_go_previous: true,
        };
        let s = player_state(Some(&now(true)), Some(&details), Some("file:///c/1.jpg"));
        assert_eq!(s.status, PlaybackStatus::Playing);
        assert_eq!(s.loop_status, LoopStatus::Track);
        assert!(s.shuffle && !s.can_go_next && s.can_go_previous && s.can_seek);
        assert_eq!(s.volume, 0.25);
        assert_eq!(s.position_us, 12_345_000);
        let m = s.metadata.unwrap().to_value();
        let field = |k: &str| m.dict_get(k).unwrap().unwrap_variant().clone();
        assert_eq!(field("xesam:artist"), Value::strings(&["A", "B"]));
        assert_eq!(field("xesam:genre"), Value::strings(&["Rock", "Pop"]));
        assert_eq!(field("xesam:albumArtist"), Value::strings(&["A"]));
        // The file is a Unix path: on Windows it is not absolute and has no address.
        #[cfg(unix)]
        assert_eq!(field("xesam:url"), Value::str("file:///music/a%20b.flac"));
        assert_eq!(field("mpris:artUrl"), Value::str("file:///c/1.jpg"));
        assert_eq!(field("mpris:length"), Value::I64(200_000_000));
        assert_eq!(field("xesam:trackNumber"), Value::I32(3));
        assert_eq!(
            field("mpris:trackid"),
            Value::ObjPath("/org/latentjam/track/ik1".into())
        );
    }

    #[test]
    fn without_details_the_credit_line_is_the_one_artist() {
        let s = player_state(Some(&now(false)), None, None);
        assert_eq!(s.status, PlaybackStatus::Paused);
        assert!(s.can_go_next && s.can_play && s.can_pause);
        let m = s.metadata.unwrap();
        assert_eq!(m.artists, ["A, B"]);
        assert!(m.track_id.starts_with("/org/latentjam/track/ih"));
        // The same track gives the same id; another track another.
        let again = player_state(Some(&now(true)), None, None).metadata.unwrap();
        assert_eq!(again.track_id, m.track_id);
        let mut other = now(true);
        other.title = "Other".into();
        assert_ne!(
            player_state(Some(&other), None, None)
                .metadata
                .unwrap()
                .track_id,
            m.track_id
        );
    }

    #[test]
    fn a_position_given_earlier_runs_on_only_while_playing() {
        assert_eq!(advanced(&now(true), 1_000).position_ms, 13_345);
        assert_eq!(advanced(&now(true), 10_000_000).position_ms, 200_000);
        assert_eq!(advanced(&now(false), 1_000).position_ms, 12_345);
    }

    #[test]
    fn nothing_loaded_is_stopped_and_offers_nothing() {
        let s = player_state(None, None, None);
        assert_eq!(s.status, PlaybackStatus::Stopped);
        assert!(s.metadata.is_none());
        assert!(!(s.can_play || s.can_pause || s.can_seek || s.can_go_next));
        assert_eq!(s.volume, 1.0);
    }

    #[test]
    fn requests_become_buttons_and_commands() {
        assert_eq!(
            action(Request::PlayPause),
            Action::Button(MediaButton::Toggle)
        );
        assert_eq!(
            action(Request::SetPosition(61_999_999)),
            Action::Button(MediaButton::SeekTo(61_999))
        );
        assert_eq!(
            action(Request::SetLoop(LoopStatus::Playlist)),
            Action::Command(MediaCommand::SetRepeat(MediaRepeat::All))
        );
        assert_eq!(
            action(Request::SetVolume(0.5)),
            Action::Command(MediaCommand::SetVolume(0.5))
        );
        assert_eq!(action(Request::Quit), Action::Command(MediaCommand::Quit));
    }

    #[test]
    fn every_played_extension_has_a_mime_type() {
        for ext in lj_core::library::AUDIO_EXTENSIONS {
            assert!(MIME_TYPES.iter().any(|(e, _)| e == ext), "{ext}");
        }
        let types = mime_types();
        assert!(types.contains(&"audio/flac".to_string()));
        let mut unique = types.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), types.len());
        assert!(root_state(true).can_raise && !root_state(false).can_quit);
    }
}
