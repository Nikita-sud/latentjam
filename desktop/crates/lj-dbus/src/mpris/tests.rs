// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The MPRIS model's answers and signals, then the whole service against a fake bus.

use std::time::{Duration, Instant};

use super::*;

fn root() -> RootState {
    RootState {
        identity: "LatentJam".into(),
        desktop_entry: Some("latentjam".into()),
        can_quit: false,
        can_raise: false,
        uri_schemes: vec!["file".into()],
        mime_types: vec!["audio/flac".into()],
    }
}

fn track(id: &str) -> Metadata {
    Metadata {
        track_id: track_object_path(id),
        length_us: Some(200_000_000),
        art_url: None,
        title: Some("Song".into()),
        artists: vec!["A".into(), "B".into()],
        album: Some("Album".into()),
        album_artists: vec!["A".into()],
        genres: vec!["Rock".into(), "Pop".into()],
        track_number: Some(3),
        disc_number: Some(1),
        url: Some("file:///music/song.flac".into()),
    }
}

fn playing(id: &str, position_us: i64) -> PlayerState {
    PlayerState {
        status: PlaybackStatus::Playing,
        metadata: Some(track(id)),
        position_us,
        can_go_next: true,
        can_go_previous: true,
        can_play: true,
        can_pause: true,
        can_seek: true,
        ..PlayerState::default()
    }
}

fn call(interface: &str, member: &str, body: Vec<Value>) -> Message {
    let mut m = Message::method_call(BUS_NAME, OBJECT_PATH, interface, member, body);
    m.serial = 5;
    m.sender = Some(":1.99".into());
    m
}

fn get(model: &Model, interface: &str, name: &str, now: Instant) -> Value {
    let out = model.handle(
        &call(
            PROPERTIES,
            "Get",
            vec![Value::str(interface), Value::str(name)],
        ),
        now,
    );
    let reply = out.reply.unwrap();
    assert_eq!(reply.kind, Kind::MethodReturn, "{reply:?}");
    reply.body[0].unwrap_variant().clone()
}

fn error_name(out: &Outcome) -> Option<&str> {
    out.reply.as_ref().and_then(|r| r.error_name.as_deref())
}

/// The names a `PropertiesChanged` signal reports.
fn changed_names(m: &Message) -> Vec<String> {
    assert_eq!(m.member.as_deref(), Some("PropertiesChanged"));
    match &m.body[1] {
        Value::Dict(_, _, entries) => entries
            .iter()
            .map(|(k, _)| k.as_str().unwrap().to_string())
            .collect(),
        _ => panic!(),
    }
}

#[test]
fn metadata_has_lists_as_lists_and_leaves_out_what_is_unknown() {
    let v = track("abc123").to_value();
    assert_eq!(
        v.dict_get("mpris:trackid").unwrap().unwrap_variant(),
        &Value::ObjPath("/org/latentjam/track/iabc123".into())
    );
    assert_eq!(
        v.dict_get("xesam:artist").unwrap().unwrap_variant(),
        &Value::strings(&["A", "B"])
    );
    assert_eq!(
        v.dict_get("xesam:genre").unwrap().unwrap_variant(),
        &Value::strings(&["Rock", "Pop"])
    );
    assert_eq!(
        v.dict_get("mpris:length").unwrap().unwrap_variant(),
        &Value::I64(200_000_000)
    );
    assert_eq!(
        v.dict_get("xesam:trackNumber").unwrap().unwrap_variant(),
        &Value::I32(3)
    );
    assert_eq!(v.value_type().signature(), "a{sv}");
    let bare = Metadata {
        track_id: track_object_path("x"),
        ..Metadata::default()
    }
    .to_value();
    assert!(bare.dict_get("xesam:artist").is_none());
    assert!(bare.dict_get("mpris:length").is_none());
    assert!(bare.dict_get("mpris:artUrl").is_none());
}

/// Some files' tags keep the terminator of a C string.
#[test]
fn a_nul_in_a_tag_does_not_keep_the_song_from_the_panel() {
    let state = |title: &str, artist: &str| PlayerState {
        metadata: Some(Metadata {
            title: Some(title.into()),
            artists: vec![artist.into(), "\0".into()],
            genres: vec!["\0".into()],
            ..track("t1")
        }),
        ..playing("t1", 0)
    };
    let of = |state: PlayerState| state.metadata.unwrap().to_value();
    let clean = Metadata {
        title: Some("Song".into()),
        artists: vec!["A".into()],
        genres: Vec::new(),
        ..track("t1")
    };
    assert_eq!(of(state("Song\0", "A\0")), clean.to_value());
    let now = Instant::now();
    let mut model = Model::new(root(), PlayerState::default(), now);
    let signals = model.set_player(state("Song\0", "A\0"), now);
    assert_eq!(signals.len(), 1);
    assert!(signals[0].encode(1).is_ok());
}

