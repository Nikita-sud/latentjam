// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Whole messages against bytes worked out by hand from the specification's rules. The offsets
//! in the comments count from the start of the message (from the body's start inside a body).

use super::*;
use crate::sig::Type;

/// Literal bytes: a list of pieces, so the expected messages read like the layout they follow.
fn cat(pieces: &[&[u8]]) -> Vec<u8> {
    pieces.concat()
}

fn le(n: u32) -> [u8; 4] {
    n.to_le_bytes()
}

const BUS: &str = "org.freedesktop.DBus";
const BUS_PATH: &str = "/org/freedesktop/DBus";

#[test]
fn hello_is_the_128_bytes_the_specification_gives() {
    let m = Message::method_call(BUS, BUS_PATH, BUS, "Hello", Vec::new());
    let expected = cat(&[
        b"l\x01\x00\x01",           // little-endian, method call, no flags, version 1
        &le(0),                     // body length
        &le(1),                     // serial
        &le(109),                   // header fields: 16..125
        b"\x01\x01o\x00",           // 16: PATH, signature "o"
        &le(21),                    // 20
        b"/org/freedesktop/DBus\0", // 24..46
        &[0, 0],                    // to 48
        b"\x02\x01s\x00",           // 48: INTERFACE
        &le(20),
        b"org.freedesktop.DBus\0", // 56..77
        &[0, 0, 0],                // to 80
        b"\x03\x01s\x00",          // 80: MEMBER
        &le(5),
        b"Hello\0", // 88..94
        &[0, 0],    // to 96
        b"\x06\x01s\x00",
        &le(20),
        b"org.freedesktop.DBus\0", // 104..125
        &[0, 0, 0],                // header padding to 128
    ]);
    assert_eq!(expected.len(), 128);
    let bytes = m.encode(1).unwrap();
    assert_eq!(bytes, expected);
    let back = Message::decode(&bytes).unwrap();
    assert_eq!(back, Message { serial: 1, ..m });
    assert_eq!(
        frame_length(bytes[..16].try_into().unwrap(), 1 << 20).unwrap(),
        128
    );
}

#[test]
fn request_name_carries_its_signature_and_body() {
    let name = "org.mpris.MediaPlayer2.latentjam";
    let m = Message::method_call(
        BUS,
        BUS_PATH,
        BUS,
        "RequestName",
        vec![Value::str(name), Value::U32(4)],
    );
    let expected = cat(&[
        b"l\x01\x00\x01",
        &le(44),  // body: 4 + 32 + 1 + 3 padding + 4
        &le(7),   // serial
        &le(128), // fields 16..144
        b"\x01\x01o\x00",
        &le(21),
        b"/org/freedesktop/DBus\0",
        &[0, 0],
        b"\x02\x01s\x00",
        &le(20),
        b"org.freedesktop.DBus\0",
        &[0, 0, 0],
        b"\x03\x01s\x00", // 80
        &le(11),
        b"RequestName\0", // 88..100
        &[0, 0, 0, 0],    // to 104
        b"\x06\x01s\x00",
        &le(20),
        b"org.freedesktop.DBus\0", // 112..133
        &[0, 0, 0],                // to 136
        b"\x08\x01g\x00",          // SIGNATURE
        b"\x02su\x00",             // 140..144; already on 8
        &le(32),                   // body
        b"org.mpris.MediaPlayer2.latentjam\0",
        &[0, 0, 0], // to 40
        &le(4),     // DBUS_NAME_FLAG_DO_NOT_QUEUE
    ]);
    assert_eq!(expected.len(), 188);
    let bytes = m.encode(7).unwrap();
    assert_eq!(bytes, expected);
    assert_eq!(Message::decode(&bytes).unwrap().body, m.body);
}

