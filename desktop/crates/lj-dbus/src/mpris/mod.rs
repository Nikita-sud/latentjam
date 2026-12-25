// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The MPRIS player service (MPRIS D-Bus Interface Specification v2.2): the object
//! `/org/mpris/MediaPlayer2` with the interfaces `org.mpris.MediaPlayer2` (the program) and
//! `org.mpris.MediaPlayer2.Player` (what plays), plus the standard `Properties`,
//! `Introspectable` and `Peer` interfaces.
//!
//! [`Model`] is the whole behaviour without a socket: what each property reads, what each method
//! call asks the player to do ([`Request`]), and which signals a new state calls for. It is the
//! part the tests check on any system; [`Service`] (Unix) connects it to a bus.
//!
//! Two rules keep it free of wakeups. `Position` is never sent: a client reads it when it wants
//! it, and the model computes it from the last position the player gave and the time since,
//! while playing. `PropertiesChanged` is sent only for properties whose value differs from the
//! last one sent, so the player may hand over its state as often as it likes. A position that
//! is not where the running clock puts it (a seek, a jump, a stall) is told with `Seeked`.

mod introspect;
#[cfg(unix)]
mod service;
#[cfg(test)]
mod tests;

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[cfg(unix)]
pub use service::{Connector, Service, RETRY_DELAYS};

use crate::message::{Kind, Message};
use crate::sig::Type;
use crate::value::{is_object_path, Value};

/// The well-known name. A second running copy takes `…latentjam.instance<pid>`, as the
/// specification allows.
pub const BUS_NAME: &str = "org.mpris.MediaPlayer2.latentjam";
/// The object every MPRIS player serves.
pub const OBJECT_PATH: &str = "/org/mpris/MediaPlayer2";
pub const ROOT_INTERFACE: &str = "org.mpris.MediaPlayer2";
pub const PLAYER_INTERFACE: &str = "org.mpris.MediaPlayer2.Player";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const INTROSPECTABLE: &str = "org.freedesktop.DBus.Introspectable";
const PEER: &str = "org.freedesktop.DBus.Peer";

/// The prefix of the object paths that name tracks (`mpris:trackid`).
pub const TRACK_PATH_PREFIX: &str = "/org/latentjam/track/";

/// A position this far from where the running clock puts it is a seek, a jump or a stall, and is
/// told with `Seeked`. The player hands its position over about once a second, read from the
/// output's clock; between two handovers that clock and the wall clock agree to well under a
/// tenth of a second, while a seek by hand moves seconds. The Windows panel uses the same slack.
pub const SEEK_SLACK_US: i64 = 1_500_000;
/// A position a client asked for stands for the player's own this long, unless that comes first:
/// the player tells of a jump within a fraction of it.
const ASKED_FOR: Duration = Duration::from_secs(1);
/// The position told is the one asked for when it is this close.
const ASKED_SLACK_US: i64 = 500_000;

/// Standard error names.
pub mod errors {
    pub const UNKNOWN_METHOD: &str = "org.freedesktop.DBus.Error.UnknownMethod";
    pub const UNKNOWN_OBJECT: &str = "org.freedesktop.DBus.Error.UnknownObject";
    pub const UNKNOWN_INTERFACE: &str = "org.freedesktop.DBus.Error.UnknownInterface";
    pub const UNKNOWN_PROPERTY: &str = "org.freedesktop.DBus.Error.UnknownProperty";
    pub const PROPERTY_READ_ONLY: &str = "org.freedesktop.DBus.Error.PropertyReadOnly";
    pub const INVALID_ARGS: &str = "org.freedesktop.DBus.Error.InvalidArgs";
    pub const NOT_SUPPORTED: &str = "org.freedesktop.DBus.Error.NotSupported";
    pub const FAILED: &str = "org.freedesktop.DBus.Error.Failed";
}

/// `PlaybackStatus`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PlaybackStatus {
    Playing,
    Paused,
    #[default]
    Stopped,
}

impl PlaybackStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            PlaybackStatus::Playing => "Playing",
            PlaybackStatus::Paused => "Paused",
            PlaybackStatus::Stopped => "Stopped",
        }
    }
}

/// `LoopStatus`: repeat off, the track, or the whole queue.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LoopStatus {
    #[default]
    None,
    Track,
    Playlist,
}