#[test]
fn track_paths_are_valid_and_distinct() {
    let ids = ["abc", "a/b", "ä", "", "x61", "i", "a b"];
    let paths: Vec<String> = ids.iter().map(|i| track_object_path(i)).collect();
    for p in &paths {
        assert!(is_object_path(p), "{p}");
    }
    let mut unique = paths.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(unique.len(), paths.len());
    assert_eq!(track_object_path("a/b"), "/org/latentjam/track/x612f62");
}

// The bus and its file addresses are Unix paths: on Windows they are not absolute.
#[cfg(unix)]
#[test]
fn file_uris_are_percent_encoded_and_read_back() {
    let p = Path::new("/home/me/Музыка/a b#1%.flac");
    let uri = file_uri(p).unwrap();
    assert_eq!(
        uri,
        "file:///home/me/%D0%9C%D1%83%D0%B7%D1%8B%D0%BA%D0%B0/a%20b%231%25.flac"
    );
    assert_eq!(path_of_file_uri(&uri).unwrap(), p);
    assert_eq!(
        path_of_file_uri("file://localhost/x/y").unwrap(),
        Path::new("/x/y")
    );
    assert!(file_uri(Path::new("relative")).is_none());
    for bad in [
        "http://x/y",
        "file://host/x",
        "file:relative",
        "file:///a%2",
        "file:///a%00b",
        "",
    ] {
        assert!(path_of_file_uri(bad).is_none(), "{bad}");
    }
}

#[test]
fn get_all_lists_every_property_and_get_reads_one() {
    let t0 = Instant::now();
    let model = Model::new(root(), playing("t1", 10_000_000), t0);
    let out = model.handle(
        &call(PROPERTIES, "GetAll", vec![Value::str(PLAYER_INTERFACE)]),
        t0,
    );
    let reply = out.reply.unwrap();
    assert_eq!(reply.signature(), "a{sv}");
    for name in PLAYER_PROPERTIES {
        assert!(reply.body[0].dict_get(name).is_some(), "{name}");
    }
    let out = model.handle(
        &call(PROPERTIES, "GetAll", vec![Value::str(ROOT_INTERFACE)]),
        t0,
    );
    let all = &out.reply.unwrap().body[0];
    assert_eq!(
        all.dict_get("Identity").unwrap().unwrap_variant(),
        &Value::str("LatentJam")
    );
    assert_eq!(
        all.dict_get("HasTrackList").unwrap().unwrap_variant(),
        &Value::Bool(false)
    );
    assert_eq!(
        get(&model, PLAYER_INTERFACE, "PlaybackStatus", t0),
        Value::str("Playing")
    );
    assert_eq!(get(&model, PLAYER_INTERFACE, "Rate", t0), Value::F64(1.0));
    assert_eq!(
        get(&model, PLAYER_INTERFACE, "MaximumRate", t0),
        Value::F64(1.0)
    );
    let out = model.handle(
        &call(
            PROPERTIES,
            "Get",
            vec![Value::str(PLAYER_INTERFACE), Value::str("Nope")],
        ),
        t0,
    );
    assert_eq!(error_name(&out), Some(errors::UNKNOWN_PROPERTY));
    let out = model.handle(
        &call(PROPERTIES, "GetAll", vec![Value::str("org.example.Nope")]),
        t0,
    );
    assert_eq!(error_name(&out), Some(errors::UNKNOWN_INTERFACE));
}

#[test]
fn position_runs_on_while_playing_and_stops_at_the_end() {
    let t0 = Instant::now();
    let mut model = Model::new(root(), playing("t1", 10_000_000), t0);
    let later = t0 + Duration::from_millis(2500);
    assert_eq!(
        get(&model, PLAYER_INTERFACE, "Position", later),
        Value::I64(12_500_000)
    );
    assert_eq!(
        model.position_us(t0 + Duration::from_secs(1000)),
        200_000_000
    );
    let mut paused = playing("t1", 12_500_000);
    paused.status = PlaybackStatus::Paused;
    model.set_player(paused, later);
    assert_eq!(
        model.position_us(later + Duration::from_secs(60)),
        12_500_000
    );
}