/// The `PropertiesChanged` signal MPRIS sends, with one entry in its `a{sv}` and no invalidated
/// names.
fn properties_changed_bytes() -> Vec<u8> {
    cat(&[
        b"l\x04\x00\x01", // signal
        &le(80),
        &le(3),
        &le(118), // fields 16..134
        b"\x01\x01o\x00",
        &le(23),
        b"/org/mpris/MediaPlayer2\0", // 24..48
        b"\x02\x01s\x00",
        &le(31),
        b"org.freedesktop.DBus.Properties\0", // 56..88
        b"\x03\x01s\x00",
        &le(17),
        b"PropertiesChanged\0", // 96..114
        &[0; 6],                // to 120
        b"\x08\x01g\x00",
        b"\x08sa{sv}as\x00", // 124..134
        &[0, 0],             // body starts at 136
        &le(29),
        b"org.mpris.MediaPlayer2.Player\0", // 4..34
        &[0, 0],                            // to 36
        &le(36),                            // the dict: 40..76 (already on 8 at 40)
        &le(14),
        b"PlaybackStatus\0", // 44..59
        b"\x01s\x00",        // the variant's signature, 59..62
        &[0, 0],             // to 64
        &le(7),
        b"Playing\0", // 68..76
        &le(0),       // the empty "as"
    ])
}

#[test]
fn properties_changed_with_a_dict_of_variants() {
    let m = Message::signal(
        "/org/mpris/MediaPlayer2",
        "org.freedesktop.DBus.Properties",
        "PropertiesChanged",
        vec![
            Value::str("org.mpris.MediaPlayer2.Player"),
            Value::property_map(vec![("PlaybackStatus".into(), Value::str("Playing"))]),
            Value::strings::<&str>(&[]),
        ],
    );
    let expected = properties_changed_bytes();
    assert_eq!(expected.len(), 216);
    let bytes = m.encode(3).unwrap();
    assert_eq!(bytes, expected);
    assert_eq!(Message::decode(&bytes).unwrap(), Message { serial: 3, ..m });
}

/// Turns a little-endian message of the given layout into its big-endian twin by hand: the
/// 32-bit words at `words` (offsets in the message) are byte-swapped, the rest is the same.
fn to_big_endian(mut bytes: Vec<u8>, words: &[usize]) -> Vec<u8> {
    bytes[0] = b'B';
    for &at in words {
        bytes[at..at + 4].reverse();
    }
    bytes
}

#[test]
fn a_big_endian_message_reads_the_same() {
    let little = properties_changed_bytes();
    // body length, serial, field array length, the four string lengths of the header, and in
    // the body (at 136 +): the interface's length, the dict's length, the key's and the value's
    // lengths, the empty array's length.
    let big = to_big_endian(
        little.clone(),
        &[4, 8, 12, 20, 52, 92, 136, 172, 176, 200, 212],
    );
    let a = Message::decode(&little).unwrap();
    let b = Message::decode(&big).unwrap();
    assert_eq!(a, b);
    assert_eq!(
        frame_length(big[..16].try_into().unwrap(), 1 << 20).unwrap(),
        216
    );
}

#[test]
fn replies_and_errors_answer_their_call() {
    let mut call = Message::method_call("x.y", "/", "a.b", "C", Vec::new());
    call.serial = 9;
    call.sender = Some(":1.5".into());
    let reply = Message::method_return(&call, vec![Value::Bool(true)]);
    let back = Message::decode(&reply.encode(2).unwrap()).unwrap();
    assert_eq!(back.kind, Kind::MethodReturn);
    assert_eq!(back.reply_serial, Some(9));
    assert_eq!(back.destination.as_deref(), Some(":1.5"));
    let error = Message::error(&call, "org.freedesktop.DBus.Error.UnknownMethod", "no");
    let back = Message::decode(&error.encode(3).unwrap()).unwrap();
    assert_eq!(back.kind, Kind::Error);
    assert_eq!(back.body, vec![Value::str("no")]);
}

