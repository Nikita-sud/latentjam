// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Messages (D-Bus Specification, "Message Format"): a fixed 12-byte start (byte order, type,
//! flags, protocol version, body length, serial), an array of header fields `a(yv)`, padding to 8,
//! then the body.

use crate::sig;
use crate::value::{is_object_path, signature_of, Value};
use crate::wire::{Reader, Writer};
use crate::{Error, Result, MAX_INCOMING};

/// The longest message the specification allows; ours to send are far smaller.
const MAX_MESSAGE: usize = 1 << 27;

/// The header's flag: the caller wants no reply.
pub const NO_REPLY_EXPECTED: u8 = 0x1;

/// Header field codes.
const PATH: u8 = 1;
const INTERFACE: u8 = 2;
const MEMBER: u8 = 3;
const ERROR_NAME: u8 = 4;
const REPLY_SERIAL: u8 = 5;
const DESTINATION: u8 = 6;
const SENDER: u8 = 7;
const SIGNATURE: u8 = 8;
const UNIX_FDS: u8 = 9;

/// The four kinds of message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    MethodCall = 1,
    MethodReturn = 2,
    Error = 3,
    Signal = 4,
}

/// One message. The body's signature is worked out from the body when sending.
#[derive(Clone, Debug, PartialEq)]
pub struct Message {
    pub kind: Kind,
    pub flags: u8,
    /// Given when the message is sent; 0 before.
    pub serial: u32,
    pub path: Option<String>,
    pub interface: Option<String>,
    pub member: Option<String>,
    pub error_name: Option<String>,
    pub reply_serial: Option<u32>,
    pub destination: Option<String>,
    pub sender: Option<String>,
    pub body: Vec<Value>,
}

impl Message {
    fn empty(kind: Kind) -> Message {
        Message {
            kind,
            flags: 0,
            serial: 0,
            path: None,
            interface: None,
            member: None,
            error_name: None,
            reply_serial: None,
            destination: None,
            sender: None,
            body: Vec::new(),
        }
    }

    /// A call of `interface.member` on the object `path` of `destination`.
    pub fn method_call(
        destination: &str,
        path: &str,
        interface: &str,
        member: &str,
        body: Vec<Value>,
    ) -> Message {
        Message {
            path: Some(path.into()),
            interface: Some(interface.into()),
            member: Some(member.into()),
            destination: Some(destination.into()),
            body,
            ..Message::empty(Kind::MethodCall)
        }
    }

    /// A signal `interface.member` from the object `path`, to everyone listening.
    pub fn signal(path: &str, interface: &str, member: &str, body: Vec<Value>) -> Message {
        Message {
            path: Some(path.into()),
            interface: Some(interface.into()),
            member: Some(member.into()),
            body,
            ..Message::empty(Kind::Signal)
        }
    }

    /// The successful answer to `call`.
    pub fn method_return(call: &Message, body: Vec<Value>) -> Message {
        Message {
            reply_serial: Some(call.serial),
            destination: call.sender.clone(),
            body,
            ..Message::empty(Kind::MethodReturn)
        }
    }

    /// The error answer to `call`: an error name such as
    /// `org.freedesktop.DBus.Error.UnknownMethod` and a sentence for people.
    pub fn error(call: &Message, name: &str, text: &str) -> Message {
        Message {
            error_name: Some(name.into()),
            reply_serial: Some(call.serial),
            destination: call.sender.clone(),
            body: vec![Value::str(text)],
            ..Message::empty(Kind::Error)
        }
    }

    /// Whether the sender asked for no reply.
    pub fn no_reply_expected(&self) -> bool {
        self.flags & NO_REPLY_EXPECTED != 0
    }

    /// The body's signature.
    pub fn signature(&self) -> String {
        signature_of(&self.body)
    }

    /// The message's bytes, little-endian, with `serial` (never 0).
    pub fn encode(&self, serial: u32) -> Result<Vec<u8>> {
        if serial == 0 {
            return Err(Error::Malformed("serial 0"));
        }
        let mut body = Writer::new();
        for v in &self.body {
            body.value(v)?;
        }
        let body_len =
            u32::try_from(body.buf.len()).map_err(|_| Error::TooLarge(body.buf.len()))?;

        let mut fields: Vec<(u8, Value)> = Vec::new();
        let text = |s: &Option<String>| s.as_ref().map(|s| Value::Str(s.clone()));
        if let Some(p) = &self.path {
            fields.push((PATH, Value::ObjPath(p.clone())));
        }
        if let Some(v) = text(&self.interface) {
            fields.push((INTERFACE, v));
        }
        if let Some(v) = text(&self.member) {
            fields.push((MEMBER, v));
        }
        if let Some(v) = text(&self.error_name) {
            fields.push((ERROR_NAME, v));
        }
        if let Some(r) = self.reply_serial {
            fields.push((REPLY_SERIAL, Value::U32(r)));
        }
        if let Some(v) = text(&self.destination) {
            fields.push((DESTINATION, v));
        }
        if let Some(v) = text(&self.sender) {
            fields.push((SENDER, v));
        }
        let signature = self.signature();
        if !signature.is_empty() {
            fields.push((SIGNATURE, Value::Sig(signature)));
        }

        let mut w = Writer::new();
        w.u8(b'l');
        w.u8(self.kind as u8);
        w.u8(self.flags);
        w.u8(1);
        w.u32(body_len);
        w.u32(serial);
        let fields = Value::Array(
            sig::Type::Struct(vec![sig::Type::Byte, sig::Type::Variant]),
            fields
                .into_iter()
                .map(|(code, v)| Value::Struct(vec![Value::Byte(code), Value::variant(v)]))
                .collect(),
        );
        w.value(&fields)?;
        w.align(8);
        w.buf.extend_from_slice(&body.buf);
        if w.buf.len() > MAX_MESSAGE {
            return Err(Error::TooLarge(w.buf.len()));
        }
        Ok(w.buf)
    }

