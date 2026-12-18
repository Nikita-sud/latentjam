// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Where the session bus listens (D-Bus Specification, "Server Addresses"): the environment's
//! `DBUS_SESSION_BUS_ADDRESS` lists addresses separated by `;`, each a transport name, a colon
//! and `key=value` pairs separated by `,`, with values percent-escaped. Only the Unix socket
//! transport is taken, at a path (`unix:path=`) or in Linux's abstract namespace
//! (`unix:abstract=`). Without the variable, systemd's place `$XDG_RUNTIME_DIR/bus` is tried.

use std::path::PathBuf;

/// One place a bus may listen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Endpoint {
    /// A socket file.
    Path(PathBuf),
    /// A name in Linux's abstract socket namespace (raw bytes, without the leading NUL).
    Abstract(Vec<u8>),
}

/// The Unix-socket endpoints of an address list, in order. Others are skipped.
pub fn parse(addresses: &str) -> Vec<Endpoint> {
    addresses.split(';').filter_map(one).collect()
}

fn one(address: &str) -> Option<Endpoint> {
    let (transport, pairs) = address.split_once(':')?;
    if transport != "unix" {
        return None;
    }
    let mut found = None;
    for pair in pairs.split(',') {
        let Some((key, value)) = pair.split_once('=') else {
            continue;
        };
        let value = unescape(value)?;
        match key {
            "path" if !value.is_empty() => found = Some(Endpoint::Path(path_of(value))),
            "abstract" if !value.is_empty() => found = Some(Endpoint::Abstract(value)),
            _ => {}
        }
    }
    found
}

#[cfg(unix)]
fn path_of(bytes: Vec<u8>) -> PathBuf {
    use std::os::unix::ffi::OsStringExt;
    PathBuf::from(std::ffi::OsString::from_vec(bytes))
}

#[cfg(not(unix))]
fn path_of(bytes: Vec<u8>) -> PathBuf {
    PathBuf::from(String::from_utf8_lossy(&bytes).into_owned())
}

/// Undoes `%xx` escapes; `None` for a broken escape.
fn unescape(value: &str) -> Option<Vec<u8>> {
    let b = value.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    Some(out)
}

/// Where this session's bus may be: the environment's list, else `$XDG_RUNTIME_DIR/bus`.
pub fn session_endpoints() -> Vec<Endpoint> {
    from_environment(
        std::env::var("DBUS_SESSION_BUS_ADDRESS").ok().as_deref(),
        std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from),
    )
}

fn from_environment(address: Option<&str>, runtime_dir: Option<PathBuf>) -> Vec<Endpoint> {
    if let Some(a) = address.filter(|a| !a.is_empty()) {
        return parse(a);
    }
    runtime_dir
        .filter(|d| d.is_absolute())
        .map(|d| vec![Endpoint::Path(d.join("bus"))])
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unix_addresses_are_found_in_order() {
        assert_eq!(
            parse("tcp:host=localhost,port=1;unix:path=/run/user/1000/bus,guid=ab12;unix:abstract=/tmp/dbus-X%2c1"),
            [
                Endpoint::Path("/run/user/1000/bus".into()),
                Endpoint::Abstract(b"/tmp/dbus-X,1".to_vec()),
            ]
        );
        assert_eq!(parse("unix:path=/a%20b"), [Endpoint::Path("/a b".into())]);
        assert!(parse("unix:path=/a%2").is_empty());
        assert!(parse("unix:tmpdir=/tmp").is_empty());
        assert!(parse("").is_empty());
        assert!(parse("launchd:env=X").is_empty());
    }

    // The bus and its file addresses are Unix paths: on Windows they are not absolute.
    #[cfg(unix)]
    #[test]
    fn without_the_variable_the_runtime_dir_is_tried() {
        assert_eq!(
            from_environment(None, Some("/run/user/7".into())),
            [Endpoint::Path("/run/user/7/bus".into())]
        );
        assert!(from_environment(Some(""), Some("relative".into())).is_empty());
        assert_eq!(
            from_environment(Some("unix:path=/x"), Some("/run/user/7".into())),
            [Endpoint::Path("/x".into())]
        );
    }
}
