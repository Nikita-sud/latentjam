// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Authentication (D-Bus Specification, "Authentication Protocol"): before any message the client
//! sends one NUL byte, then lines of ASCII. We use the EXTERNAL mechanism, where the bus checks
//! the user of the socket's other end itself and the client only names its user id, as the hex
//! digits of its decimal ASCII form (uid 1000 is `31303030`). The bus answers `OK <guid>` and
//! the client says `BEGIN`; from the next byte on, the stream carries messages.

use std::io::{Read, Write};

use crate::{Error, Result};

/// Longer answer lines than this are not from a bus.
const MAX_LINE: usize = 4096;

/// The `AUTH` command for user `uid`.
pub fn auth_command(uid: u32) -> String {
    let hex: String = uid
        .to_string()
        .bytes()
        .map(|b| format!("{b:02x}"))
        .collect();
    format!("AUTH EXTERNAL {hex}\r\n")
}

/// Authenticates as `uid` over `stream`, which must be fresh. Returns the bus's guid.
pub fn authenticate<S: Read + Write>(stream: &mut S, uid: u32) -> Result<String> {
    let mut first = vec![0u8];
    first.extend_from_slice(auth_command(uid).as_bytes());
    stream.write_all(&first)?;
    let line = read_line(stream)?;
    let Some(guid) = line.strip_prefix("OK ") else {
        // REJECTED (with the mechanisms the bus would take), ERROR, or anything else.
        let _ = stream.write_all(b"CANCEL\r\n");
        return Err(Error::Auth(line));
    };
    let guid = guid.trim().to_string();
    if guid.is_empty() || !guid.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Error::Auth(line));
    }
    stream.write_all(b"BEGIN\r\n")?;
    Ok(guid)
}

/// One line ending in CR LF, without them. Read a byte at a time: the bus sends nothing after its
/// answer until we speak again, but nothing past the line may be taken from the stream.
fn read_line<S: Read>(stream: &mut S) -> Result<String> {
    let mut line = Vec::new();
    let mut byte = [0u8];
    loop {
        if stream.read(&mut byte)? == 0 {
            return Err(Error::Auth("the bus closed the connection".into()));
        }
        line.push(byte[0]);
        if line.ends_with(b"\r\n") {
            line.truncate(line.len() - 2);
            break;
        }
        if line.len() > MAX_LINE {
            return Err(Error::Auth("answer line too long".into()));
        }
    }
    String::from_utf8(line).map_err(|_| Error::Auth("answer is not text".into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    /// A bus that answers with fixed text and records what the client wrote.
    struct Scripted {
        answer: Cursor<Vec<u8>>,
        written: Vec<u8>,
    }

    impl Read for Scripted {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.answer.read(buf)
        }
    }

    impl Write for Scripted {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.written.extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn bus(answer: &str) -> Scripted {
        Scripted {
            answer: Cursor::new(answer.as_bytes().to_vec()),
            written: Vec::new(),
        }
    }

    #[test]
    fn the_uid_is_sent_as_hex_of_its_decimal_digits() {
        assert_eq!(auth_command(1000), "AUTH EXTERNAL 31303030\r\n");
        assert_eq!(auth_command(0), "AUTH EXTERNAL 30\r\n");
    }

    #[test]
    fn ok_then_begin() {
        let mut s = bus("OK 1234deadbeef\r\nleft for the message reader");
        assert_eq!(authenticate(&mut s, 1000).unwrap(), "1234deadbeef");
        assert_eq!(s.written, b"\0AUTH EXTERNAL 31303030\r\nBEGIN\r\n");
        // Nothing past the answer line was consumed.
        assert_eq!(s.answer.position(), 17);
    }

    #[test]
    fn a_rejection_is_an_error() {
        let mut s = bus("REJECTED EXTERNAL DBUS_COOKIE_SHA1\r\n");
        assert!(
            matches!(authenticate(&mut s, 1), Err(Error::Auth(l)) if l.starts_with("REJECTED"))
        );
        assert!(s.written.ends_with(b"CANCEL\r\n"));
        let mut s = bus("OK not-hex\r\n");
        assert!(authenticate(&mut s, 1).is_err());
        let mut s = bus("OK 12");
        assert!(authenticate(&mut s, 1).is_err());
        let long = "x".repeat(5000);
        let mut s = bus(&long);
        assert!(authenticate(&mut s, 1).is_err());
    }
}
