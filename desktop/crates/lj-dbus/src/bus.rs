// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! A connection to a message bus over a Unix socket: authentication, `Hello` (which gives the
//! connection its unique name), asking for a well-known name, sending, and a thread that reads
//! incoming messages and hands each to a function.
//!
//! The reading thread sleeps in `read` until the bus sends something; closing the connection
//! ([`Bus::close`]) wakes it with an end of stream and it ends. Writes come from any thread under
//! one lock, so messages never interleave; a write that fails or stalls (see [`WRITE_TIMEOUT`])
//! closes the connection, since half a message on the stream would corrupt everything after it.

use std::io::{Read, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

use crate::address::Endpoint;
use crate::message::{incoming_frame_length, Kind, Message};
use crate::value::Value;
use crate::{auth, Error, Result};

const BUS_NAME: &str = "org.freedesktop.DBus";
const BUS_PATH: &str = "/org/freedesktop/DBus";

/// `RequestName`'s flag: fail at once instead of waiting in line for a name someone else holds.
pub const DO_NOT_QUEUE: u32 = 0x4;
/// `RequestName`'s answer when the name is now ours.
pub const PRIMARY_OWNER: u32 = 1;
/// `RequestName`'s answer when the name already was ours.
pub const ALREADY_OWNER: u32 = 4;

/// A write the bus does not take within this long means the bus is stuck: a live bus drains a
/// socket buffer in microseconds, and our messages are a few hundred bytes. The limit keeps the
/// player's thread, which sends the signals, from hanging on a dead bus; it costs no wakeups (the
/// kernel only times a write that is blocked).
pub const WRITE_TIMEOUT: Duration = Duration::from_secs(2);

/// How long the handshake (authentication, `Hello`, `RequestName`) waits for the bus to answer.
/// A live bus answers these in milliseconds; one that does not answer within the same two seconds
/// as [`WRITE_TIMEOUT`] is stuck, and a reconnection running on its own thread must not wait on it
/// for ever. [`serve`] lifts the limit: the serving thread sleeps in its read until a client calls.
pub const REPLY_TIMEOUT: Duration = Duration::from_secs(2);

/// The sending side of a connection, shared by every thread that sends.
pub struct Bus {
    writer: Mutex<UnixStream>,
    /// A second handle on the socket, for closing it while a write holds the writer.
    control: UnixStream,
    serial: AtomicU32,
    unique_name: String,
    closed: AtomicBool,
}

/// The receiving side of a connection: one owner reads from it.
pub struct Incoming {
    stream: UnixStream,
}

impl Incoming {
    /// The next whole message. An error means the connection can no longer be read: a message
    /// too large, bytes that are no message, or the end of the stream.
    pub fn read(&mut self) -> Result<Message> {
        let mut start = [0u8; 16];
        self.stream.read_exact(&mut start)?;
        let total = incoming_frame_length(&start)?;
        let mut bytes = vec![0u8; total];
        bytes[..16].copy_from_slice(&start);
        self.stream.read_exact(&mut bytes[16..])?;
        Message::decode(&bytes)
    }
}

/// The current user's id, which EXTERNAL authentication names. Linux shows it as the owner of
/// `/proc/self`; elsewhere the caller passes it to [`Bus::open`].
#[cfg(target_os = "linux")]
pub fn current_uid() -> std::io::Result<u32> {
    use std::os::unix::fs::MetadataExt;
    Ok(std::fs::metadata("/proc/self")?.uid())
}

impl Bus {
    /// Connects to this session's bus and says hello.
    #[cfg(target_os = "linux")]
    pub fn session() -> Result<(Arc<Bus>, Incoming)> {
        let uid = current_uid()?;
        let mut last = Error::NoBus;
        for endpoint in crate::address::session_endpoints() {
            match connect(&endpoint).map_err(Error::from) {
                Ok(stream) => return Bus::open(stream, uid),
                Err(e) => last = e,
            }
        }
        Err(last)
    }

    /// Authenticates as `uid` over a fresh stream to a bus and says hello.
    pub fn open(mut stream: UnixStream, uid: u32) -> Result<(Arc<Bus>, Incoming)> {
        stream.set_read_timeout(Some(REPLY_TIMEOUT))?;
        auth::authenticate(&mut stream, uid)?;
        stream.set_write_timeout(Some(WRITE_TIMEOUT))?;
        let mut incoming = Incoming {
            stream: stream.try_clone()?,
        };
        let hello = Message::method_call(BUS_NAME, BUS_PATH, BUS_NAME, "Hello", Vec::new());
        stream.write_all(&hello.encode(1)?)?;
        let reply = wait_for_reply(&mut incoming, 1)?;
        let unique_name = match reply.body.first() {
            Some(Value::Str(name)) => name.clone(),
            _ => return Err(Error::Malformed("Hello's reply has no name")),
        };
        let bus = Arc::new(Bus {
            control: stream.try_clone()?,
            writer: Mutex::new(stream),
            serial: AtomicU32::new(2),
            unique_name,
            closed: AtomicBool::new(false),
        });
        Ok((bus, incoming))
    }

    /// The name the bus gave this connection (`:1.42`).
    pub fn unique_name(&self) -> &str {
        &self.unique_name
    }

    /// Sends a message; returns the serial it was given.
    pub fn send(&self, message: &Message) -> Result<u32> {
        if self.closed.load(Ordering::Acquire) {
            return Err(Error::Io(std::io::ErrorKind::NotConnected.into()));
        }
        let mut writer = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
        // Serials are taken under the lock so they go out in order; 0 is never used.
        let mut serial = self.serial.fetch_add(1, Ordering::Relaxed);
        if serial == 0 {
            serial = self.serial.fetch_add(1, Ordering::Relaxed);
        }
        let bytes = message.encode(serial)?;
        if let Err(e) = writer.write_all(&bytes) {
            drop(writer);
            self.close();
            return Err(e.into());
        }
        Ok(serial)
    }

    /// Calls a method and waits for its answer, reading from `incoming` (so only before the
    /// reading thread starts). Other messages arriving meanwhile (the bus's `NameAcquired`
    /// signal) are dropped.
    pub fn call(&self, incoming: &mut Incoming, message: &Message) -> Result<Message> {
        let serial = self.send(message)?;
        wait_for_reply(incoming, serial)
    }

    /// Asks the bus for a well-known name; returns the bus's answer code.
    pub fn request_name(&self, incoming: &mut Incoming, name: &str, flags: u32) -> Result<u32> {
        let call = Message::method_call(
            BUS_NAME,
            BUS_PATH,
            BUS_NAME,
            "RequestName",
            vec![Value::str(name), Value::U32(flags)],
        );
        match self.call(incoming, &call)?.body.first() {
            Some(Value::U32(code)) => Ok(*code),
            _ => Err(Error::Malformed("RequestName's reply has no code")),
        }
    }

    /// Closes the connection: the reading thread ends, later sends fail, and the bus releases the
    /// names this connection held.
    pub fn close(&self) {
        self.closed.store(true, Ordering::Release);
        // Through a handle of its own, not the writer's lock: this also frees a write stuck in it.
        let _ = self.control.shutdown(Shutdown::Both);
    }

    /// Whether the connection was closed (by us, by a failed write, or by the reading thread
    /// seeing the end of the stream).
    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }
}

