// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: app/PlaylistM3u.kt (m3uPathNames, filePathNames, withCanonicalStorageRoot,
// percentDecoded, relativeM3uPath). The phone never knows the playlist's own folder and compares
// names only; the desktop knows it and also compares whole paths, under the rules of the system
// the paths live on.

//! The path rules of playlist rows, as pure functions of the text and a [`Platform`], so every
//! system's rules are tested on any machine.
//!
//! Exporters write one file many ways: `/Users/me/Music/A/Song.mp3`, `C:\Music\A\Song.mp3`,
//! `\\nas\music\A\Song.mp3`, `../A/./Song.mp3` relative to the playlist, `file:///C:/Music/A/My%20Song.mp3`
//! as a URI, or `/storage/emulated/0/Music/A/Song.mp3` from a phone. [`classify_locator`] reads
//! every one of them into a [`FilePath`]: a root (none, `/`, a drive, a network share) and the
//! names below it, with backslashes read as separators on every system, `.` dropped and `..`
//! climbed.

use std::borrow::Cow;

use crate::kt;
use crate::track::TrackId;

use super::text::decode_utf8_or_windows1252;

/// A locator naming nothing but the exact id of a track with no path or title to write.
pub(crate) const PRIVATE_ID_LOCATOR_PREFIX: &str = "latentjam:track-id:";

/// The system whose path rules apply.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Platform {
    Windows,
    MacOs,
    Linux,
}

impl Platform {
    /// The system this program runs on (every other Unix follows Linux's rules).
    pub const fn current() -> Platform {
        if cfg!(windows) {
            Platform::Windows
        } else if cfg!(target_os = "macos") {
            Platform::MacOs
        } else {
            Platform::Linux
        }
    }

    /// Whether the system's usual file systems take names that differ only in case for one name:
    /// NTFS and FAT on Windows, APFS and HFS+ as macOS formats them by default. Linux file
    /// systems compare bytes.
    pub fn ignores_case(self) -> bool {
        !matches!(self, Platform::Linux)
    }

    /// Whether the system's usual file systems take canonically equivalent names (`é` composed or
    /// as `e` + U+0301) for one name, as APFS and HFS+ do. NTFS and Linux file systems store the
    /// code points they are given.
    pub fn ignores_unicode_form(self) -> bool {
        matches!(self, Platform::MacOs)
    }
}

/// Where a [`FilePath`]'s names start.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum PathRoot {
    /// Relative to the playlist's folder, after climbing `up` folders above it.
    Relative { up: usize },
    /// `/`: the file system's root; on Windows, the root of the playlist's own drive.
    Root,
    /// A Windows drive, its letter upper-case (`C:`).
    Drive(char),
    /// A Windows network share, `\\server\share`.
    Unc { server: String, share: String },
}

/// A file path read from a playlist row or the library: its root and the names below it, `.` and
/// `..` resolved. Names are kept as written; comparisons fold them by [`Platform`].
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct FilePath {
    pub root: PathRoot,
    pub names: Vec<String>,
}

/// What one locator row of a playlist names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Locator {
    /// A file path. `decoded` is the same row percent-decoded, for a plain path (not a `file:`
    /// URI, which is always decoded) whose escapes are well formed and change it: some exporters
    /// escape plain paths as if they were URIs (`Test%20Tones/Song.mp3`), while a file can really
    /// be called `a%20b.mp3`, so both readings are tried.
    File {
        path: FilePath,
        decoded: Option<FilePath>,
    },
    /// `latentjam:track-id:<hex>`: a track of this app's own, by id.
    PrivateId(TrackId),
    /// A URI of another scheme with an authority (`http://`, `https://`, `rtsp://`,
    /// `content://`, ...): a stream or another device's media row, not a file on this machine.
    Stream { scheme: String },
    /// Names no file: nothing but slashes and dots, or a `file:` URI without a path.
    NotAFile,
}