impl LoopStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            LoopStatus::None => "None",
            LoopStatus::Track => "Track",
            LoopStatus::Playlist => "Playlist",
        }
    }

    fn parse(s: &str) -> Option<LoopStatus> {
        match s {
            "None" => Some(LoopStatus::None),
            "Track" => Some(LoopStatus::Track),
            "Playlist" => Some(LoopStatus::Playlist),
            _ => None,
        }
    }
}

/// The playing track, as `Metadata` shows it. Lists are lists (`xesam:artist` is an array).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Metadata {
    /// An object path that tells this track from others (see [`track_object_path`]).
    pub track_id: String,
    pub length_us: Option<i64>,
    /// A `file://` URI of a picture.
    pub art_url: Option<String>,
    pub title: Option<String>,
    pub artists: Vec<String>,
    pub album: Option<String>,
    pub album_artists: Vec<String>,
    pub genres: Vec<String>,
    pub track_number: Option<i32>,
    pub disc_number: Option<i32>,
    /// A `file://` URI of the audio.
    pub url: Option<String>,
}

impl Metadata {
    /// The `a{sv}` map. Empty fields are left out, and so is a NUL some tags end with: D-Bus has
    /// none in a string, and the whole message would not be sent.
    pub fn to_value(&self) -> Value {
        let mut m: Vec<(String, Value)> = Vec::new();
        if is_object_path(&self.track_id) {
            m.push((
                "mpris:trackid".into(),
                Value::ObjPath(self.track_id.clone()),
            ));
        }
        if let Some(l) = self.length_us.filter(|&l| l > 0) {
            m.push(("mpris:length".into(), Value::I64(l)));
        }
        let mut text = |key: &str, v: &Option<String>| {
            let v = v.as_deref().unwrap_or_default().replace('\0', "");
            if !v.is_empty() {
                m.push((key.into(), Value::str(&v)));
            }
        };
        text("mpris:artUrl", &self.art_url);
        text("xesam:title", &self.title);
        text("xesam:album", &self.album);
        text("xesam:url", &self.url);
        let mut list = |key: &str, v: &[String]| {
            let v: Vec<String> = (v.iter())
                .map(|v| v.replace('\0', ""))
                .filter(|v| !v.is_empty())
                .collect();
            if !v.is_empty() {
                m.push((key.into(), Value::strings(&v)));
            }
        };
        list("xesam:artist", &self.artists);
        list("xesam:albumArtist", &self.album_artists);
        list("xesam:genre", &self.genres);
        if let Some(n) = self.track_number.filter(|&n| n > 0) {
            m.push(("xesam:trackNumber".into(), Value::I32(n)));
        }
        if let Some(n) = self.disc_number.filter(|&n| n > 0) {
            m.push(("xesam:discNumber".into(), Value::I32(n)));
        }
        Value::property_map(m)
    }
}

/// The `org.mpris.MediaPlayer2.Player` state the player hands over.
#[derive(Clone, Debug, PartialEq)]
pub struct PlayerState {
    pub status: PlaybackStatus,
    pub loop_status: LoopStatus,
    pub shuffle: bool,
    /// `None` when nothing is loaded.
    pub metadata: Option<Metadata>,
    /// 0.0 to 1.0.
    pub volume: f64,
    /// Where the track is now, in microseconds; the model runs it on while playing.
    pub position_us: i64,
    pub can_go_next: bool,
    pub can_go_previous: bool,
    pub can_play: bool,
    pub can_pause: bool,
    pub can_seek: bool,
}

impl Default for PlayerState {
    fn default() -> Self {
        PlayerState {
            status: PlaybackStatus::Stopped,
            loop_status: LoopStatus::None,
            shuffle: false,
            metadata: None,
            volume: 1.0,
            position_us: 0,
            can_go_next: false,
            can_go_previous: false,
            can_play: false,
            can_pause: false,
            can_seek: false,
        }
    }
}

/// The `org.mpris.MediaPlayer2` state: the program itself.
#[derive(Clone, Debug, PartialEq)]
pub struct RootState {
    pub identity: String,
    /// The `.desktop` file's name without `.desktop`, when one is installed.
    pub desktop_entry: Option<String>,
    pub can_quit: bool,
    pub can_raise: bool,
    pub uri_schemes: Vec<String>,
    pub mime_types: Vec<String>,
}