#[test]
fn properties_changed_only_for_real_changes() {
    let t0 = Instant::now();
    let mut model = Model::new(root(), PlayerState::default(), t0);
    // A track starts: everything about it changes at once, in one signal.
    let signals = model.set_player(playing("t1", 0), t0);
    assert_eq!(signals.len(), 1);
    let mut names = changed_names(&signals[0]);
    names.sort();
    assert_eq!(
        names,
        [
            "CanGoNext",
            "CanGoPrevious",
            "CanPause",
            "CanPlay",
            "CanSeek",
            "Metadata",
            "PlaybackStatus"
        ]
    );
    assert_eq!(signals[0].body[0], Value::str(PLAYER_INTERFACE));
    // The same state again, a second later, a second further on: nothing to say.
    let t1 = t0 + Duration::from_secs(1);
    assert!(model.set_player(playing("t1", 1_000_000), t1).is_empty());
    // Many handovers while playing: still nothing.
    for s in 2..30 {
        let t = t0 + Duration::from_secs(s);
        assert!(model
            .set_player(playing("t1", s as i64 * 1_000_000), t)
            .is_empty());
    }
    // Paused: one change.
    let t = t0 + Duration::from_secs(30);
    let mut paused = playing("t1", 30_000_000);
    paused.status = PlaybackStatus::Paused;
    let signals = model.set_player(paused.clone(), t);
    assert_eq!(signals.len(), 1);
    assert_eq!(changed_names(&signals[0]), ["PlaybackStatus"]);
    // Volume and shuffle.
    paused.volume = 0.5;
    paused.shuffle = true;
    let signals = model.set_player(paused.clone(), t);
    let mut names = changed_names(&signals[0]);
    names.sort();
    assert_eq!(names, ["Shuffle", "Volume"]);
    // The cover arrives later than the track: Metadata changes.
    if let Some(m) = paused.metadata.as_mut() {
        m.art_url = Some("file:///cache/c.jpg".into());
    }
    let signals = model.set_player(paused.clone(), t);
    assert_eq!(changed_names(&signals[0]), ["Metadata"]);
    assert!(model.set_player(paused, t).is_empty());
}

#[test]
fn seeked_is_sent_for_jumps_not_for_the_clock() {
    let t0 = Instant::now();
    let mut model = Model::new(root(), playing("t1", 0), t0);
    // Within the slack of the clock: nothing.
    let t = t0 + Duration::from_secs(10);
    assert!(model.set_player(playing("t1", 10_400_000), t).is_empty());
    // A jump forward.
    let signals = model.set_player(playing("t1", 60_000_000), t);
    assert_eq!(signals.len(), 1);
    assert_eq!(signals[0].member.as_deref(), Some("Seeked"));
    assert_eq!(signals[0].body, vec![Value::I64(60_000_000)]);
    // Back to the start of the same track.
    let signals = model.set_player(playing("t1", 0), t);
    assert_eq!(signals[0].member.as_deref(), Some("Seeked"));
    // A new track from its start: Metadata, no Seeked.
    let signals = model.set_player(playing("t2", 0), t);
    assert_eq!(signals.len(), 1);
    assert_eq!(changed_names(&signals[0]), ["Metadata"]);
    // A new track resumed in its middle: Metadata, then Seeked.
    let signals = model.set_player(playing("t3", 90_000_000), t);
    assert_eq!(signals.len(), 2);
    assert_eq!(signals[1].member.as_deref(), Some("Seeked"));
}

#[test]
fn at_rest_every_moved_position_is_told() {
    let t0 = Instant::now();
    let paused = |position_us: i64| PlayerState {
        status: PlaybackStatus::Paused,
        ..playing("t1", position_us)
    };
    let mut model = Model::new(root(), paused(10_000_000), t0);
    let t = t0 + Duration::from_secs(5);
    assert!(model.set_player(paused(10_000_000), t).is_empty());
    let signals = model.set_player(paused(10_500_000), t);
    assert_eq!(signals.len(), 1);
    assert_eq!(signals[0].member.as_deref(), Some("Seeked"));
    assert_eq!(signals[0].body, vec![Value::I64(10_500_000)]);
}

/// A client's keys come faster than the player tells of each.
#[test]
fn quick_relative_seeks_add_up() {
    let t0 = Instant::now();
    let seek = |model: &Model, offset: i64, at: Instant| {
        let body = vec![Value::I64(offset)];
        model
            .handle(&call(PLAYER_INTERFACE, "Seek", body), at)
            .request
    };
    let paused = |position_us: i64| PlayerState {
        status: PlaybackStatus::Paused,
        ..playing("t1", position_us)
    };
    let ms = |n: u64| t0 + Duration::from_millis(n);
    let mut model = Model::new(root(), paused(0), t0);
    assert_eq!(
        seek(&model, 10_000_000, ms(0)),
        Some(Request::SetPosition(10_000_000))
    );
    assert_eq!(
        seek(&model, 10_000_000, ms(50)),
        Some(Request::SetPosition(20_000_000))
    );
    // The player's word of the first one: the second is still on its way.
    model.set_player(paused(10_000_000), ms(60));
    assert_eq!(
        get(&model, PLAYER_INTERFACE, "Position", ms(60)),
        Value::I64(10_000_000)
    );
    assert_eq!(
        seek(&model, 10_000_000, ms(70)),
        Some(Request::SetPosition(30_000_000))
    );
    // There; then moved elsewhere by the player's own window.
    model.set_player(paused(30_000_000), ms(100));
    model.set_player(paused(90_000_000), ms(200));
    assert_eq!(
        seek(&model, -5_000_000, ms(210)),
        Some(Request::SetPosition(85_000_000))
    );
    // Never done: the position told counts again.
    assert_eq!(
        seek(&model, -5_000_000, ms(5_000)),
        Some(Request::SetPosition(85_000_000))
    );
    // While playing the position asked for runs on, and another track begins anew.
    let mut model = Model::new(root(), playing("t1", 0), t0);
    seek(&model, 10_000_000, ms(0));
    assert_eq!(
        seek(&model, 10_000_000, ms(500)),
        Some(Request::SetPosition(20_500_000))
    );
    model.set_player(playing("t2", 0), ms(600));
    assert_eq!(
        seek(&model, 10_000_000, ms(600)),
        Some(Request::SetPosition(10_000_000))
    );
}