/// Reads one locator row (trimmed by the parser).
pub fn classify_locator(locator: &str) -> Locator {
    if let Some(hex) = strip_prefix_ignore_ascii_case(locator, PRIVATE_ID_LOCATOR_PREFIX) {
        if let Some(id) = kt::decode_hex(hex) {
            return Locator::PrivateId(TrackId(id));
        }
        // A malformed id reads on as a (relative) path, which names nothing: the phone's way.
    }
    let scheme = uri_scheme(locator);
    let file = match scheme {
        Some(scheme) if scheme.eq_ignore_ascii_case("file:") => {
            match file_uri_path(&locator[scheme.len()..]) {
                Some(path) => path,
                None => return Locator::NotAFile,
            }
        }
        Some(scheme) if locator[scheme.len()..].starts_with("//") => {
            return Locator::Stream {
                scheme: scheme[..scheme.len() - 1].to_ascii_lowercase(),
            };
        }
        // `Live: 2020/a.mp3` has a scheme-like head but no authority: a relative path.
        _ => {
            let path = FilePath::parse(locator);
            let decoded = locator
                .contains('%')
                .then(|| percent_decode(locator))
                .flatten()
                .map(|decoded| FilePath::parse(&decoded))
                .filter(|decoded| *decoded != path && !decoded.names.is_empty());
            if path.names.is_empty() {
                return match decoded {
                    Some(decoded) => Locator::File {
                        path: decoded,
                        decoded: None,
                    },
                    None => Locator::NotAFile,
                };
            }
            return Locator::File { path, decoded };
        }
    };
    if file.names.is_empty() {
        Locator::NotAFile
    } else {
        Locator::File {
            path: file,
            decoded: None,
        }
    }
}

impl FilePath {
    /// Reads a plain path (not a URI). Backslashes are separators on every system, as playlists
    /// travel between them; `//server/share` and `\\server\share` are network shares; `C:` heads
    /// a drive; Windows' `\\?\` and `\\.\` prefixes are skipped. `..` climbs where it can; above
    /// a root it stays at the root, and at the head of a relative path it is counted in `up`.
    pub fn parse(path: &str) -> FilePath {
        let path = path.replace('\\', "/");
        let (root, rest): (PathRoot, &str) = if let Some(after) = path.strip_prefix("//") {
            match after
                .strip_prefix("?/")
                .or_else(|| after.strip_prefix("./"))
            {
                Some(verbatim) => match strip_prefix_ignore_ascii_case(verbatim, "UNC/") {
                    Some(unc) => unc_root(unc),
                    None => drive_root(verbatim).unwrap_or((PathRoot::Root, verbatim)),
                },
                None => unc_root(after),
            }
        } else if let Some(drive) = drive_root(&path) {
            drive
        } else if let Some(rest) = path.strip_prefix('/') {
            (PathRoot::Root, rest)
        } else {
            (PathRoot::Relative { up: 0 }, path.as_str())
        };
        let mut file = FilePath {
            root,
            names: Vec::new(),
        };
        for name in rest.split('/') {
            file.push(name);
        }
        file
    }

    /// One more name below this path, `.` and `..` resolved.
    fn push(&mut self, name: &str) {
        match name {
            "" | "." => {}
            ".." => {
                if self.names.pop().is_none() {
                    if let PathRoot::Relative { up } = &mut self.root {
                        *up += 1;
                    }
                }
            }
            _ => self.names.push(name.to_string()),
        }
    }

    /// Whether the path names its place without the playlist's folder.
    pub fn is_absolute(&self) -> bool {
        !matches!(self.root, PathRoot::Relative { .. })
    }

    /// This path as seen from `folder` (the playlist's folder, absolute): a relative path below
    /// it, a root path on `folder`'s drive or share (Windows reads `\Music\a.mp3` so). Anything
    /// else is returned as it is.
    pub fn resolved_against(&self, folder: &FilePath, platform: Platform) -> FilePath {
        match &self.root {
            PathRoot::Relative { up } if folder.is_absolute() => {
                let mut names = folder.names.clone();
                names.truncate(names.len().saturating_sub(*up));
                names.extend(self.names.iter().cloned());
                FilePath {
                    root: folder.root.clone(),
                    names,
                }
            }
            PathRoot::Root
                if platform == Platform::Windows
                    && matches!(folder.root, PathRoot::Drive(_) | PathRoot::Unc { .. }) =>
            {
                FilePath {
                    root: folder.root.clone(),
                    names: self.names.clone(),
                }
            }
            _ => self.clone(),
        }
    }