    /// Decodes one whole message (as many bytes as [`frame_length`] said).
    pub fn decode(bytes: &[u8]) -> Result<Message> {
        let big_endian = match bytes.first() {
            Some(b'l') => false,
            Some(b'B') => true,
            _ => return Err(Error::Malformed("unknown byte order")),
        };
        let mut r = Reader::new(bytes, big_endian);
        r.u8()?;
        let kind = match r.u8()? {
            1 => Kind::MethodCall,
            2 => Kind::MethodReturn,
            3 => Kind::Error,
            4 => Kind::Signal,
            // The specification says to ignore messages of unknown types; the caller drops it.
            _ => return Err(Error::Malformed("unknown message type")),
        };
        let flags = r.u8()?;
        if r.u8()? != 1 {
            return Err(Error::Malformed("unknown protocol version"));
        }
        let body_len = r.u32()? as usize;
        let serial = r.u32()?;
        if serial == 0 {
            return Err(Error::Malformed("serial 0"));
        }
        let fields = r.value(&sig::Type::Array(Box::new(sig::Type::Struct(vec![
            sig::Type::Byte,
            sig::Type::Variant,
        ]))))?;
        r.align(8)?;
        let body_start = r.position();
        if bytes.len() - body_start != body_len {
            return Err(Error::Malformed("body length does not match"));
        }

        let mut m = Message {
            flags,
            serial,
            ..Message::empty(kind)
        };
        let mut signature = String::new();
        let Value::Array(_, fields) = fields else {
            return Err(Error::Malformed("header fields"));
        };
        for field in fields {
            let Value::Struct(pair) = field else {
                return Err(Error::Malformed("header field"));
            };
            let (Some(Value::Byte(code)), Some(Value::Variant(v))) = (pair.first(), pair.get(1))
            else {
                return Err(Error::Malformed("header field"));
            };
            let string = || match &**v {
                Value::Str(s) => Ok(s.clone()),
                _ => Err(Error::Malformed("header field of the wrong type")),
            };
            match *code {
                PATH => match &**v {
                    Value::ObjPath(p) => m.path = Some(p.clone()),
                    _ => return Err(Error::Malformed("header field of the wrong type")),
                },
                INTERFACE => m.interface = Some(string()?),
                MEMBER => m.member = Some(string()?),
                ERROR_NAME => m.error_name = Some(string()?),
                REPLY_SERIAL => match &**v {
                    Value::U32(s) => m.reply_serial = Some(*s),
                    _ => return Err(Error::Malformed("header field of the wrong type")),
                },
                DESTINATION => m.destination = Some(string()?),
                SENDER => m.sender = Some(string()?),
                SIGNATURE => match &**v {
                    Value::Sig(s) => signature = s.clone(),
                    _ => return Err(Error::Malformed("header field of the wrong type")),
                },
                UNIX_FDS => match &**v {
                    // We never negotiate file descriptors, so none can be attached.
                    Value::U32(0) => {}
                    _ => return Err(Error::Malformed("file descriptors were not negotiated")),
                },
                // Unknown fields must be ignored.
                _ => {}
            }
        }
        let required = match kind {
            Kind::MethodCall => m.path.is_some() && m.member.is_some(),
            Kind::MethodReturn => m.reply_serial.is_some(),
            Kind::Error => m.error_name.is_some() && m.reply_serial.is_some(),
            Kind::Signal => m.path.is_some() && m.interface.is_some() && m.member.is_some(),
        };
        if !required {
            return Err(Error::Malformed("a required header field is missing"));
        }
        if m.path.as_deref().is_some_and(|p| !is_object_path(p)) {
            return Err(Error::Malformed("invalid object path"));
        }

        // The body is read from its own start, which is on an 8-byte boundary of the message,
        // so alignment counted from there is the same.
        let mut body = Reader::new(&bytes[body_start..], big_endian);
        for t in sig::parse(&signature)? {
            m.body.push(body.value(&t)?);
        }
        if !body.at_end() {
            return Err(Error::Malformed("body longer than its signature"));
        }
        Ok(m)
    }
}

/// How many bytes the message starting with these 16 bytes has in all, or an error when it is
/// not a message or longer than `max`.
pub fn frame_length(start: &[u8; 16], max: usize) -> Result<usize> {
    let big_endian = match start[0] {
        b'l' => false,
        b'B' => true,
        _ => return Err(Error::Malformed("unknown byte order")),
    };
    if start[3] != 1 {
        return Err(Error::Malformed("unknown protocol version"));
    }
    let word = |at: usize| {
        let b = [start[at], start[at + 1], start[at + 2], start[at + 3]];
        if big_endian {
            u32::from_be_bytes(b)
        } else {
            u32::from_le_bytes(b)
        }
    };
    let body = word(4) as usize;
    let fields = word(12) as usize;
    // 64-bit sums of two 32-bit numbers cannot overflow; on a 32-bit system they are checked.
    let total = 16usize
        .checked_add(fields)
        .map(|n| n.next_multiple_of(8))
        .and_then(|n| n.checked_add(body))
        .ok_or(Error::TooLarge(usize::MAX))?;
    if total > max.min(MAX_MESSAGE) {
        return Err(Error::TooLarge(total));
    }
    Ok(total)
}

/// The frame length with this client's own limit for incoming messages.
pub fn incoming_frame_length(start: &[u8; 16]) -> Result<usize> {
    frame_length(start, MAX_INCOMING)
}

#[cfg(test)]
mod tests;