#[test]
fn methods_become_requests_by_the_specifications_rules() {
    let t0 = Instant::now();
    let mut model = Model::new(root(), playing("t1", 10_000_000), t0);
    let request = |model: &Model, member: &str, body: Vec<Value>| {
        let out = model.handle(&call(PLAYER_INTERFACE, member, body), t0);
        assert_eq!(
            out.reply.as_ref().unwrap().kind,
            Kind::MethodReturn,
            "{out:?}"
        );
        out.request
    };
    assert_eq!(
        request(&model, "PlayPause", vec![]),
        Some(Request::PlayPause)
    );
    assert_eq!(request(&model, "Next", vec![]), Some(Request::Next));
    assert_eq!(request(&model, "Stop", vec![]), Some(Request::Stop));
    assert_eq!(
        request(&model, "Seek", vec![Value::I64(5_000_000)]),
        Some(Request::SetPosition(15_000_000))
    );
    assert_eq!(
        request(&model, "Seek", vec![Value::I64(-60_000_000)]),
        Some(Request::SetPosition(0))
    );
    // Past the end is Next.
    assert_eq!(
        request(&model, "Seek", vec![Value::I64(500_000_000)]),
        Some(Request::Next)
    );
    let current = Value::ObjPath(track_object_path("t1"));
    assert_eq!(
        request(&model, "SetPosition", vec![current.clone(), Value::I64(42)]),
        Some(Request::SetPosition(42))
    );
    // A stale track, a negative position, one past the end: no effect, no error.
    let stale = Value::ObjPath(track_object_path("t0"));
    assert_eq!(
        request(&model, "SetPosition", vec![stale, Value::I64(42)]),
        None
    );
    assert_eq!(
        request(&model, "SetPosition", vec![current.clone(), Value::I64(-1)]),
        None
    );
    assert_eq!(
        request(
            &model,
            "SetPosition",
            vec![current, Value::I64(200_000_001)]
        ),
        None
    );
    assert_eq!(
        request(&model, "OpenUri", vec![Value::str("file:///m/a%20b.flac")]),
        Some(Request::OpenFile("/m/a b.flac".into()))
    );
    let out = model.handle(
        &call(
            PLAYER_INTERFACE,
            "OpenUri",
            vec![Value::str("https://x/y.mp3")],
        ),
        t0,
    );
    assert_eq!(error_name(&out), Some(errors::NOT_SUPPORTED));
    // Wrong arguments.
    let out = model.handle(&call(PLAYER_INTERFACE, "Seek", vec![Value::I32(1)]), t0);
    assert_eq!(error_name(&out), Some(errors::INVALID_ARGS));
    // Raise and Quit only once the program says it can.
    assert_eq!(
        model
            .handle(&call(ROOT_INTERFACE, "Raise", vec![]), t0)
            .request,
        None
    );
    model.set_root(RootState {
        can_raise: true,
        can_quit: true,
        ..root()
    });
    assert_eq!(
        model
            .handle(&call(ROOT_INTERFACE, "Quit", vec![]), t0)
            .request,
        Some(Request::Quit)
    );
    // Nothing loaded: no PlayPause (an error), no Next, no Seek.
    model.set_player(PlayerState::default(), t0);
    let out = model.handle(&call(PLAYER_INTERFACE, "PlayPause", vec![]), t0);
    assert_eq!(error_name(&out), Some(errors::NOT_SUPPORTED));
    assert_eq!(out.request, None);
    assert_eq!(request(&model, "Next", vec![]), None);
    assert_eq!(request(&model, "Seek", vec![Value::I64(1)]), None);
    assert_eq!(request(&model, "Stop", vec![]), None);
}

