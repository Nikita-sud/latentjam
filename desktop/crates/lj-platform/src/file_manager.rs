// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Asking a Linux desktop's file manager to show one file, selected in its folder: the
//! `org.freedesktop.FileManager1` interface on the session bus, which Files, Dolphin, Nemo, Caja
//! and Thunar among others answer. The bus starts the file manager when it does not run.

use std::path::Path;
use std::time::{Duration, Instant};

use lj_dbus::bus::{Bus, Incoming};
use lj_dbus::message::Kind;
use lj_dbus::{Error, Message, Value};

const NAME: &str = "org.freedesktop.FileManager1";
const PATH: &str = "/org/freedesktop/FileManager1";

/// How long the file manager may take to answer, which on a slow disk includes its start. The
/// bus drops a call whose sender has left before the service is up, so this waits rather than
/// leave after the client's usual two seconds.
#[cfg(target_os = "linux")]
const START_TIME: Duration = Duration::from_secs(20);

/// Shows the file at `path`. Not for the window's thread.
#[cfg(target_os = "linux")]
pub(crate) fn show_item(path: &Path) -> Result<(), Error> {
    let (bus, mut incoming) = Bus::session()?;
    let shown = ask(&bus, &mut incoming, path, START_TIME);
    bus.close();
    shown
}

fn ask(bus: &Bus, incoming: &mut Incoming, path: &Path, wait: Duration) -> Result<(), Error> {
    use std::io::ErrorKind::{TimedOut, WouldBlock};
    let uri = lj_dbus::mpris::file_uri(path).ok_or(Error::Malformed("a relative path"))?;
    // The second argument is a startup id: we have none.
    let show = Message::method_call(
        NAME,
        PATH,
        NAME,
        "ShowItems",
        vec![Value::strings(&[uri]), Value::str("")],
    );
    let until = Instant::now() + wait;
    let serial = bus.send(&show)?;
    loop {
        let m = match incoming.read() {
            Ok(m) => m,
            // Nothing for the client's reply time: the file manager is still starting.
            Err(Error::Io(e))
                if matches!(e.kind(), WouldBlock | TimedOut) && Instant::now() < until =>
            {
                continue;
            }
            Err(e) => return Err(e),
        };
        if m.reply_serial != Some(serial) {
            continue;
        }
        return match m.kind {
            Kind::Error => Err(Error::Remote {
                name: m.error_name.clone().unwrap_or_default(),
                text: m
                    .body
                    .first()
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
            }),
            _ => Ok(()),
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::os::unix::net::UnixStream;

    fn read(stream: &mut UnixStream) -> Message {
        let mut start = [0u8; 16];
        stream.read_exact(&mut start).unwrap();
        let total = lj_dbus::message::incoming_frame_length(&start).unwrap();
        let mut bytes = start.to_vec();
        bytes.resize(total, 0);
        stream.read_exact(&mut bytes[16..]).unwrap();
        Message::decode(&bytes).unwrap()
    }

    fn line(stream: &mut UnixStream) -> String {
        let mut line = Vec::new();
        while line.last() != Some(&b'\n') {
            let mut b = [0u8];
            stream.read_exact(&mut b).unwrap();
            line.push(b[0]);
        }
        String::from_utf8(line).unwrap()
    }

    /// What [`ask`] makes of a bus whose file manager answers `answer` after `after`.
    fn asked(
        after: Duration,
        answer: impl FnOnce(&Message) -> Option<Message> + Send + 'static,
    ) -> Result<(), Error> {
        let (ours, mut theirs) = UnixStream::pair().unwrap();
        let fake = std::thread::spawn(move || {
            assert!(line(&mut theirs).contains("AUTH EXTERNAL "));
            theirs
                .write_all(b"OK 0123456789abcdef0123456789abcdef\r\n")
                .unwrap();
            assert_eq!(line(&mut theirs), "BEGIN\r\n");
            let hello = read(&mut theirs);
            let named = Message::method_return(&hello, vec![Value::str(":1.7")]);
            theirs.write_all(&named.encode(1).unwrap()).unwrap();
            let call = read(&mut theirs);
            assert_eq!(call.destination.as_deref(), Some(NAME));
            assert_eq!(call.path.as_deref(), Some(PATH));
            assert_eq!(call.interface.as_deref(), Some(NAME));
            assert_eq!(call.member.as_deref(), Some("ShowItems"));
            assert_eq!(call.signature(), "ass");
            assert_eq!(
                call.body,
                [
                    Value::strings(&["file:///home/a%20b/log/latentjam.log"]),
                    Value::str("")
                ]
            );
            std::thread::sleep(after);
            // Another's signal first: it is not the answer.
            let other = Message::signal("/a", "org.example.A", "B", Vec::new());
            theirs.write_all(&other.encode(2).unwrap()).unwrap();
            if let Some(m) = answer(&call) {
                theirs.write_all(&m.encode(3).unwrap()).unwrap();
            }
        });
        let (bus, mut incoming) = Bus::open(ours, 1000).unwrap();
        let shown = ask(
            &bus,
            &mut incoming,
            Path::new("/home/a b/log/latentjam.log"),
            Duration::from_secs(20),
        );
        fake.join().unwrap();
        shown
    }

    #[test]
    fn the_file_manager_is_asked_for_the_file_and_its_answer_counts() {
        let done = |call: &Message| Some(Message::method_return(call, Vec::new()));
        assert!(asked(Duration::ZERO, done).is_ok());
        let none = "org.freedesktop.DBus.Error.ServiceUnknown";
        let refused = asked(Duration::ZERO, move |call| {
            Some(Message::error(call, none, "no file manager"))
        });
        assert!(matches!(refused, Err(Error::Remote { name, .. }) if name == none));
        // The bus goes away.
        assert!(matches!(asked(Duration::ZERO, |_| None), Err(Error::Io(_))));
    }

    #[test]
    fn a_file_manager_slow_to_start_is_waited_for() {
        let after = lj_dbus::bus::REPLY_TIMEOUT + Duration::from_millis(300);
        assert!(asked(after, |call| Some(Message::method_return(call, Vec::new()))).is_ok());
    }
}