#[test]
fn messages_missing_required_fields_or_lying_about_lengths_are_refused() {
    let good = properties_changed_bytes();
    assert!(Message::decode(&good).is_ok());
    // A body one byte longer than the header says.
    let mut longer = good.clone();
    longer.push(0);
    assert!(Message::decode(&longer).is_err());
    // A signal without its member: drop the MEMBER field by turning its code into an unknown one
    // (unknown codes are ignored), which leaves a signal with no member.
    let mut no_member = good.clone();
    no_member[88] = 200;
    assert!(Message::decode(&no_member).is_err());
    // Protocol version 2, message type 9, serial 0.
    for (at, v) in [(3, 2), (1, 9), (8, 0)] {
        let mut bad = good.clone();
        bad[at] = v;
        assert!(Message::decode(&bad).is_err(), "byte {at} = {v}");
    }
    // A signature that asks for more than the body has.
    let mut bad = good.clone();
    bad[125] = b'x';
    assert!(Message::decode(&bad).is_err());
}

#[test]
fn frames_longer_than_the_limit_are_refused_before_reading_them() {
    let mut start = [0u8; 16];
    start[..4].copy_from_slice(b"l\x01\x00\x01");
    start[4..8].copy_from_slice(&le(2 << 20));
    assert!(incoming_frame_length(&start).is_err());
    start[4..8].copy_from_slice(&le(100));
    start[12..16].copy_from_slice(&le(u32::MAX));
    assert!(incoming_frame_length(&start).is_err());
    start[12..16].copy_from_slice(&le(1));
    assert_eq!(incoming_frame_length(&start).unwrap(), 24 + 100);
}

#[test]
fn a_struct_type_in_a_body_round_trips() {
    let v = Value::Array(
        Type::Struct(vec![Type::ObjPath, Type::I64]),
        vec![Value::Struct(vec![
            Value::ObjPath("/a".into()),
            Value::I64(5),
        ])],
    );
    let m = Message::signal("/", "a.b", "C", vec![Value::Byte(1), v]);
    let back = Message::decode(&m.encode(1).unwrap()).unwrap();
    assert_eq!(back.body, m.body);
    assert_eq!(back.signature(), "ya(ox)");
}

/// Random bytes, and random damage to valid messages, never panic and never decode into more
/// values than the cap allows. A fixed seed keeps the test the same on every run.
#[test]
fn random_input_never_panics() {
    let mut seed = 0x9E37_79B9_7F4A_7C15u64;
    let mut next = move || {
        // xorshift64*
        seed ^= seed >> 12;
        seed ^= seed << 25;
        seed ^= seed >> 27;
        seed.wrapping_mul(0x2545_F491_4F6C_DD1D)
    };
    let valid = [
        properties_changed_bytes(),
        Message::method_call(BUS, BUS_PATH, BUS, "Hello", Vec::new())
            .encode(1)
            .unwrap(),
    ];
    let mut decoded = 0;
    for round in 0..20_000 {
        let mut bytes = if round % 2 == 0 {
            let len = (next() % 300) as usize;
            let mut b: Vec<u8> = (0..len).map(|_| next() as u8).collect();
            if b.len() >= 4 && round % 4 == 0 {
                b[..4].copy_from_slice(b"l\x01\x00\x01");
            }
            b
        } else {
            let mut b = valid[(round / 2) % 2].clone();
            for _ in 0..1 + next() % 4 {
                let at = (next() as usize) % b.len();
                b[at] = next() as u8;
            }
            b
        };
        if round % 7 == 0 {
            let cut = (next() as usize) % (bytes.len() + 1);
            bytes.truncate(cut);
        }
        if let Ok(m) = Message::decode(&bytes) {
            decoded += 1;
            // Whatever decoded writes back as a valid message.
            let again = m.encode(1).unwrap();
            assert!(Message::decode(&again).is_ok());
        }
        if bytes.len() >= 16 {
            let _ = incoming_frame_length(bytes[..16].try_into().unwrap());
        }
    }
    // Some damage leaves a valid message (a changed letter in a name): the decoder was reached.
    assert!(decoded > 0);
}
