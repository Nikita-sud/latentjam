// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! What a second copy sends the running one, byte for byte. Versioned, length-prefixed and
//! bounded; the other side is read as untrusted input: anything else is refused without a panic.
//!
//! ```text
//! header  "LJ1c" (4 bytes) | version: u8 = 1 | body length: u32 LE
//! body    count: u32 LE | count × (length: u32 LE | the path's bytes)
//! answer  one byte, ACK, written once the paths were taken
//! ```
//!
//! A path is its native bytes: a Unix path's bytes as they are (they need not be UTF-8), a
//! Windows path's UTF-16 code units, little-endian. Both ends are the same program on the same
//! system. No path is the request to bring the window to the front.

use std::io::{self, Read, Write};

pub const MAGIC: [u8; 4] = *b"LJ1c";
pub const VERSION: u8 = 1;
/// The header: magic, version, body length.
pub const HEADER_LEN: usize = 9;
/// The answer of the running copy once it has taken the paths.
pub const ACK: u8 = 0x06;
/// At most this many paths in one message: more than a command line can carry on any of the three
/// systems (Windows: 32,767 characters in all; macOS 1 MiB, Linux a quarter of the stack).
pub const MAX_PATHS: usize = 65_536;
/// At most this many bytes in one path (a Windows path of 32,767 UTF-16 units is 65,534).
pub const MAX_PATH_BYTES: usize = 65_536;
/// At most this many bytes in a body.
pub const MAX_BODY: usize = 16 << 20;

/// Why a message was refused.
#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    Magic,
    Version(u8),
    BodyLength(u64),
    TooManyPaths(u64),
    PathTooLong(u64),
    /// The body ends inside a field, or has bytes after the last path.
    Shape,
}

impl From<Refused> for io::Error {
    fn from(r: Refused) -> Self {
        io::Error::new(io::ErrorKind::InvalidData, format!("refused: {r:?}"))
    }
}

/// The message for `paths` (native bytes each), or `None` when it would break a limit.
pub fn encode(paths: &[Vec<u8>]) -> Option<Vec<u8>> {
    if paths.len() > MAX_PATHS || paths.iter().any(|p| p.len() > MAX_PATH_BYTES) {
        return None;
    }
    let body_len = 4 + paths.iter().map(|p| 4 + p.len()).sum::<usize>();
    if body_len > MAX_BODY {
        return None;
    }
    let mut out = Vec::with_capacity(HEADER_LEN + body_len);
    out.extend_from_slice(&MAGIC);
    out.push(VERSION);
    out.extend_from_slice(&(body_len as u32).to_le_bytes());
    out.extend_from_slice(&(paths.len() as u32).to_le_bytes());
    for p in paths {
        out.extend_from_slice(&(p.len() as u32).to_le_bytes());
        out.extend_from_slice(p);
    }
    Some(out)
}

/// The body's length from a header.
pub fn decode_header(h: &[u8; HEADER_LEN]) -> Result<usize, Refused> {
    if h[..4] != MAGIC {
        return Err(Refused::Magic);
    }
    if h[4] != VERSION {
        return Err(Refused::Version(h[4]));
    }
    let len = u32::from_le_bytes([h[5], h[6], h[7], h[8]]);
    if len as usize > MAX_BODY || len < 4 {
        return Err(Refused::BodyLength(len.into()));
    }
    Ok(len as usize)
}

/// The paths in a body.
pub fn decode_body(body: &[u8]) -> Result<Vec<Vec<u8>>, Refused> {
    let mut rest = body;
    let count = take_u32(&mut rest)?;
    if count as usize > MAX_PATHS {
        return Err(Refused::TooManyPaths(count.into()));
    }
    // Not reserved from `count`: the bytes that are there bound what is made.
    let mut paths = Vec::new();
    for _ in 0..count {
        let len = take_u32(&mut rest)? as usize;
        if len > MAX_PATH_BYTES {
            return Err(Refused::PathTooLong(len as u64));
        }
        if len > rest.len() {
            return Err(Refused::Shape);
        }
        let (path, after) = rest.split_at(len);
        paths.push(path.to_vec());
        rest = after;
    }
    if !rest.is_empty() {
        return Err(Refused::Shape);
    }
    Ok(paths)
}

