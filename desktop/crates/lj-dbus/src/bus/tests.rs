// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The connection against a fake bus on the other end of a socket pair: the test plays the bus
//! daemon (authentication, `Hello`, `RequestName`) and then a client.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;

use super::*;
use crate::message::Message;

/// The bus daemon's side of a connection.
pub(crate) struct FakeBus {
    pub stream: UnixStream,
    serial: u32,
}

impl FakeBus {
    /// Starts a connection: the client's end goes to `client`, which runs on its own thread
    /// (it blocks on the handshake this side plays). Returns this side after `Hello`.
    pub fn accept(stream: UnixStream, unique_name: &str) -> FakeBus {
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut nul = [0u8];
        reader.read_exact(&mut nul).unwrap();
        assert_eq!(nul, [0]);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        assert!(line.starts_with("AUTH EXTERNAL "), "{line}");
        (&stream)
            .write_all(b"OK 0123456789abcdef0123456789abcdef\r\n")
            .unwrap();
        line.clear();
        reader.read_line(&mut line).unwrap();
        assert_eq!(line, "BEGIN\r\n");
        // Nothing past BEGIN was sent yet that the buffered reader could have taken: the client
        // waits for Hello's reply, and Hello itself is read below through the reader's buffer.
        let mut bus = FakeBus { stream, serial: 0 };
        let hello = bus.read_buffered(&mut reader);
        assert_eq!(hello.member.as_deref(), Some("Hello"));
        assert_eq!(hello.serial, 1);
        bus.reply(&hello, vec![Value::str(unique_name)]);
        bus
    }

    fn read_buffered(&mut self, reader: &mut BufReader<UnixStream>) -> Message {
        let mut start = [0u8; 16];
        reader.read_exact(&mut start).unwrap();
        let total = crate::message::frame_length(&start, 1 << 27).unwrap();
        let mut bytes = start.to_vec();
        bytes.resize(total, 0);
        reader.read_exact(&mut bytes[16..]).unwrap();
        Message::decode(&bytes).unwrap()
    }

    /// The next message the client sent, or `None` when it closed the connection.
    pub fn read(&mut self) -> Option<Message> {
        let mut start = [0u8; 16];
        self.stream.read_exact(&mut start).ok()?;
        let total = crate::message::frame_length(&start, 1 << 27).unwrap();
        let mut bytes = start.to_vec();
        bytes.resize(total, 0);
        self.stream.read_exact(&mut bytes[16..]).unwrap();
        Some(Message::decode(&bytes).unwrap())
    }

    /// Sends `m` as coming from the bus (or from a client through it, if `m.sender` is set).
    pub fn send(&mut self, m: &Message) -> u32 {
        self.serial += 1;
        self.stream
            .write_all(&m.encode(self.serial).unwrap())
            .unwrap();
        self.serial
    }

    pub fn reply(&mut self, call: &Message, body: Vec<Value>) {
        let mut r = Message::method_return(call, body);
        r.sender = Some(BUS_NAME.into());
        self.send(&r);
    }

    /// Plays the bus's part in a `RequestName`: answers with `code`.
    pub fn answer_request_name(&mut self, code: u32) -> String {
        let call = self.read().unwrap();
        assert_eq!(call.member.as_deref(), Some("RequestName"));
        let name = call.body[0].as_str().unwrap().to_string();
        assert_eq!(call.body[1], Value::U32(DO_NOT_QUEUE));
        if code == PRIMARY_OWNER {
            // The bus tells the new owner by signal before the reply.
            let mut acquired =
                Message::signal(BUS_PATH, BUS_NAME, "NameAcquired", vec![Value::str(&name)]);
            acquired.sender = Some(BUS_NAME.into());
            self.send(&acquired);
        }
        self.reply(&call, vec![Value::U32(code)]);
        name
    }
}

/// A connected client and the fake bus behind it.
pub(crate) fn pair() -> ((Arc<Bus>, Incoming), FakeBus) {
    let (ours, theirs) = UnixStream::pair().unwrap();
    let client = std::thread::spawn(move || Bus::open(ours, 1000).unwrap());
    let bus = FakeBus::accept(theirs, ":1.7");
    (client.join().unwrap(), bus)
}

#[test]
fn hello_gives_the_unique_name_and_request_name_its_code() {
    let ((bus, mut incoming), mut fake) = pair();
    assert_eq!(bus.unique_name(), ":1.7");
    let asker = std::thread::spawn(move || {
        let code = bus.request_name(&mut incoming, "org.example.Name", DO_NOT_QUEUE);
        (code.unwrap(), bus, incoming)
    });
    assert_eq!(fake.answer_request_name(PRIMARY_OWNER), "org.example.Name");
    let (code, _bus, _incoming) = asker.join().unwrap();
    assert_eq!(code, PRIMARY_OWNER);
}