/// What a client asked the player to do. The model has already applied the specification's
/// rules (no `Next` when `CanGoNext` is false, `Seek` turned into an absolute position, ...).
#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    Play,
    Pause,
    PlayPause,
    Stop,
    Next,
    Previous,
    /// Go to this position (microseconds) in the current track.
    SetPosition(i64),
    SetLoop(LoopStatus),
    SetShuffle(bool),
    /// 0.0 or more (1.0 is full volume).
    SetVolume(f64),
    /// Play this local file.
    OpenFile(PathBuf),
    Raise,
    Quit,
}

/// The MPRIS object's state and behaviour, without a connection.
pub struct Model {
    root: RootState,
    player: PlayerState,
    /// When `player.position_us` was true.
    anchor: Instant,
    /// The position a client asked for last, and when: the player's word of it comes later, and
    /// a second `Seek` meanwhile goes on from here.
    asked: Cell<Option<(i64, Instant)>>,
    machine_id: Option<String>,
}

/// What a method call comes to: the reply to send (none when the caller asked for none) and what
/// to ask of the player.
#[derive(Debug, Default)]
pub struct Outcome {
    pub reply: Option<Message>,
    pub request: Option<Request>,
}

impl Model {
    pub fn new(root: RootState, player: PlayerState, now: Instant) -> Model {
        Model {
            root,
            player,
            anchor: now,
            asked: Cell::new(None),
            machine_id: None,
        }
    }

    /// The id `Peer.GetMachineId` answers with (from `/etc/machine-id` on Linux).
    pub fn set_machine_id(&mut self, id: Option<String>) {
        self.machine_id = id;
    }

    pub fn player(&self) -> &PlayerState {
        &self.player
    }

    /// The position now: the last one given, run on by the clock while playing, and never past
    /// the track's end.
    pub fn position_us(&self, now: Instant) -> i64 {
        self.run_on(self.player.position_us, self.anchor, now)
    }

    /// Where a relative `Seek` starts: the position asked for a moment ago, else the one now.
    fn seek_from_us(&self, now: Instant) -> i64 {
        match self.asked.get() {
            Some((p, at)) if now.saturating_duration_since(at) < ASKED_FOR => {
                self.run_on(p, at, now)
            }
            _ => self.position_us(now),
        }
    }

    /// Where the position `p` of the moment `since` is now.
    fn run_on(&self, mut p: i64, since: Instant, now: Instant) -> i64 {
        if self.player.status == PlaybackStatus::Playing {
            let run = now.saturating_duration_since(since).as_micros();
            p = p.saturating_add(i64::try_from(run).unwrap_or(i64::MAX));
        }
        if let Some(l) = self.length_us() {
            p = p.min(l);
        }
        p.max(0)
    }

    fn length_us(&self) -> Option<i64> {
        self.player
            .metadata
            .as_ref()
            .and_then(|m| m.length_us)
            .filter(|&l| l > 0)
    }

    fn track_id(&self) -> Option<&str> {
        self.player.metadata.as_ref().map(|m| m.track_id.as_str())
    }

    /// Takes the player's new state; returns the signals that tell clients what changed:
    /// `PropertiesChanged` with only the properties that differ, and `Seeked` when the position
    /// is not where the clock put it.
    pub fn set_player(&mut self, new: PlayerState, now: Instant) -> Vec<Message> {
        let same_track = self.track_id() == new.metadata.as_ref().map(|m| m.track_id.as_str());
        if let Some((p, at)) = self.asked.get() {
            // Anything else told meanwhile is from before the player heard of it.
            let there = new
                .position_us
                .saturating_sub(self.run_on(p, at, now))
                .abs();
            if !same_track || there <= ASKED_SLACK_US {
                self.asked.set(None);
            }
        }
        let expected = if same_track {
            self.position_us(now)
        } else {
            // A new track is expected to start at its beginning.
            0
        };
        // At rest no clock moves the position: whatever moved it is a jump.
        let playing = |p: &PlayerState| p.status == PlaybackStatus::Playing;
        let slack = if same_track && !playing(&self.player) && !playing(&new) {
            0
        } else {
            SEEK_SLACK_US
        };
        let seeked =
            new.metadata.is_some() && new.position_us.saturating_sub(expected).abs() > slack;
        let old = std::mem::replace(&mut self.player, new);
        self.anchor = now;
        let mut changed = Vec::new();
        for name in PLAYER_SIGNALLED {
            let a = player_property(&old, name);
            let b = player_property(&self.player, name);
            if a != b {
                changed.push((name.to_string(), b.unwrap_or(Value::Bool(false))));
            }
        }
        let mut out = Vec::new();
        if !changed.is_empty() {
            out.push(properties_changed(PLAYER_INTERFACE, changed));
        }
        if seeked {
            out.push(Message::signal(
                OBJECT_PATH,
                PLAYER_INTERFACE,
                "Seeked",
                vec![Value::I64(self.position_us(now))],
            ));
        }
        out
    }