#[test]
fn properties_are_set_through_requests() {
    let t0 = Instant::now();
    let model = Model::new(root(), playing("t1", 0), t0);
    let set = |iface: &str, name: &str, v: Value| {
        model.handle(
            &call(
                PROPERTIES,
                "Set",
                vec![Value::str(iface), Value::str(name), Value::variant(v)],
            ),
            t0,
        )
    };
    assert_eq!(
        set(PLAYER_INTERFACE, "LoopStatus", Value::str("Playlist")).request,
        Some(Request::SetLoop(LoopStatus::Playlist))
    );
    assert_eq!(
        set(PLAYER_INTERFACE, "Shuffle", Value::Bool(true)).request,
        Some(Request::SetShuffle(true))
    );
    assert_eq!(
        set(PLAYER_INTERFACE, "Volume", Value::F64(-0.5)).request,
        Some(Request::SetVolume(0.0))
    );
    assert_eq!(
        set(PLAYER_INTERFACE, "Rate", Value::F64(0.0)).request,
        Some(Request::Pause)
    );
    let out = set(PLAYER_INTERFACE, "Rate", Value::F64(2.0));
    assert_eq!((error_name(&out), out.request.clone()), (None, None));
    let out = set(PLAYER_INTERFACE, "LoopStatus", Value::str("Forever"));
    assert_eq!(error_name(&out), Some(errors::INVALID_ARGS));
    let out = set(PLAYER_INTERFACE, "Volume", Value::str("loud"));
    assert_eq!(error_name(&out), Some(errors::INVALID_ARGS));
    let out = set(PLAYER_INTERFACE, "PlaybackStatus", Value::str("Paused"));
    assert_eq!(error_name(&out), Some(errors::PROPERTY_READ_ONLY));
    let out = set(ROOT_INTERFACE, "Identity", Value::str("x"));
    assert_eq!(error_name(&out), Some(errors::PROPERTY_READ_ONLY));
    let out = set(ROOT_INTERFACE, "Fullscreen", Value::Bool(true));
    assert_eq!(error_name(&out), Some(errors::UNKNOWN_PROPERTY));
}

#[test]
fn introspection_peer_and_unknown_calls() {
    let t0 = Instant::now();
    let mut model = Model::new(root(), PlayerState::default(), t0);
    let out = model.handle(&call(INTROSPECTABLE, "Introspect", vec![]), t0);
    let xml = out.reply.unwrap().body[0].as_str().unwrap().to_string();
    assert!(xml.contains("<interface name=\"org.mpris.MediaPlayer2.Player\">"));
    assert!(xml.contains("<signal name=\"Seeked\">"));
    for name in PLAYER_PROPERTIES.iter().chain(ROOT_PROPERTIES.iter()) {
        assert!(
            xml.contains(&format!("<property name=\"{name}\"")),
            "{name}"
        );
    }
    let mut at_root = call(INTROSPECTABLE, "Introspect", vec![]);
    at_root.path = Some("/".into());
    let out = model.handle(&at_root, t0);
    assert!(out.reply.unwrap().body[0]
        .as_str()
        .unwrap()
        .contains("<node name=\"org\"/>"));
    at_root.path = Some("/elsewhere".into());
    assert_eq!(
        error_name(&model.handle(&at_root, t0)),
        Some(errors::UNKNOWN_OBJECT)
    );

    let ping = call(PEER, "Ping", vec![]);
    assert_eq!(
        model.handle(&ping, t0).reply.unwrap().kind,
        Kind::MethodReturn
    );
    let id = call(PEER, "GetMachineId", vec![]);
    assert_eq!(error_name(&model.handle(&id, t0)), Some(errors::FAILED));
    model.set_machine_id(Some("0123456789abcdef0123456789abcdef".into()));
    assert_eq!(
        model.handle(&id, t0).reply.unwrap().body,
        vec![Value::str("0123456789abcdef0123456789abcdef")]
    );

    let out = model.handle(&call(PLAYER_INTERFACE, "Dance", vec![]), t0);
    assert_eq!(error_name(&out), Some(errors::UNKNOWN_METHOD));
    let out = model.handle(&call("org.example.Nope", "X", vec![]), t0);
    assert_eq!(error_name(&out), Some(errors::UNKNOWN_INTERFACE));
    // A call without an interface is matched by its name.
    let mut bare = call(PLAYER_INTERFACE, "Play", vec![]);
    bare.interface = None;
    assert_eq!(
        model.handle(&bare, t0).reply.unwrap().kind,
        Kind::MethodReturn
    );
    // No reply when none is wanted; signals and replies are not answered.
    let mut quiet = call(PLAYER_INTERFACE, "Dance", vec![]);
    quiet.flags = crate::message::NO_REPLY_EXPECTED;
    assert!(model.handle(&quiet, t0).reply.is_none());
    let signal = Message::signal("/", "a.b", "C", vec![]);
    assert!(model.handle(&signal, t0).reply.is_none());
}

