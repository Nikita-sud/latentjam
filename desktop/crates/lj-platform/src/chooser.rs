// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Whether a Linux system can show a file chooser at all.
//!
//! The dialog crate (`rfd`) asks the desktop portal over D-Bus, then runs `zenity`, and answers
//! `None` both when the listener cancelled and when neither is there. A dialog that was cancelled
//! was shown by one of the two, so after a `None` this looks for both: only when `zenity` is not
//! on the PATH and the session bus says for certain that no portal offers `FileChooser` was there
//! no dialog. (The portal offers that interface only when a backend for it is installed.)
//! Whatever is not certain (a bus that does not answer in time, an answer not understood) counts
//! as "there may be one", so a listener who cancelled is never told to install anything.

use std::ffi::OsStr;

use lj_dbus::bus::{Bus, Incoming};
use lj_dbus::{Error, Message, Value};

const PORTAL: &str = "org.freedesktop.portal.Desktop";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const CHOOSER: &str = "org.freedesktop.portal.FileChooser";

/// Whether no file chooser can be shown here, for certain. Asks the session bus: not on the
/// window's thread.
#[cfg(target_os = "linux")]
pub(crate) fn missing() -> bool {
    let path = std::env::var_os("PATH");
    if on_path("zenity", path.as_deref()) {
        return false;
    }
    match Bus::session() {
        Ok((bus, mut incoming)) => {
            let none = no_portal(&bus, &mut incoming);
            bus.close();
            none
        }
        Err(e) => {
            let address = std::env::var_os("DBUS_SESSION_BUS_ADDRESS");
            // libdbus has the place of `dbus-launch` built in, whatever the PATH.
            let launch = on_path("dbus-launch", path.as_deref())
                || on_path("dbus-launch", Some(OsStr::new(USUAL_PATH)));
            no_bus(&e, address.as_deref(), launch)
        }
    }
}

/// Where programs are when there is no PATH, as the system's own search has it, and one more.
const USUAL_PATH: &str = "/bin:/usr/bin:/usr/local/bin";

/// Whether `program` is an executable file in one of the folders of `path`.
fn on_path(program: &str, path: Option<&OsStr>) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::env::split_paths(path.unwrap_or(OsStr::new(USUAL_PATH))).any(|dir| {
        std::fs::metadata(dir.join(program))
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    })
}

/// Whether a session bus that could not be reached (`error`) means that there is none, and so no
/// portal. Our client speaks to Unix sockets only and starts no bus; the dialog crate's library
/// knows other addresses too, and may start a bus with `dbus-launch`: then it is not certain.
fn no_bus(error: &Error, address: Option<&OsStr>, dbus_launch: bool) -> bool {
    use std::io::ErrorKind::{ConnectionRefused, NotFound};
    let nobody = match error {
        Error::NoBus => true,
        Error::Io(e) => matches!(e.kind(), NotFound | ConnectionRefused),
        _ => false,
    };
    let unix_only = address.is_none_or(|a| {
        a.to_str()
            .is_some_and(|a| a.split(';').all(|a| a.is_empty() || a.starts_with("unix:")))
    });
    nobody && unix_only && !dbus_launch
}