    /// Takes the program's new state; returns `PropertiesChanged` when something differs.
    pub fn set_root(&mut self, new: RootState) -> Vec<Message> {
        let old = std::mem::replace(&mut self.root, new);
        let changed: Vec<(String, Value)> = ROOT_PROPERTIES
            .iter()
            .filter_map(|name| {
                let b = root_property(&self.root, name)?;
                (root_property(&old, name).as_ref() != Some(&b)).then(|| (name.to_string(), b))
            })
            .collect();
        if changed.is_empty() {
            Vec::new()
        } else {
            vec![properties_changed(ROOT_INTERFACE, changed)]
        }
    }

    /// The whole player state as one `PropertiesChanged`, for a connection made again: a client
    /// that saw the name come back reads the state itself, and one that only listens learns it
    /// from this.
    pub fn announce(&self) -> Message {
        let all = PLAYER_SIGNALLED
            .iter()
            .filter_map(|name| Some((name.to_string(), player_property(&self.player, name)?)))
            .collect();
        properties_changed(PLAYER_INTERFACE, all)
    }

    /// Answers one incoming message. Anything but a method call needs no answer.
    pub fn handle(&self, call: &Message, now: Instant) -> Outcome {
        if call.kind != Kind::MethodCall {
            return Outcome::default();
        }
        let (reply, request) = match self.dispatch(call, now) {
            Ok((body, request)) => (Message::method_return(call, body), request),
            Err((name, text)) => (Message::error(call, name, &text), None),
        };
        match &request {
            Some(Request::SetPosition(p)) => self.asked.set(Some((*p, now))),
            Some(Request::Next | Request::Previous | Request::OpenFile(_)) => self.asked.set(None),
            _ => {}
        }
        Outcome {
            reply: (!call.no_reply_expected()).then_some(reply),
            request,
        }
    }

    fn dispatch(&self, call: &Message, now: Instant) -> Answer {
        let path = call.path.as_deref().unwrap_or_default();
        let member = call.member.as_deref().unwrap_or_default();
        let interface = call.interface.as_deref();
        let is = |name: &str| interface.is_none_or(|i| i == name);
        let sig = call.signature();

        // Peer answers on every path.
        if is(PEER) && matches!(member, "Ping" | "GetMachineId") {
            expect_args(&sig, "")?;
            return match member {
                "Ping" => done(),
                _ => match &self.machine_id {
                    Some(id) => Ok((vec![Value::str(id)], None)),
                    None => Err((errors::FAILED, "no machine id".into())),
                },
            };
        }
        if path != OBJECT_PATH {
            if is(INTROSPECTABLE) && member == "Introspect" {
                if let Some(xml) = introspect::parent_node(path) {
                    expect_args(&sig, "")?;
                    return Ok((vec![Value::str(xml)], None));
                }
            }
            return Err((errors::UNKNOWN_OBJECT, format!("no object at {path}")));
        }

        match (interface, member) {
            (Some(INTROSPECTABLE) | None, "Introspect") => {
                expect_args(&sig, "")?;
                Ok((vec![Value::str(introspect::PLAYER_NODE)], None))
            }
            (Some(PROPERTIES) | None, "Get") => {
                expect_args(&sig, "ss")?;
                let (iface, name) = (arg_str(call, 0), arg_str(call, 1));
                let v = self.property(iface, name, now)?;
                Ok((vec![Value::variant(v)], None))
            }
            (Some(PROPERTIES) | None, "GetAll") => {
                expect_args(&sig, "s")?;
                let iface = arg_str(call, 0);
                let names: &[&str] = match iface {
                    ROOT_INTERFACE => &ROOT_PROPERTIES,
                    PLAYER_INTERFACE => &PLAYER_PROPERTIES,
                    PROPERTIES | INTROSPECTABLE | PEER => &[],
                    _ => return Err(unknown_interface(iface)),
                };
                let mut all = Vec::new();
                for name in names {
                    all.push((name.to_string(), self.property(iface, name, now)?));
                }
                Ok((vec![Value::property_map(all)], None))
            }
            (Some(PROPERTIES) | None, "Set") => {
                expect_args(&sig, "ssv")?;
                let (iface, name) = (arg_str(call, 0), arg_str(call, 1));
                let value = call.body.get(2).map(Value::unwrap_variant);
                self.set_property(iface, name, value)
                    .map(|request| (Vec::new(), request))
            }
            (Some(ROOT_INTERFACE) | None, "Raise") => {
                expect_args(&sig, "")?;
                Ok((Vec::new(), self.root.can_raise.then_some(Request::Raise)))
            }
            (Some(ROOT_INTERFACE) | None, "Quit") => {
                expect_args(&sig, "")?;
                Ok((Vec::new(), self.root.can_quit.then_some(Request::Quit)))
            }
            (Some(PLAYER_INTERFACE) | None, _) => self.player_method(call, member, &sig, now),
            (Some(other), _) if !KNOWN_INTERFACES.contains(&other) => Err(unknown_interface(other)),
            _ => Err((
                errors::UNKNOWN_METHOD,
                format!("no method {member} with signature \"{sig}\""),
            )),
        }
    }