#[test]
fn root_changes_are_signalled_once() {
    let t0 = Instant::now();
    let mut model = Model::new(root(), PlayerState::default(), t0);
    assert!(model.set_root(root()).is_empty());
    let signals = model.set_root(RootState {
        can_raise: true,
        ..root()
    });
    assert_eq!(changed_names(&signals[0]), ["CanRaise"]);
    assert_eq!(signals[0].body[0], Value::str(ROOT_INTERFACE));
}

#[test]
fn announce_tells_every_signalled_property_as_it_stands() {
    let now = Instant::now();
    let mut model = Model::new(root(), PlayerState::default(), now);
    let _ = model.set_player(playing("t1", 0), now);
    let m = model.announce();
    assert_eq!(m.member.as_deref(), Some("PropertiesChanged"));
    assert_eq!(m.body[0].as_str(), Some(PLAYER_INTERFACE));
    assert_eq!(changed_names(&m), PLAYER_SIGNALLED.map(String::from));
    assert_eq!(
        m.body[1]
            .dict_get("PlaybackStatus")
            .unwrap()
            .unwrap_variant(),
        &Value::str("Playing")
    );
}

#[cfg(unix)]
mod over_a_socket {
    //! The service against a fake bus: the test is the bus and, through it, a client.
    //!
    //! Not on macOS, where a read that begins while its socket is being shut down may sleep on for
    //! ever (38 of 10,000 in a program of the standard library alone; none of 30,000 on Linux).
    //! Dropping the service and losing the bus both wait for that read. The program talks to a
    //! session bus on Linux only; `--ignored` runs them on a Mac.

    use std::sync::mpsc;

    use super::*;
    use crate::bus::tests::{pair, FakeBus};
    use crate::bus::PRIMARY_OWNER;

    fn client_call(fake: &mut FakeBus, interface: &str, member: &str, body: Vec<Value>) -> Message {
        let mut m = Message::method_call(BUS_NAME, OBJECT_PATH, interface, member, body);
        m.sender = Some(":1.50".into());
        let serial = fake.send(&m);
        // The reply must be the very next message: nothing else (no stray signal) came first.
        let reply = fake.read().expect("the service closed the connection");
        assert_eq!(reply.reply_serial, Some(serial), "{reply:?}");
        assert_eq!(reply.destination.as_deref(), Some(":1.50"));
        reply
    }

    fn started() -> (Service, FakeBus, mpsc::Receiver<Request>) {
        let ((bus, incoming), mut fake) = pair();
        let starter = std::thread::spawn(move || {
            Service::start(bus, incoming, root(), PlayerState::default(), None).unwrap()
        });
        assert_eq!(fake.answer_request_name(PRIMARY_OWNER), BUS_NAME);
        let service = starter.join().unwrap();
        let (tx, rx) = mpsc::channel();
        service.set_handler(Box::new(move |r| tx.send(r).unwrap()));
        (service, fake, rx)
    }