    /// The path with forward slashes, as an M3U row writes it on every system: `/a/b.mp3`,
    /// `C:/Music/b.mp3`, `//nas/share/b.mp3`, `../b.mp3`.
    pub fn to_slash_string(&self) -> String {
        let mut out = match &self.root {
            PathRoot::Relative { up } => "../".repeat(*up),
            PathRoot::Root => "/".to_string(),
            PathRoot::Drive(letter) => format!("{letter}:/"),
            PathRoot::Unc { server, share } => format!("//{server}/{share}/"),
        };
        out.push_str(&self.names.join("/"));
        out
    }

    /// The comparison key of this path under `platform`'s rules: names folded as its file
    /// systems fold them (see [`fold_name`]), the drive letter and server name ignoring case.
    pub fn key(&self, platform: Platform) -> String {
        let mut key = match &self.root {
            PathRoot::Relative { up } => "../".repeat(*up),
            PathRoot::Root => "/".to_string(),
            PathRoot::Drive(letter) => format!("{letter}:/"),
            PathRoot::Unc { server, share } => {
                format!(
                    "//{}/{}/",
                    kt::lowercase(server),
                    fold_name(share, platform)
                )
            }
        };
        for (index, name) in self.names.iter().enumerate() {
            if index > 0 {
                key.push('/');
            }
            key.push_str(&fold_name(name, platform));
        }
        key
    }

    /// The key of this path with every name as written: two paths with the same exact key are
    /// the same path on any system.
    pub fn exact_key(&self) -> String {
        self.key(Platform::Linux)
    }

    /// `self` as a path relative to `folder` (the folder a playlist is saved in), or `None` when
    /// it should stay absolute: either is relative, they are on different volumes, they are on
    /// the root file system and share no folder, or `self` is `folder` or above it.
    ///
    /// A volume is a drive or share on Windows, `/Volumes/<name>` on macOS, `/media/<user>/<name>`,
    /// `/run/media/<user>/<name>` or `/mnt/<name>` on Linux (and Android's `/storage/<volume>` and
    /// `/storage/emulated/<user>`), and the root file system otherwise.
    /// Names compare as `platform` compares them; the result keeps `self`'s own spelling.
    pub fn relative_to(&self, folder: &FilePath, platform: Platform) -> Option<FilePath> {
        if !self.is_absolute() || !folder.is_absolute() {
            return None;
        }
        let same_root = match (&self.root, &folder.root) {
            (PathRoot::Root, PathRoot::Root) => true,
            (PathRoot::Drive(a), PathRoot::Drive(b)) => a == b,
            (
                PathRoot::Unc { server, share },
                PathRoot::Unc {
                    server: other_server,
                    share: other_share,
                },
            ) => {
                kt::lowercase(server) == kt::lowercase(other_server)
                    && fold_name(share, platform) == fold_name(other_share, platform)
            }
            _ => false,
        };
        if !same_root {
            return None;
        }
        let shared = self
            .names
            .iter()
            .zip(&folder.names)
            .take_while(|(a, b)| fold_name(a, platform) == fold_name(b, platform))
            .count();
        // A volume of its own (a drive, a share, a mounted disk) may be climbed to its root: the
        // playlist then works wherever the volume is mounted. The root file system may not: a
        // climb to `/` resolves only on this machine, as the absolute path does.
        let (volume, min_shared) = match self.root {
            PathRoot::Root => match volume_depth(&self.names, platform) {
                0 => (0, 1),
                depth => (depth, depth),
            },
            _ => (0, 0),
        };
        if volume > 0 && volume_depth(&folder.names, platform) != volume {
            return None;
        }
        if shared < min_shared || shared == self.names.len() {
            return None;
        }
        Some(FilePath {
            root: PathRoot::Relative {
                up: folder.names.len() - shared,
            },
            names: self.names[shared..].to_vec(),
        })
    }
}