    fn player_method(&self, call: &Message, member: &str, sig: &str, now: Instant) -> Answer {
        let p = &self.player;
        let simple = |allowed: bool, request: Request| -> Answer {
            expect_args(sig, "")?;
            Ok((Vec::new(), allowed.then_some(request)))
        };
        match member {
            "Next" => simple(p.can_go_next, Request::Next),
            "Previous" => simple(p.can_go_previous, Request::Previous),
            "Pause" => simple(p.can_pause, Request::Pause),
            "Play" => simple(p.can_play, Request::Play),
            "Stop" => simple(p.status != PlaybackStatus::Stopped, Request::Stop),
            "PlayPause" => {
                expect_args(sig, "")?;
                if !p.can_pause {
                    // The specification: no effect, and an error.
                    return Err((errors::NOT_SUPPORTED, "nothing to play or pause".into()));
                }
                Ok((Vec::new(), Some(Request::PlayPause)))
            }
            "Seek" => {
                expect_args(sig, "x")?;
                let Some(Value::I64(offset)) = call.body.first() else {
                    return Err(invalid_args());
                };
                if !p.can_seek || p.metadata.is_none() {
                    return done();
                }
                let target = self.seek_from_us(now).saturating_add(*offset).max(0);
                let request = match self.length_us() {
                    // Past the end acts like Next.
                    Some(l) if target > l => p.can_go_next.then_some(Request::Next),
                    _ => Some(Request::SetPosition(target)),
                };
                Ok((Vec::new(), request))
            }
            "SetPosition" => {
                expect_args(sig, "ox")?;
                let (Some(Value::ObjPath(track)), Some(Value::I64(position))) =
                    (call.body.first(), call.body.get(1))
                else {
                    return Err(invalid_args());
                };
                // A stale track id, a negative position or one past the end: no effect.
                let fits = *position >= 0 && self.length_us().is_none_or(|l| *position <= l);
                let current = self.track_id() == Some(track.as_str());
                Ok((
                    Vec::new(),
                    (p.can_seek && current && fits).then_some(Request::SetPosition(*position)),
                ))
            }
            "OpenUri" => {
                expect_args(sig, "s")?;
                let uri = arg_str(call, 0);
                match path_of_file_uri(uri) {
                    Some(path) => Ok((Vec::new(), Some(Request::OpenFile(path)))),
                    None => Err((
                        errors::NOT_SUPPORTED,
                        format!("only file:// URIs can be opened, not {uri}"),
                    )),
                }
            }
            _ => Err((
                errors::UNKNOWN_METHOD,
                format!("no method {member} with signature \"{sig}\""),
            )),
        }
    }

    fn property(
        &self,
        iface: &str,
        name: &str,
        now: Instant,
    ) -> Result<Value, (&'static str, String)> {
        let v = match iface {
            ROOT_INTERFACE => root_property(&self.root, name),
            PLAYER_INTERFACE if name == "Position" => Some(Value::I64(self.position_us(now))),
            PLAYER_INTERFACE => player_property(&self.player, name),
            _ => return Err(unknown_interface(iface)),
        };
        v.ok_or_else(|| {
            (
                errors::UNKNOWN_PROPERTY,
                format!("no property {iface}.{name}"),
            )
        })
    }