/// Whether the bus says that no portal offers a file chooser: nobody has the portal's name and
/// nothing can be started for it, or the portal has no such interface (no backend shows one).
fn no_portal(bus: &Bus, incoming: &mut Incoming) -> bool {
    let version = Message::method_call(
        PORTAL,
        PORTAL_PATH,
        "org.freedesktop.DBus.Properties",
        "Get",
        vec![Value::str(CHOOSER), Value::str("version")],
    );
    match bus.call(incoming, &version) {
        Err(Error::Remote { name, .. }) => [
            "ServiceUnknown",
            "NameHasNoOwner",
            "UnknownObject",
            "UnknownInterface",
            "UnknownMethod",
            // What GLib's D-Bus, which the portal is built on, says of an interface not there.
            "InvalidArgs",
        ]
        .iter()
        .any(|known| name.strip_prefix("org.freedesktop.DBus.Error.") == Some(known)),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::UnixStream;

    /// One message off the stream, its length from the fixed header.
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

    /// What [`no_portal`] makes of a bus that gives `answer` to its question (`None`: the bus
    /// goes away instead).
    fn asked(answer: impl FnOnce(&Message) -> Option<Message> + Send + 'static) -> bool {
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
            assert_eq!(call.destination.as_deref(), Some(PORTAL));
            assert_eq!(call.path.as_deref(), Some(PORTAL_PATH));
            assert_eq!(call.member.as_deref(), Some("Get"));
            assert_eq!(call.body, [Value::str(CHOOSER), Value::str("version")]);
            if let Some(m) = answer(&call) {
                theirs.write_all(&m.encode(2).unwrap()).unwrap();
            }
        });
        let (bus, mut incoming) = Bus::open(ours, 1000).unwrap();
        let none = no_portal(&bus, &mut incoming);
        fake.join().unwrap();
        none
    }

    fn refused(name: &'static str) -> bool {
        asked(move |call| Some(Message::error(call, name, "no")))
    }

    #[test]
    fn only_a_certain_no_from_the_bus_means_no_portal() {
        // A portal with a chooser: the dialog was there, and the listener cancelled it.
        assert!(!asked(|call| Some(Message::method_return(
            call,
            vec![Value::variant(Value::U32(4))]
        ))));
        // No portal installed; a portal with no backend that shows a chooser.
        assert!(refused("org.freedesktop.DBus.Error.ServiceUnknown"));
        assert!(refused("org.freedesktop.DBus.Error.InvalidArgs"));
        assert!(refused("org.freedesktop.DBus.Error.UnknownInterface"));
        // Not certain: a portal slow to start, a refusal, a bus that went away.
        assert!(!refused("org.freedesktop.DBus.Error.NoReply"));
        assert!(!refused("org.freedesktop.DBus.Error.AccessDenied"));
        assert!(!refused("org.example.Error.InvalidArgs"));
        assert!(!asked(|_| None));
    }

    #[test]
    fn a_bus_out_of_reach_means_no_portal_only_when_no_other_way_is_left() {
        let gone = || Error::Io(std::io::ErrorKind::NotFound.into());
        let unix = Some(OsStr::new("unix:path=/run/user/1000/bus"));
        assert!(no_bus(&Error::NoBus, None, false));
        assert!(no_bus(&gone(), unix, false));
        assert!(!no_bus(&gone(), unix, true));
        assert!(!no_bus(
            &Error::NoBus,
            Some(OsStr::new("tcp:host=localhost,port=1")),
            false
        ));
        assert!(!no_bus(
            &Error::Io(std::io::ErrorKind::WouldBlock.into()),
            unix,
            false
        ));
        assert!(!no_bus(&Error::Auth("REJECTED".into()), unix, false));
    }

    #[test]
    fn a_program_counts_only_as_an_executable_file_on_the_path() {
        let root = std::env::temp_dir().join(format!("lj-chooser-{}", std::process::id()));
        let (empty, bin) = (root.join("empty"), root.join("bin"));
        std::fs::create_dir_all(&empty).unwrap();
        std::fs::create_dir_all(&bin).unwrap();
        let path = std::env::join_paths([&empty, &bin]).unwrap();
        assert!(!on_path("zenity", Some(&path)));
        let zenity = bin.join("zenity");
        std::fs::write(&zenity, b"#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&zenity, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(!on_path("zenity", Some(&path)));
        std::fs::set_permissions(&zenity, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(on_path("zenity", Some(&path)));
        std::fs::create_dir_all(empty.join("zenity")).unwrap();
        assert!(!on_path("zenity", Some(empty.as_os_str())));
        let _ = std::fs::remove_dir_all(root);
    }
}