/// How many leading names of an absolute `/` path are its volume's mount point under `platform`.
fn volume_depth(names: &[String], platform: Platform) -> usize {
    let head = |n: usize| names.get(n).map(String::as_str);
    let depth = match platform {
        Platform::Windows => 0,
        Platform::MacOs => match head(0) {
            Some("Volumes") => 2,
            _ => 0,
        },
        Platform::Linux => match (head(0), head(1)) {
            (Some("media"), _) => 3,
            (Some("run"), Some("media")) => 4,
            (Some("mnt"), _) => 2,
            // Android's volumes (an Android playlist exported here keeps its paths).
            (Some("storage"), Some("emulated")) => 3,
            (Some("storage"), _) => 2,
            _ => 0,
        },
    };
    depth.min(names.len())
}

/// A name as `platform`'s file systems compare it: decomposed (NFD) where they ignore the
/// Unicode form, then lower-cased (Kotlin's root-locale rules) where they ignore case.
/// Canonically equivalent names have one decomposition, so comparing decomposed names finds
/// what the phone finds comparing composed ones.
pub fn fold_name(name: &str, platform: Platform) -> Cow<'_, str> {
    let mut folded = Cow::Borrowed(name);
    if platform.ignores_unicode_form() && !name.is_ascii() {
        folded = Cow::Owned(lj_playback::search_fold::nfd_normalize(name));
    }
    if platform.ignores_case() {
        folded = Cow::Owned(kt::lowercase(&folded));
    }
    folded
}

/// `name` decomposed (NFD), whatever the platform: how names, titles and artists compare in the
/// matching steps that look past the file system's own rules, as the phone's composed
/// comparisons do.
pub(crate) fn canonical(name: &str) -> Cow<'_, str> {
    if name.is_ascii() {
        Cow::Borrowed(name)
    } else {
        Cow::Owned(lj_playback::search_fold::nfd_normalize(name))
    }
}

/// The names of an Android phone's own shared storage under the one name MediaStore reports
/// today. `/sdcard`, `/mnt/sdcard`, `/storage/self/primary` and `/storage/emulated/legacy` all
/// point there, and a playlist written with one of them should not lose to a same-named copy on
/// an SD card. Only for `/` paths.
pub(crate) fn canonical_storage_root(names: &[String]) -> Cow<'_, [String]> {
    let starts = |prefix: &[&str]| {
        names.len() > prefix.len() && prefix.iter().zip(names).all(|(p, n)| p == n)
    };
    let alias = if starts(&["sdcard"]) {
        1
    } else if starts(&["mnt", "sdcard"]) {
        2
    } else if starts(&["storage", "self", "primary"]) || starts(&["storage", "emulated", "legacy"])
    {
        3
    } else {
        return Cow::Borrowed(names);
    };
    let mut canonical: Vec<String> = ["storage", "emulated", "0"].map(String::from).to_vec();
    canonical.extend(names[alias..].iter().cloned());
    Cow::Owned(canonical)
}

/// `X:` at the head of a path followed by a separator or nothing: a drive and the rest. A colon
/// later in a name (`Live: 2020/a.mp3`) or `C:name` reads as a relative name instead.
fn drive_root(path: &str) -> Option<(PathRoot, &str)> {
    let bytes = path.as_bytes();
    let letter = *bytes.first()?;
    if !letter.is_ascii_alphabetic() || bytes.get(1) != Some(&b':') {
        return None;
    }
    match bytes.get(2) {
        None | Some(b'/') => Some((
            PathRoot::Drive(char::from(letter.to_ascii_uppercase())),
            &path[2..],
        )),
        _ => None,
    }
}

/// `server/share/rest` (after `//`) as a share root and the rest. Without a server the path is a
/// `/` path; without a share it names no file.
fn unc_root(after: &str) -> (PathRoot, &str) {
    let mut parts = after.splitn(3, '/');
    let server = parts.next().unwrap_or("");
    if server.is_empty() {
        return (PathRoot::Root, after);
    }
    let share = parts.next().unwrap_or("");
    let rest = parts.next().unwrap_or("");
    (
        PathRoot::Unc {
            server: server.to_string(),
            share: share.to_string(),
        },
        // A share-less `//server` keeps nothing below it.
        if share.is_empty() { "" } else { rest },
    )
}