    fn set_property(
        &self,
        iface: &str,
        name: &str,
        value: Option<&Value>,
    ) -> Result<Option<Request>, (&'static str, String)> {
        let read_only = || Err((errors::PROPERTY_READ_ONLY, format!("{name} is read-only")));
        match iface {
            ROOT_INTERFACE => {
                if ROOT_PROPERTIES.contains(&name) {
                    read_only()
                } else {
                    Err((errors::UNKNOWN_PROPERTY, format!("no property {name}")))
                }
            }
            PLAYER_INTERFACE => match (name, value) {
                ("LoopStatus", Some(Value::Str(s))) => LoopStatus::parse(s)
                    .map(|l| Some(Request::SetLoop(l)))
                    .ok_or_else(invalid_args),
                ("Shuffle", Some(Value::Bool(b))) => Ok(Some(Request::SetShuffle(*b))),
                ("Volume", Some(Value::F64(v))) if v.is_finite() => {
                    // A negative volume is taken as 0, by the specification.
                    Ok(Some(Request::SetVolume(v.max(0.0))))
                }
                // Only the normal rate is played; 0 means pause, by the specification.
                ("Rate", Some(Value::F64(r))) if *r == 0.0 => {
                    Ok(self.player.can_pause.then_some(Request::Pause))
                }
                ("Rate", Some(Value::F64(r))) if r.is_finite() => Ok(None),
                ("LoopStatus" | "Shuffle" | "Volume" | "Rate", _) => Err(invalid_args()),
                _ if PLAYER_PROPERTIES.contains(&name) => read_only(),
                _ => Err((errors::UNKNOWN_PROPERTY, format!("no property {name}"))),
            },
            _ => Err(unknown_interface(iface)),
        }
    }
}