/// A whole message from `r`: the header, then exactly the body it announces.
pub fn read_message(r: &mut impl Read) -> io::Result<Vec<Vec<u8>>> {
    let mut header = [0u8; HEADER_LEN];
    r.read_exact(&mut header)?;
    let len = decode_header(&header)?;
    let mut body = Vec::new();
    r.take(len as u64).read_to_end(&mut body)?;
    if body.len() != len {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(decode_body(&body)?)
}

/// The second copy's side: sends `paths` and waits for the running copy's answer.
pub fn hand_over(c: &mut (impl Read + Write), paths: &[Vec<u8>]) -> io::Result<()> {
    let message = encode(paths).ok_or(io::ErrorKind::InvalidInput)?;
    c.write_all(&message)?;
    c.flush()?;
    let mut answer = [0u8; 1];
    c.read_exact(&mut answer)?;
    if answer[0] == ACK {
        Ok(())
    } else {
        Err(io::ErrorKind::InvalidData.into())
    }
}

/// The running copy's side of one connection: reads a message, gives its paths to `take`, then
/// answers. `take` is not called for a refused message, and nothing is answered then.
pub fn serve_one(
    c: &mut (impl Read + Write),
    take: &mut impl FnMut(Vec<Vec<u8>>),
) -> io::Result<()> {
    let paths = read_message(c)?;
    take(paths);
    c.write_all(&[ACK])?;
    c.flush()
}

fn take_u32(rest: &mut &[u8]) -> Result<u32, Refused> {
    if rest.len() < 4 {
        return Err(Refused::Shape);
    }
    let (n, after) = rest.split_at(4);
    *rest = after;
    Ok(u32::from_le_bytes([n[0], n[1], n[2], n[3]]))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A connection in memory: what is read comes from `input`, what is written goes to `output`.
    struct Duplex {
        input: io::Cursor<Vec<u8>>,
        output: Vec<u8>,
    }

    impl Read for Duplex {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.input.read(buf)
        }
    }

    impl Write for Duplex {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.output.write(buf)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn duplex(input: Vec<u8>) -> Duplex {
        Duplex {
            input: io::Cursor::new(input),
            output: Vec::new(),
        }
    }

    fn decode(bytes: &[u8]) -> io::Result<Vec<Vec<u8>>> {
        read_message(&mut io::Cursor::new(bytes))
    }

    #[test]
    fn paths_come_back_as_they_went() {
        let paths = vec![
            b"/music/a.flac".to_vec(),
            Vec::new(),
            vec![0xff, 0xfe, b'/', 0x80], // not UTF-8
            "/музыка/曲.m3u8".as_bytes().to_vec(),
        ];
        let m = encode(&paths).unwrap();
        assert_eq!(&m[..4], b"LJ1c");
        assert_eq!(decode(&m).unwrap(), paths);
        assert_eq!(
            decode(&encode(&[]).unwrap()).unwrap(),
            Vec::<Vec<u8>>::new()
        );
    }

    #[test]
    fn a_wrong_header_is_refused() {
        let mut m = encode(&[b"/a".to_vec()]).unwrap();
        m[0] = b'X';
        assert!(decode(&m).is_err());
        let mut m = encode(&[b"/a".to_vec()]).unwrap();
        m[4] = 2;
        let h: [u8; HEADER_LEN] = m[..HEADER_LEN].try_into().unwrap();
        assert_eq!(decode_header(&h), Err(Refused::Version(2)));
        let mut h = h;
        h[5..9].copy_from_slice(&u32::MAX.to_le_bytes());
        h[4] = VERSION;
        assert_eq!(decode_header(&h), Err(Refused::BodyLength(u32::MAX.into())));
    }

    #[test]
    fn a_body_of_the_wrong_shape_is_refused() {
        let m = encode(&[b"/a/b".to_vec()]).unwrap();
        // Cut short: the body is shorter than the header says.
        assert!(decode(&m[..m.len() - 1]).is_err());
        // A count larger than what follows.
        let mut body = 5u32.to_le_bytes().to_vec();
        body.extend_from_slice(&1u32.to_le_bytes());
        body.push(b'/');
        assert_eq!(decode_body(&body), Err(Refused::Shape));
        // Bytes after the last path.
        let mut body = 0u32.to_le_bytes().to_vec();
        body.push(0);
        assert_eq!(decode_body(&body), Err(Refused::Shape));
        // Limits.
        assert_eq!(
            decode_body(&(MAX_PATHS as u32 + 1).to_le_bytes()),
            Err(Refused::TooManyPaths(MAX_PATHS as u64 + 1))
        );
        let mut body = 1u32.to_le_bytes().to_vec();
        body.extend_from_slice(&(MAX_PATH_BYTES as u32 + 1).to_le_bytes());
        assert_eq!(
            decode_body(&body),
            Err(Refused::PathTooLong(MAX_PATH_BYTES as u64 + 1))
        );
    }

    #[test]
    fn what_breaks_a_limit_is_not_encoded() {
        assert!(encode(&vec![Vec::new(); MAX_PATHS + 1]).is_none());
        assert!(encode(&[vec![b'a'; MAX_PATH_BYTES + 1]]).is_none());
        assert!(encode(&vec![vec![b'a'; MAX_PATH_BYTES]; 300]).is_none());
    }

    /// A small fixed generator (xorshift), so the run is the same everywhere.
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        fn bytes(&mut self, n: usize) -> Vec<u8> {
            (0..n).map(|_| self.next() as u8).collect()
        }
    }

    /// Garbage, and good messages with bytes changed, cut or added: decoding never panics, and
    /// what it accepts encodes back to the same bytes.
    #[test]
    fn garbage_never_panics_and_what_is_accepted_is_exact() {
        let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
        let good = encode(&[b"/x/one.flac".to_vec(), b"/x/two.m3u".to_vec()]).unwrap();
        for round in 0..20_000 {
            let bytes = match round % 4 {
                0 => {
                    let n = (rng.next() % 64) as usize;
                    rng.bytes(n)
                }
                1 => {
                    // A valid header over a random body.
                    let n = (rng.next() % 48) as usize;
                    let mut m = MAGIC.to_vec();
                    m.push(VERSION);
                    m.extend_from_slice(&(n as u32).to_le_bytes());
                    m.extend(rng.bytes(n));
                    m
                }
                2 => {
                    let mut m = good.clone();
                    for _ in 0..1 + rng.next() % 3 {
                        let i = (rng.next() as usize) % m.len();
                        m[i] = rng.next() as u8;
                    }
                    m
                }
                _ => {
                    let mut m = good.clone();
                    m.truncate((rng.next() as usize) % (m.len() + 1));
                    let n = (rng.next() % 8) as usize;
                    m.extend(rng.bytes(n));
                    m
                }
            };
            if let Ok(paths) = decode(&bytes) {
                let again = encode(&paths).unwrap();
                assert_eq!(again, bytes[..again.len()], "round {round}");
            }
        }
    }

    #[test]
    fn the_answer_follows_the_paths() {
        let paths = vec![b"/a.flac".to_vec()];
        let mut server = duplex(encode(&paths).unwrap());
        let mut taken = Vec::new();
        serve_one(&mut server, &mut |p| taken = p).unwrap();
        assert_eq!(taken, paths);
        assert_eq!(server.output, [ACK]);

        let mut client = duplex(vec![ACK]);
        hand_over(&mut client, &paths).unwrap();
        assert_eq!(client.output, encode(&paths).unwrap());
        // No answer, or another byte: not handed over.
        assert!(hand_over(&mut duplex(Vec::new()), &paths).is_err());
        assert!(hand_over(&mut duplex(vec![0]), &paths).is_err());
    }

    #[test]
    fn a_refused_message_is_not_taken_nor_answered() {
        let mut server = duplex(b"GET / HTTP/1.1\r\n\r\n".to_vec());
        let mut called = false;
        assert!(serve_one(&mut server, &mut |_| called = true).is_err());
        assert!(!called);
        assert!(server.output.is_empty());
    }
}