#[test]
fn an_error_reply_is_returned_as_an_error() {
    let ((bus, mut incoming), mut fake) = pair();
    let asker = std::thread::spawn(move || {
        let call = Message::method_call("a.b", "/", "a.b", "X", Vec::new());
        bus.call(&mut incoming, &call)
    });
    let call = fake.read().unwrap();
    let mut e = Message::error(&call, "org.example.Error.Nope", "nope");
    e.sender = Some(BUS_NAME.into());
    fake.send(&e);
    match asker.join().unwrap() {
        Err(Error::Remote { name, text }) => {
            assert_eq!(name, "org.example.Error.Nope");
            assert_eq!(text, "nope");
        }
        other => panic!("{other:?}"),
    }
}

// See `mpris::tests::over_a_socket`.
#[test]
#[cfg_attr(
    target_os = "macos",
    ignore = "macOS may leave a read asleep after shutdown"
)]
fn the_serving_thread_ends_on_close_and_on_garbage() {
    // Closed by us.
    let ((bus, incoming), mut fake) = pair();
    let thread = serve(bus.clone(), incoming, |_, _| {}).unwrap();
    bus.close();
    thread.join().unwrap();
    assert!(bus
        .send(&Message::signal("/", "a.b", "C", Vec::new()))
        .is_err());
    assert!(fake.read().is_none());

    // Garbage from the bus: the thread ends and closes the connection; nothing panics.
    let ((bus, incoming), mut fake) = pair();
    let (tx, rx) = std::sync::mpsc::channel();
    let thread = serve(bus.clone(), incoming, move |_, m| tx.send(m).unwrap()).unwrap();
    fake.send(&Message::signal("/", "a.b", "Fine", Vec::new()));
    assert_eq!(rx.recv().unwrap().member.as_deref(), Some("Fine"));
    fake.stream
        .write_all(b"this is not a D-Bus message at all")
        .unwrap();
    thread.join().unwrap();
    assert!(bus.is_closed());
    assert!(fake.read().is_none());

    // A frame announcing more than the limit is refused before it is read.
    let ((bus, incoming), mut fake) = pair();
    let thread = serve(bus.clone(), incoming, |_, _| {}).unwrap();
    let mut huge = Message::signal("/", "a.b", "C", Vec::new())
        .encode(1)
        .unwrap();
    huge[4..8].copy_from_slice(&(64u32 << 20).to_le_bytes());
    fake.stream.write_all(&huge).unwrap();
    thread.join().unwrap();
    assert!(fake.read().is_none());
}

#[test]
fn serials_increase_and_are_never_reused() {
    let ((bus, _incoming), mut fake) = pair();
    let a = bus
        .send(&Message::signal("/", "a.b", "C", Vec::new()))
        .unwrap();
    let b = bus
        .send(&Message::signal("/", "a.b", "C", Vec::new()))
        .unwrap();
    assert!(a >= 2 && b == a + 1);
    assert_eq!(fake.read().unwrap().serial, a);
    assert_eq!(fake.read().unwrap().serial, b);
}

// See `mpris::tests::over_a_socket`.
#[test]
#[cfg_attr(
    target_os = "macos",
    ignore = "macOS may leave a read asleep after shutdown"
)]
fn a_silent_bus_ends_the_handshake_and_a_quiet_one_keeps_the_serving_thread() {
    // Nobody answers the authentication: the handshake gives up after its limit.
    let (ours, _silent) = UnixStream::pair().unwrap();
    let started = std::time::Instant::now();
    assert!(Bus::open(ours, 1000).is_err());
    let waited = started.elapsed();
    assert!(
        waited >= REPLY_TIMEOUT && waited < REPLY_TIMEOUT * 3,
        "{waited:?}"
    );

    // Once serving, a bus that says nothing for longer than that is no broken bus.
    let ((bus, incoming), mut fake) = pair();
    let (tx, rx) = std::sync::mpsc::channel();
    let _thread = serve(bus.clone(), incoming, move |_, m| tx.send(m).unwrap()).unwrap();
    std::thread::sleep(REPLY_TIMEOUT + Duration::from_millis(300));
    assert!(!bus.is_closed());
    fake.send(&Message::signal("/", "a.b", "Late", Vec::new()));
    assert_eq!(rx.recv().unwrap().member.as_deref(), Some("Late"));
    bus.close();
}