type Answer = Result<(Vec<Value>, Option<Request>), (&'static str, String)>;

fn done() -> Answer {
    Ok((Vec::new(), None))
}

fn expect_args(got: &str, want: &str) -> Result<(), (&'static str, String)> {
    if got == want {
        Ok(())
    } else {
        Err((
            errors::INVALID_ARGS,
            format!("expected arguments \"{want}\", got \"{got}\""),
        ))
    }
}

fn invalid_args() -> (&'static str, String) {
    (errors::INVALID_ARGS, "invalid argument".into())
}

fn unknown_interface(iface: &str) -> (&'static str, String) {
    (errors::UNKNOWN_INTERFACE, format!("no interface {iface}"))
}

/// The call's argument `i` as text (the signature was checked before).
fn arg_str(call: &Message, i: usize) -> &str {
    call.body.get(i).and_then(Value::as_str).unwrap_or_default()
}

const KNOWN_INTERFACES: [&str; 5] = [
    ROOT_INTERFACE,
    PLAYER_INTERFACE,
    PROPERTIES,
    INTROSPECTABLE,
    PEER,
];

const ROOT_PROPERTIES: [&str; 7] = [
    "CanQuit",
    "CanRaise",
    "HasTrackList",
    "Identity",
    "DesktopEntry",
    "SupportedUriSchemes",
    "SupportedMimeTypes",
];

const PLAYER_PROPERTIES: [&str; 15] = [
    "PlaybackStatus",
    "LoopStatus",
    "Rate",
    "Shuffle",
    "Metadata",
    "Volume",
    "Position",
    "MinimumRate",
    "MaximumRate",
    "CanGoNext",
    "CanGoPrevious",
    "CanPlay",
    "CanPause",
    "CanSeek",
    "CanControl",
];

/// The player's properties that `PropertiesChanged` reports. Not `Position` (clients compute it,
/// and `Seeked` tells jumps), and not the ones that never change (the rates, `CanControl`).
const PLAYER_SIGNALLED: [&str; 10] = [
    "PlaybackStatus",
    "LoopStatus",
    "Shuffle",
    "Metadata",
    "Volume",
    "CanGoNext",
    "CanGoPrevious",
    "CanPlay",
    "CanPause",
    "CanSeek",
];

fn root_property(r: &RootState, name: &str) -> Option<Value> {
    Some(match name {
        "CanQuit" => Value::Bool(r.can_quit),
        "CanRaise" => Value::Bool(r.can_raise),
        "HasTrackList" => Value::Bool(false),
        "Identity" => Value::str(&r.identity),
        "DesktopEntry" => Value::str(r.desktop_entry.as_deref()?),
        "SupportedUriSchemes" => Value::strings(&r.uri_schemes),
        "SupportedMimeTypes" => Value::strings(&r.mime_types),
        _ => return None,
    })
}

/// A player property's value (all but `Position`, which depends on the time).
fn player_property(p: &PlayerState, name: &str) -> Option<Value> {
    Some(match name {
        "PlaybackStatus" => Value::str(p.status.as_str()),
        "LoopStatus" => Value::str(p.loop_status.as_str()),
        "Rate" | "MinimumRate" | "MaximumRate" => Value::F64(1.0),
        "Shuffle" => Value::Bool(p.shuffle),
        "Metadata" => match &p.metadata {
            Some(m) => m.to_value(),
            None => Value::Dict(Type::Str, Type::Variant, Vec::new()),
        },
        "Volume" => Value::F64(p.volume),
        "CanGoNext" => Value::Bool(p.can_go_next),
        "CanGoPrevious" => Value::Bool(p.can_go_previous),
        "CanPlay" => Value::Bool(p.can_play),
        "CanPause" => Value::Bool(p.can_pause),
        "CanSeek" => Value::Bool(p.can_seek),
        "CanControl" => Value::Bool(true),
        _ => return None,
    })
}

fn properties_changed(interface: &str, changed: Vec<(String, Value)>) -> Message {
    Message::signal(
        OBJECT_PATH,
        PROPERTIES,
        "PropertiesChanged",
        vec![
            Value::str(interface),
            Value::property_map(changed),
            Value::strings::<&str>(&[]),
        ],
    )
}

/// The object path naming a track whose app id is `id`: the id itself when it is made of letters
/// and digits only (prefixed `i`), else its UTF-8 bytes in hex (prefixed `x`), so no two ids share
/// a path.
pub fn track_object_path(id: &str) -> String {
    if !id.is_empty() && id.len() <= 128 && id.bytes().all(|b| b.is_ascii_alphanumeric()) {
        format!("{TRACK_PATH_PREFIX}i{id}")
    } else {
        let hex: String = id.bytes().map(|b| format!("{b:02x}")).collect();
        format!("{TRACK_PATH_PREFIX}x{hex}")
    }
}

/// A `file://` URI for an absolute local path, every byte but the unreserved ones (RFC 3986) and
/// `/` percent-encoded. `None` for a relative path.
pub fn file_uri(path: &Path) -> Option<String> {
    if !path.is_absolute() {
        return None;
    }
    let bytes = path_bytes(path);
    let mut out = String::with_capacity(7 + bytes.len());
    out.push_str("file://");
    for b in bytes.iter().copied() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~' | b'/') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    Some(out)
}

/// The local path a `file://` URI names (with an empty host or `localhost`); `None` for other
/// schemes, other hosts or a broken escape.
pub fn path_of_file_uri(uri: &str) -> Option<PathBuf> {
    let scheme_end = uri.find(':')?;
    if !uri[..scheme_end].eq_ignore_ascii_case("file") {
        return None;
    }
    let rest = uri[scheme_end + 1..].strip_prefix("//")?;
    let slash = rest.find('/')?;
    let host = &rest[..slash];
    if !(host.is_empty() || host.eq_ignore_ascii_case("localhost")) {
        return None;
    }
    let mut path = &rest[slash..];
    if let Some(cut) = path.find(['?', '#']) {
        path = &path[..cut];
    }
    let b = path.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    if out.contains(&0) {
        return None;
    }
    Some(path_from_bytes(out))
}

#[cfg(unix)]
fn path_bytes(path: &Path) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    path.as_os_str().as_bytes().to_vec()
}

#[cfg(not(unix))]
fn path_bytes(path: &Path) -> Vec<u8> {
    path.to_string_lossy().replace('\\', "/").into_bytes()
}

#[cfg(unix)]
fn path_from_bytes(bytes: Vec<u8>) -> PathBuf {
    use std::os::unix::ffi::OsStringExt;
    PathBuf::from(std::ffi::OsString::from_vec(bytes))
}

#[cfg(not(unix))]
fn path_from_bytes(bytes: Vec<u8>) -> PathBuf {
    PathBuf::from(String::from_utf8_lossy(&bytes).into_owned())
}