/// Reads until the answer to `serial` arrives. An error answer is returned as [`Error::Remote`].
fn wait_for_reply(incoming: &mut Incoming, serial: u32) -> Result<Message> {
    loop {
        let m = incoming.read()?;
        if m.reply_serial != Some(serial) {
            continue;
        }
        return match m.kind {
            Kind::MethodReturn => Ok(m),
            Kind::Error => Err(Error::Remote {
                name: m.error_name.clone().unwrap_or_default(),
                text: m
                    .body
                    .first()
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
            }),
            _ => continue,
        };
    }
}

/// Opens the socket of one endpoint.
pub fn connect(endpoint: &Endpoint) -> std::io::Result<UnixStream> {
    match endpoint {
        Endpoint::Path(p) => UnixStream::connect(p),
        #[cfg(target_os = "linux")]
        Endpoint::Abstract(name) => {
            use std::os::linux::net::SocketAddrExt;
            let addr = std::os::unix::net::SocketAddr::from_abstract_name(name)?;
            UnixStream::connect_addr(&addr)
        }
        #[cfg(not(target_os = "linux"))]
        Endpoint::Abstract(_) => Err(std::io::ErrorKind::Unsupported.into()),
    }
}

/// Starts the thread that reads every incoming message and hands it to `handle`. The thread ends
/// when the connection ends (closed by us, by the bus, or by a malformed message, after which the
/// connection is closed so the bus drops our names).
pub fn serve(
    bus: Arc<Bus>,
    incoming: Incoming,
    handle: impl FnMut(&Bus, Message) + Send + 'static,
) -> std::io::Result<JoinHandle<()>> {
    serve_then(bus, incoming, handle, || {})
}

/// [`serve`], and `ended` is called on the reading thread once the connection has ended and is
/// closed: that is the moment a broken connection is found without anyone looking.
pub fn serve_then(
    bus: Arc<Bus>,
    mut incoming: Incoming,
    mut handle: impl FnMut(&Bus, Message) + Send + 'static,
    ended: impl FnOnce() + Send + 'static,
) -> std::io::Result<JoinHandle<()>> {
    // The handshake's limit ends here: from now on a quiet bus is a normal bus.
    incoming.stream.set_read_timeout(None)?;
    std::thread::Builder::new()
        .name("dbus".into())
        .spawn(move || {
            while let Ok(m) = incoming.read() {
                handle(&bus, m);
            }
            bus.close();
            ended();
        })
}

#[cfg(test)]
pub(crate) mod tests;
