// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! A small D-Bus client of our own, and the MPRIS service a Linux desktop shows the player
//! through (the media panel of GNOME and KDE, the media keys, `playerctl`).
//!
//! # Why our own client
//!
//! The app needs very little of D-Bus: one connection to the session bus, one well-known name,
//! one object that answers method calls and sends two kinds of signal. The ways to get that were:
//!
//! - A D-Bus crate (zbus): tens of thousands of lines and an async runtime or its own executor
//!   threads, for a feature that sends a few hundred bytes when a track changes.
//! - Bindings to the system's libdbus: a C library linked or loaded at run time, `unsafe` at every
//!   call, and a library some minimal systems do not install. (The folder dialog's crate loads
//!   libdbus privately for the desktop portal; its bindings are not public.)
//! - The protocol itself, which is small and fully specified: the D-Bus Specification (wire
//!   format, authentication, the bus's own methods) and the MPRIS D-Bus Interface Specification
//!   v2.2 (the player's interfaces). This crate is that, in safe Rust over the standard library
//!   only: under two thousand lines besides its tests, Apache-2.0 like the rest of the app, written
//!   from the two specifications.
//!
//! # Robustness
//!
//! Everything read from the socket is untrusted. A message is framed by its fixed header, and one
//! longer than [`MAX_INCOMING`] (1 MiB; the specification allows 128 MiB, and nothing MPRIS sends
//! us is more than a few hundred bytes) is refused before anything is allocated for it. Inside a
//! message every length is checked against the bytes that are left, container nesting is capped
//! as the specification says, and the number of values one message can make is capped
//! ([`MAX_VALUES`]), so no input allocates more than a small multiple of its own size. Malformed
//! input is an error, never a panic: the connection is then closed, which the bus treats as the
//! program leaving (its name is released).
//!
//! # No wakeups
//!
//! The connection's thread sleeps in a blocking read of the socket and does nothing until a
//! message arrives. Replies and signals are written by whichever thread has them, under a lock.
//! There are no timers: properties a client can compute (the position) are computed when asked,
//! and `PropertiesChanged` is sent only when a property really changed. The one exception is a
//! lost connection while the player plays: the MPRIS service then tries again after a few
//! growing delays, about two minutes in all, and stops (`mpris::Service` says when it tries).

pub mod address;
pub mod auth;
pub mod message;
pub mod mpris;
pub mod sig;
pub mod value;
pub mod wire;

#[cfg(unix)]
pub mod bus;

use std::fmt;

pub use message::{Kind, Message};
pub use sig::Type;
pub use value::Value;

/// The largest message this client reads (header and body). Larger ones close the connection.
pub const MAX_INCOMING: usize = 1 << 20;

/// The most values one incoming message may decode into: a byte array of the full
/// [`MAX_INCOMING`] would otherwise become a million values of 40 bytes each.
pub const MAX_VALUES: usize = 1 << 16;

/// What went wrong talking to the bus.
#[derive(Debug)]
pub enum Error {
    /// The socket failed or was closed.
    Io(std::io::Error),
    /// Bytes that are not a valid message (or a value that cannot be written as one).
    Malformed(&'static str),
    /// A message larger than this client accepts.
    TooLarge(usize),
    /// The bus refused the authentication.
    Auth(String),
    /// No bus address could be found or reached.
    NoBus,
    /// The other side answered a call with an error.
    Remote { name: String, text: String },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(e) => write!(f, "D-Bus socket: {e}"),
            Error::Malformed(what) => write!(f, "malformed D-Bus message: {what}"),
            Error::TooLarge(n) => write!(f, "D-Bus message of {n} bytes is too large"),
            Error::Auth(line) => write!(f, "D-Bus authentication failed: {line}"),
            Error::NoBus => write!(f, "no D-Bus session bus"),
            Error::Remote { name, text } => write!(f, "{name}: {text}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e)
    }
}

pub type Result<T> = std::result::Result<T, Error>;