    #[test]
    #[cfg_attr(
        target_os = "macos",
        ignore = "macOS may leave a read asleep after shutdown"
    )]
    fn a_client_reads_properties_and_controls_the_player() {
        let (service, mut fake, requests) = started();
        assert_eq!(service.bus_name(), BUS_NAME);
        service.set_player(playing("t1", 5_000_000));
        // Exactly one PropertiesChanged for the new track.
        let signal = fake.read().unwrap();
        assert_eq!(signal.kind, Kind::Signal);
        assert_eq!(signal.path.as_deref(), Some(OBJECT_PATH));
        assert!(changed_names(&signal).contains(&"Metadata".to_string()));
        // (The resumed position is told too: 5 s is past the slack from a new track's start.)
        assert_eq!(fake.read().unwrap().member.as_deref(), Some("Seeked"));

        let all = client_call(
            &mut fake,
            PROPERTIES,
            "GetAll",
            vec![Value::str(PLAYER_INTERFACE)],
        );
        let metadata = all.body[0].dict_get("Metadata").unwrap().unwrap_variant();
        assert_eq!(
            metadata.dict_get("xesam:artist").unwrap().unwrap_variant(),
            &Value::strings(&["A", "B"])
        );
        let position = client_call(
            &mut fake,
            PROPERTIES,
            "Get",
            vec![Value::str(PLAYER_INTERFACE), Value::str("Position")],
        );
        let Value::I64(p) = position.body[0].unwrap_variant() else {
            panic!()
        };
        assert!((5_000_000..15_000_000).contains(p), "{p}");

        let reply = client_call(&mut fake, PLAYER_INTERFACE, "PlayPause", vec![]);
        assert_eq!(reply.kind, Kind::MethodReturn);
        assert_eq!(requests.recv().unwrap(), Request::PlayPause);
        let reply = client_call(
            &mut fake,
            PLAYER_INTERFACE,
            "SetPosition",
            vec![
                Value::ObjPath(track_object_path("t1")),
                Value::I64(7_000_000),
            ],
        );
        assert_eq!(reply.kind, Kind::MethodReturn);
        assert_eq!(requests.recv().unwrap(), Request::SetPosition(7_000_000));
        let reply = client_call(&mut fake, INTROSPECTABLE, "Introspect", vec![]);
        assert!(reply.body[0]
            .as_str()
            .unwrap()
            .contains("MediaPlayer2.Player"));
        let reply = client_call(&mut fake, PLAYER_INTERFACE, "Dance", vec![]);
        assert_eq!(reply.kind, Kind::Error);
        assert_eq!(reply.error_name.as_deref(), Some(errors::UNKNOWN_METHOD));

        // The same state again sends nothing; a pause sends exactly one signal. The client's
        // next call proves nothing else was sent in between: its reply is the next message.
        service.set_player(playing("t1", 5_000_000));
        let mut paused = playing("t1", 5_000_000);
        paused.status = PlaybackStatus::Paused;
        service.set_player(paused.clone());
        service.set_player(paused);
        let signal = fake.read().unwrap();
        assert_eq!(changed_names(&signal), ["PlaybackStatus"]);
        let reply = client_call(&mut fake, PEER, "Ping", vec![]);
        assert_eq!(reply.kind, Kind::MethodReturn);
        assert!(requests.try_recv().is_err());
        drop(service);
        assert!(fake.read().is_none());
    }

    #[test]
    #[cfg_attr(
        target_os = "macos",
        ignore = "macOS may leave a read asleep after shutdown"
    )]
    fn a_malformed_message_drops_the_connection_without_a_panic() {
        use std::io::Write;
        let (service, mut fake, _requests) = started();
        let mut bytes = Message::method_call(BUS_NAME, OBJECT_PATH, PEER, "Ping", vec![])
            .encode(9)
            .unwrap();
        bytes[3] = 7; // protocol version 7
        fake.stream.write_all(&bytes).unwrap();
        assert!(fake.read().is_none());
        assert!(!service.is_connected());
        // Handing over states after that is harmless.
        service.set_player(playing("t1", 0));
    }

    #[test]
    #[cfg_attr(
        target_os = "macos",
        ignore = "macOS may leave a read asleep after shutdown"
    )]
    fn a_second_copy_takes_an_instance_name() {
        let ((bus, incoming), mut fake) = pair();
        let starter = std::thread::spawn(move || {
            Service::start(bus, incoming, root(), PlayerState::default(), None).unwrap()
        });
        assert_eq!(fake.answer_request_name(3), BUS_NAME); // EXISTS
        let second = fake.answer_request_name(PRIMARY_OWNER);
        assert_eq!(second, format!("{BUS_NAME}.instance{}", std::process::id()));
        assert_eq!(starter.join().unwrap().bus_name(), second);
    }

    // ---- connecting again (Service::with_connector) ----

    use std::collections::VecDeque;
    use std::net::Shutdown;
    use std::os::unix::net::UnixStream;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    use crate::bus::Bus;

    /// A session bus that is there or not, attempt by attempt: each attempt takes the next answer
    /// (true: a fake bus accepts, takes the name request and goes to the test; false, or none
    /// left: no bus).
    struct Buses {
        attempts: Arc<AtomicUsize>,
        accepted: mpsc::Receiver<FakeBus>,
    }

    impl Buses {
        fn attempts(&self) -> usize {
            self.attempts.load(Ordering::SeqCst)
        }

        /// The fake bus of the next connection that was made.
        fn next(&self) -> FakeBus {
            self.accepted
                .recv_timeout(Duration::from_secs(10))
                .expect("no connection was made")
        }
    }

    fn buses(answers: &[bool]) -> (Connector, Buses) {
        let answers = Arc::new(Mutex::new(answers.iter().copied().collect::<VecDeque<_>>()));
        let attempts = Arc::new(AtomicUsize::new(0));
        let (tx, accepted) = mpsc::channel();
        let tx = Mutex::new(tx);
        let counted = attempts.clone();
        let connect: Connector = Box::new(move || {
            counted.fetch_add(1, Ordering::SeqCst);
            if !answers.lock().unwrap().pop_front().unwrap_or(false) {
                return Err(crate::Error::NoBus);
            }
            let (ours, theirs) = UnixStream::pair()?;
            let tx = tx.lock().unwrap().clone();
            std::thread::spawn(move || {
                let mut fake = FakeBus::accept(theirs, ":1.7");
                fake.answer_request_name(PRIMARY_OWNER);
                let _ = tx.send(fake);
            });
            Bus::open(ours, 1000)
        });
        (connect, Buses { attempts, accepted })
    }

    /// Waits (polling, in the test only) until `done`, for at most ten seconds.
    fn wait_until(done: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !done() {
            assert!(Instant::now() < deadline, "timed out");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn paused(id: &str) -> PlayerState {
        PlayerState {
            status: PlaybackStatus::Paused,
            ..playing(id, 0)
        }
    }

    fn served(answers: &[bool], delays: Vec<Duration>) -> (Service, Buses, FakeBus) {
        let (connect, buses) = buses(answers);
        let service =
            Service::with_connector(connect, root(), PlayerState::default(), None, delays).unwrap();
        let first = buses.next();
        (service, buses, first)
    }

    #[test]
    #[cfg_attr(
        target_os = "macos",
        ignore = "macOS may leave a read asleep after shutdown"
    )]
    fn a_lost_bus_is_found_again_and_told_the_kept_state() {
        let (service, buses, mut first) = served(&[true, true], vec![Duration::from_millis(5); 3]);
        assert_eq!(service.connections(), 1);
        service.set_player(paused("t1"));
        assert!(changed_names(&first.read().unwrap()).contains(&"Metadata".to_string()));
        // The bus goes away: the service finds the end of the stream and connects again at once,
        // paused or not.
        first.stream.shutdown(Shutdown::Both).unwrap();
        let mut second = buses.next();
        let announce = second.read().unwrap();
        assert_eq!(announce.member.as_deref(), Some("PropertiesChanged"));
        assert_eq!(changed_names(&announce), PLAYER_SIGNALLED.map(String::from));
        // Calls are answered on the new connection, from the state handed over before.
        let all = client_call(
            &mut second,
            PROPERTIES,
            "GetAll",
            vec![Value::str(PLAYER_INTERFACE)],
        );
        assert_eq!(
            all.body[0]
                .dict_get("PlaybackStatus")
                .unwrap()
                .unwrap_variant(),
            &Value::str("Paused")
        );
        assert!(service.is_connected());
        assert_eq!(service.connections(), 2);
        assert_eq!(service.bus_name(), BUS_NAME);
        assert_eq!(buses.attempts(), 2);
        // New states go to the new connection.
        service.set_player(playing("t1", 0));
        assert_eq!(changed_names(&second.read().unwrap()), ["PlaybackStatus"]);
        drop(service);
        assert!(second.read().is_none());
    }

    #[test]
    #[cfg_attr(
        target_os = "macos",
        ignore = "macOS may leave a read asleep after shutdown"
    )]
    fn while_paused_a_lost_bus_is_tried_once_and_then_at_the_next_change() {
        let (service, buses, first) =
            served(&[true, false, true], vec![Duration::from_millis(5); 3]);
        first.stream.shutdown(Shutdown::Both).unwrap();
        wait_until(|| buses.attempts() == 2);
        // Not playing: no round of attempts, and nothing wakes.
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(buses.attempts(), 2);
        assert!(!service.is_connected());
        // A state that changes nothing is no news.
        service.set_player(PlayerState::default());
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(buses.attempts(), 2);
        // A state that would be signalled asks for an attempt, which finds the bus back.
        service.set_player(paused("t2"));
        let mut second = buses.next();
        let announce = second.read().unwrap();
        let metadata = announce.body[1]
            .dict_get("Metadata")
            .unwrap()
            .unwrap_variant();
        assert_eq!(
            metadata.dict_get("mpris:trackid").unwrap().unwrap_variant(),
            &Value::ObjPath(track_object_path("t2"))
        );
        assert_eq!(buses.attempts(), 3);
        assert_eq!(service.connections(), 2);
    }

    #[test]
    #[cfg_attr(
        target_os = "macos",
        ignore = "macOS may leave a read asleep after shutdown"
    )]
    fn while_playing_the_attempts_follow_the_delays_and_then_wait_for_news() {
        let (service, buses, mut first) = served(&[true], vec![Duration::from_millis(5); 3]);
        service.set_player(playing("t1", 0));
        first.read().unwrap();
        first.stream.shutdown(Shutdown::Both).unwrap();
        // The first connection, the attempt at once, and one after each of the three delays.
        wait_until(|| buses.attempts() == 5);
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(buses.attempts(), 5);
        // The position running on with the clock is no news either.
        service.set_player(playing("t1", 0));
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(buses.attempts(), 5);
        // A pause is: one attempt, and no round after it, since nothing plays.
        let mut pause = playing("t1", 0);
        pause.status = PlaybackStatus::Paused;
        service.set_player(pause);
        wait_until(|| buses.attempts() == 6);
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(buses.attempts(), 6);
        assert!(!service.is_connected());
    }

    #[test]
    #[cfg_attr(
        target_os = "macos",
        ignore = "macOS may leave a read asleep after shutdown"
    )]
    fn dropping_the_service_ends_a_long_wait_at_once() {
        let (service, buses, mut first) = served(&[true], vec![Duration::from_secs(600)]);
        service.set_player(playing("t1", 0));
        first.read().unwrap();
        first.stream.shutdown(Shutdown::Both).unwrap();
        wait_until(|| buses.attempts() == 2);
        let started = Instant::now();
        drop(service);
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}
