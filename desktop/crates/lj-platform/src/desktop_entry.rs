// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The program as a Linux desktop knows it: one id and the file types it opens. Plain data, built
//! on every system, so the tests that hold the Linux package's `.desktop` file to it run
//! everywhere.

/// The program's id on a Linux desktop. One string for all of: the `.desktop` file the Linux
/// package installs (`latentjam.desktop`, `tools/desktop/linux/`), the window's Wayland app id and
/// X11 `WM_CLASS`, and the `DesktopEntry` MPRIS clients are told. The desktop matches a window and
/// a media player to their launcher by it, for the name and the icon it shows. It follows the
/// program's own name (`bin/latentjam`, `share/latentjam`).
pub const APP_ID: &str = "latentjam";

/// The MIME types of the audio files the app plays, for each extension it opens
/// (`lj_core::library::AUDIO_EXTENSIONS`), under the names shared-mime-info gives them and the
/// older aliases players still send.
pub const AUDIO_MIME_TYPES: &[(&str, &[&str])] = &[
    ("mp3", &["audio/mpeg", "audio/mp3"]),
    ("flac", &["audio/flac", "audio/x-flac"]),
    ("ogg", &["audio/ogg", "audio/x-vorbis+ogg"]),
    ("oga", &["audio/ogg"]),
    ("opus", &["audio/x-opus+ogg", "audio/opus"]),
    ("m4a", &["audio/mp4", "audio/x-m4a"]),
    ("m4b", &["audio/x-m4b"]),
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

/// The MIME types of the playlist files the app imports when it is opened with them: M3U and
/// M3U8 (`lj_library::m3u::is_m3u_file_name`). shared-mime-info gives both extensions both
/// types: `audio/x-mpegurl` (alias `audio/mpegurl`) and `application/vnd.apple.mpegurl`. It also
/// gives `audio/x-mpegurl`, and only it, to `*.vlc`, so claiming that type means being handed
/// `.vlc` files: the same text M3U, imported as one.
pub const PLAYLIST_MIME_TYPES: &[(&str, &[&str])] = &[
    (
        "m3u",
        &[
            "audio/x-mpegurl",
            "audio/mpegurl",
            "application/vnd.apple.mpegurl",
        ],
    ),
    (
        "m3u8",
        &[
            "audio/x-mpegurl",
            "audio/mpegurl",
            "application/vnd.apple.mpegurl",
        ],
    ),
    ("vlc", &["audio/x-mpegurl", "audio/mpegurl"]),
];

/// Every type in `table`, each once, in the table's order.
fn unique(table: &[(&str, &[&str])]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for (_, types) in table {
        for t in *types {
            if !out.iter().any(|o| o == t) {
                out.push(t.to_string());
            }
        }
    }
    out
}

/// Every audio MIME type the app plays, each once.
pub fn audio_mime_types() -> Vec<String> {
    unique(AUDIO_MIME_TYPES)
}

/// Every MIME type the app opens when a file manager hands it a file: the audio types, then the
/// playlists. The `MimeType` key of the `.desktop` file.
pub fn opened_mime_types() -> Vec<String> {
    let mut all = AUDIO_MIME_TYPES.to_vec();
    all.extend_from_slice(PLAYLIST_MIME_TYPES);
    unique(&all)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_played_extension_has_a_mime_type() {
        for ext in lj_core::library::AUDIO_EXTENSIONS {
            assert!(AUDIO_MIME_TYPES.iter().any(|(e, _)| e == ext), "{ext}");
        }
        assert_eq!(
            AUDIO_MIME_TYPES.len(),
            lj_core::library::AUDIO_EXTENSIONS.len()
        );
        let types = audio_mime_types();
        assert!(types.contains(&"audio/flac".to_string()));
        let mut sorted = types.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(sorted.len(), types.len());
    }

    #[test]
    fn the_opened_types_are_the_audio_ones_then_the_playlists() {
        let all = opened_mime_types();
        let audio = audio_mime_types();
        assert_eq!(all[..audio.len()], audio[..]);
        assert!(all.contains(&"audio/x-mpegurl".to_string()));
        assert!(!audio.iter().any(|t| t.contains("mpegurl")));
        let mut sorted = all.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(sorted.len(), all.len());
    }
}