/// `scheme:` at the head of a URI. Two characters at least: `C:` is a Windows drive.
fn uri_scheme(s: &str) -> Option<&str> {
    let bytes = s.as_bytes();
    if !bytes.first()?.is_ascii_alphabetic() {
        return None;
    }
    let end = bytes
        .iter()
        .position(|&b| !(b.is_ascii_alphanumeric() || matches!(b, b'+' | b'.' | b'-')))?;
    (end >= 2 && bytes[end] == b':').then(|| &s[..=end])
}

/// The path of a `file:` URI (after `file:`), percent-decoded. `file:///p` and
/// `file://localhost/p` name the local `/p`; another authority is a network share,
/// `file://server/share/p` (`\\server\share\p`). `file:///C:/p` and `file:///C|/p` name a drive.
/// `None` when the URI names no path.
fn file_uri_path(rest: &str) -> Option<FilePath> {
    let path: Cow<'_, str> = match rest.strip_prefix("//") {
        Some(after) => {
            let end = after.find('/')?;
            let authority = &after[..end];
            if authority.is_empty() || authority.eq_ignore_ascii_case("localhost") {
                Cow::Borrowed(&after[end..])
            } else {
                Cow::Owned(format!("//{after}"))
            }
        }
        None => Cow::Borrowed(rest),
    };
    let decoded = percent_decode(&path).unwrap_or_else(|| path.into_owned());
    let bytes = decoded.as_bytes();
    let drive = bytes.len() >= 3
        && bytes[0] == b'/'
        && bytes[1].is_ascii_alphabetic()
        && matches!(bytes[2], b':' | b'|')
        && matches!(bytes.get(3), None | Some(b'/'));
    let decoded = if drive {
        format!("{}:{}", char::from(bytes[1]), &decoded[3..])
    } else {
        decoded
    };
    Some(FilePath::parse(&decoded))
}

/// `%XX` escapes decoded as UTF-8, or `None` when an escape is malformed. Escaped bytes that are
/// not UTF-8 come from an older tool's ANSI code page (`%E9` for é) and are read as Windows-1252,
/// each escape alone, literal characters as written. `+` stays a plus: it means a space only in
/// form data, never in a path.
pub fn percent_decode(s: &str) -> Option<String> {
    if !s.contains('%') {
        return Some(s.to_string());
    }
    let source = s.as_bytes();
    let mut decoded = Vec::with_capacity(source.len());
    let mut index = 0;
    while index < source.len() {
        if source[index] == b'%' {
            let high = hex_digit(*source.get(index + 1)?)?;
            let low = hex_digit(*source.get(index + 2)?)?;
            decoded.push(high * 16 + low);
            index += 3;
        } else {
            decoded.push(source[index]);
            index += 1;
        }
    }
    if let Ok(text) = String::from_utf8(decoded) {
        return Some(text);
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(at) = rest.find('%') {
        out.push_str(&rest[..at]);
        let escape = rest.as_bytes();
        let byte = hex_digit(escape[at + 1])? * 16 + hex_digit(escape[at + 2])?;
        out.push_str(&decode_utf8_or_windows1252(&[byte]));
        rest = &rest[at + 3..];
    }
    out.push_str(rest);
    Some(out)
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Percent-encodes a path for a `file:` URI (RFC 3986 and RFC 8089): every byte but the
/// unreserved characters, `/` and the sub-delimiters a path segment may hold as they are.
pub(crate) fn percent_encode_path(path: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(path.len());
    for &byte in path.as_bytes() {
        if byte.is_ascii_alphanumeric()
            || matches!(
                byte,
                b'-' | b'.'
                    | b'_'
                    | b'~'
                    | b'/'
                    | b':'
                    | b'@'
                    | b'!'
                    | b'$'
                    | b'&'
                    | b'\''
                    | b'('
                    | b')'
                    | b'*'
                    | b'+'
                    | b','
                    | b';'
                    | b'='
            )
        {
            out.push(char::from(byte));
        } else {
            out.push('%');
            out.push(char::from(HEX[usize::from(byte >> 4)]));
            out.push(char::from(HEX[usize::from(byte & 0xF)]));
        }
    }
    out
}

fn strip_prefix_ignore_ascii_case<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    let head = s.as_bytes().get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix.as_bytes())
        .then(|| &s[prefix.len()..])
}
