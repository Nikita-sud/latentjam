// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Linux and macOS: a Unix-domain socket, and a lock file whose holder is the first copy.
//!
//! Both are in a folder of their own, `latentjam-<key>`, made with mode 0700 (and refused if it is
//! not only the user's), under the first of: `$XDG_RUNTIME_DIR` (Linux, the session's private
//! folder), the user's own temporary folder (macOS, `/var/folders/…/T`, mode 0700), the program's
//! cache folder. A socket's path must fit in 104 bytes; a place where it does not is skipped. No
//! session bus is needed: this works headless and in containers.
//!
//! Who is first is decided by the lock (`flock`), which the system takes in one step and gives up
//! when the holder's process ends however it ends; so a socket file left behind by a copy that
//! crashed is just removed by the next first copy, and two copies started at once cannot both
//! listen. The socket is made 0600 as well.

use std::fs::{DirBuilder, File, OpenOptions, TryLockError};
use std::io;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The longest socket path used: macOS allows 103 bytes, Linux 107.
const MAX_SOCKET_PATH: usize = 100;
/// How long one connection may take to send its message or to answer.
const TIMEOUT: Duration = Duration::from_secs(5);

pub struct Transport {
    lock: PathBuf,
    socket: PathBuf,
}

pub struct Server {
    lock: File,
    listener: UnixListener,
    socket: PathBuf,
}

/// Holds the lock; dropped, removes the socket's name and then gives the lock up.
pub struct Guard {
    socket: PathBuf,
    _lock: File,
}

impl Drop for Guard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.socket);
    }
}

impl Transport {
    pub fn new(key: &str, cache: &Path) -> io::Result<Self> {
        let name = format!("latentjam-{key}");
        let mut last = io::Error::other("no private folder for the socket");
        for base in bases(cache) {
            let dir = base.join(&name);
            let socket = dir.join("socket");
            if socket.as_os_str().len() > MAX_SOCKET_PATH {
                last = io::Error::other(format!("{} is too long a socket path", socket.display()));
                continue;
            }
            match private_dir(&dir) {
                Ok(()) => {
                    return Ok(Transport {
                        lock: dir.join("lock"),
                        socket,
                    })
                }
                Err(e) => last = io::Error::new(e.kind(), format!("{}: {e}", dir.display())),
            }
        }
        Err(last)
    }
}

impl super::Transport for Transport {
    type Server = Server;
    type Client = UnixStream;

    fn claim(&mut self) -> io::Result<Option<Server>> {
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(&self.lock)?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Ok(None),
            Err(TryLockError::Error(e)) => return Err(e),
        }
        // Holding the lock, any socket file there is one a copy left behind when it ended.
        match std::fs::remove_file(&self.socket) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        let listener = UnixListener::bind(&self.socket)?;
        std::fs::set_permissions(&self.socket, std::fs::Permissions::from_mode(0o600))?;
        Ok(Some(Server {
            lock,
            listener,
            socket: self.socket.clone(),
        }))
    }

    fn connect(&mut self) -> io::Result<UnixStream> {
        let c = UnixStream::connect(&self.socket)?;
        c.set_read_timeout(Some(TIMEOUT))?;
        c.set_write_timeout(Some(TIMEOUT))?;
        Ok(c)
    }
}

/// One thread blocked in `accept` until a later start connects; nothing runs while none does.
pub fn serve(
    server: Server,
    mut take: impl FnMut(Vec<Vec<u8>>) + Send + 'static,
) -> io::Result<Guard> {
    let Server {
        lock,
        listener,
        socket,
    } = server;
    std::thread::Builder::new()
        .name("instance".into())
        .spawn(move || {
            // `accept` is retried by the standard library when a signal interrupts it; any
            // other error (out of file handles, say) ends the serving, not the program.
            for c in listener.incoming() {
                let Ok(mut c) = c else { break };
                if c.set_read_timeout(Some(TIMEOUT)).is_err()
                    || c.set_write_timeout(Some(TIMEOUT)).is_err()
                {
                    continue;
                }
                if let Err(e) = super::wire::serve_one(&mut c, &mut take) {
                    eprintln!("[instance] a later start's message was not taken: {e}");
                }
            }
        })?;
    Ok(Guard {
        socket,
        _lock: lock,
    })
}

/// Where the socket's folder may go, best first.
fn bases(cache: &Path) -> Vec<PathBuf> {
    // The session's own folder on Linux, the user's temporary folder on macOS.
    #[cfg(target_os = "linux")]
    let system = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute());
    #[cfg(target_os = "macos")]
    let system = Some(std::env::temp_dir());
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let system: Option<PathBuf> = None;
    system.into_iter().chain([cache.to_path_buf()]).collect()
}

/// Makes `dir` (mode 0700) if missing, and checks it is a folder, not a link, and that no one but
/// its owner may enter it; one the user owns with a wider mode is narrowed first.
fn private_dir(dir: &Path) -> io::Result<()> {
    let base = dir.parent().ok_or(io::ErrorKind::NotFound)?;
    std::fs::create_dir_all(base)?;
    match DirBuilder::new().mode(0o700).create(dir) {
        Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
        _ => {}
    }
    let meta = std::fs::symlink_metadata(dir)?;
    if !meta.is_dir() {
        return Err(io::Error::other("not a folder"));
    }
    if meta.permissions().mode() & 0o077 != 0 {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
        if std::fs::symlink_metadata(dir)?.permissions().mode() & 0o077 != 0 {
            return Err(io::Error::other("others may enter it"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::{claim_late, decide, wire, Decision, Transport as _};
    use super::*;
    use std::sync::mpsc;
    use std::time::Instant;

    /// How long a test waits for the serving thread before it fails: the time after which cargo's
    /// test runner reports a test as running too long (a hand-over takes milliseconds here; a
    /// slow or busy machine may take many times that and still pass).
    const WAIT: Duration = Duration::from_secs(60);

    fn scratch(name: &str) -> PathBuf {
        // Short: a socket path must fit in about 100 bytes.
        let dir = PathBuf::from("/tmp").join(format!("lji-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn transport(cache: &Path) -> Transport {
        // The cache folder only: the test must not depend on XDG_RUNTIME_DIR or TMPDIR.
        let dir = cache.join("latentjam-k");
        private_dir(&dir).unwrap();
        Transport {
            lock: dir.join("lock"),
            socket: dir.join("socket"),
        }
    }

    /// Two real endpoints over the real socket: the first takes the place, the second reaches
    /// it and hands over paths that are not UTF-8; a third, after the first is gone, is first.
    #[test]
    fn a_second_start_hands_its_paths_to_the_first() {
        use std::os::unix::ffi::OsStrExt;
        let cache = scratch("two");
        let odd = cache.join(std::ffi::OsStr::from_bytes(b"caf\xe9 song.flac"));
        // Not made: macOS's file system refuses a name that is not UTF-8; the bytes go over as
        // they are all the same.
        let list = cache.join("mix.m3u8");
        std::fs::write(&list, b"#EXTM3U\n").unwrap();

        let mut first = transport(&cache);
        let Decision::First(server) = decide(&mut first, true, 1, |_| {}) else {
            panic!("the first start is first");
        };
        let socket_mode = std::fs::metadata(&first.socket)
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(socket_mode & 0o777, 0o600);
        let dir_mode = std::fs::metadata(cache.join("latentjam-k"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(dir_mode & 0o777, 0o700);

        let (tx, rx) = mpsc::channel();
        let guard = serve(server, move |p| tx.send(p).unwrap()).unwrap();

        let mut second = transport(&cache);
        let Decision::Second(mut c) = decide(&mut second, true, 3, |_| {}) else {
            panic!("the second start reaches the first");
        };
        let sent = vec![
            odd.as_os_str().as_bytes().to_vec(),
            list.as_os_str().as_bytes().to_vec(),
        ];
        wire::hand_over(&mut c, &sent).unwrap();
        assert_eq!(rx.recv_timeout(WAIT).unwrap(), sent);
        // Only the window: no paths.
        let Decision::Second(mut c) = decide(&mut second, true, 3, |_| {}) else {
            panic!("again");
        };
        wire::hand_over(&mut c, &[]).unwrap();
        assert!(rx.recv_timeout(WAIT).unwrap().is_empty());
        // Garbage is refused and the first copy goes on serving.
        {
            use std::io::{Read, Write};
            let mut raw = UnixStream::connect(&second.socket).unwrap();
            raw.write_all(b"\x00\x01garbage").unwrap();
            // The first copy may have refused and closed already: then there is nothing to shut.
            let _ = raw.shutdown(std::net::Shutdown::Write);
            let mut answer = Vec::new();
            let _ = raw.read_to_end(&mut answer);
            assert!(answer.is_empty());
        }
        let Decision::Second(mut c) = decide(&mut second, true, 3, |_| {}) else {
            panic!("still serving");
        };
        wire::hand_over(&mut c, &sent[..1]).unwrap();
        assert_eq!(rx.recv_timeout(WAIT).unwrap(), sent[..1]);

        // The first copy ends: a later start is first, and the old socket is not in its way.
        // Tries until it is: a process another test starts in this moment may hold a copy of the lock's
        // descriptor until it runs its program (the program itself has no part in this).
        drop(guard);
        let mut third = transport(&cache);
        let until = Instant::now() + WAIT;
        assert!(matches!(
            decide(&mut third, true, u32::MAX, |_| {
                assert!(Instant::now() < until, "the lock was never free again");
                std::thread::sleep(Duration::from_millis(20));
            }),
            Decision::First(_)
        ));
        let _ = std::fs::remove_dir_all(&cache);
    }

    /// A socket file left by a copy that crashed (nobody holds the lock) is taken over.
    #[test]
    fn a_stale_socket_is_taken_over() {
        let cache = scratch("stale");
        let mut t = transport(&cache);
        let old = UnixListener::bind(&t.socket).unwrap();
        // The file stays, nobody listens. (Not checked by connecting: on macOS a process another
        // test starts in the moment between making a socket and marking it close-on-exec keeps
        // it open. The program makes its socket before it starts any thread.)
        drop(old);
        assert!(t.socket.exists());
        let Ok(Some(server)) = t.claim() else {
            panic!("the place is taken over");
        };
        // The new socket is the one listening at the path.
        let (tx, rx) = mpsc::channel();
        let _guard = serve(server, move |p| tx.send(p).unwrap()).unwrap();
        wire::hand_over(
            &mut UnixStream::connect(&t.socket).unwrap(),
            &[b"/x".to_vec()],
        )
        .unwrap();
        assert_eq!(rx.recv_timeout(WAIT).unwrap(), [b"/x".to_vec()]);
        let _ = std::fs::remove_dir_all(&cache);
    }

    /// The first has the place and still waits for the data folder: a start that reaches it now is
    /// answered once it serves.
    #[test]
    fn a_first_that_serves_later_still_takes_what_was_handed_over() {
        let cache = scratch("later");
        let mut first = transport(&cache);
        let Some(server) = first.claim().unwrap() else {
            panic!("first");
        };
        let mut second = transport(&cache);
        let Decision::Second(mut c) = decide(&mut second, true, 3, |_| {}) else {
            panic!("the place is reached before it serves");
        };
        c.set_read_timeout(Some(WAIT)).unwrap();
        let handing = std::thread::spawn(move || wire::hand_over(&mut c, &[]));
        let (tx, rx) = mpsc::channel();
        let _guard = serve(server, move |p| tx.send(p).unwrap()).unwrap();
        assert!(rx.recv_timeout(WAIT).unwrap().is_empty());
        handing.join().unwrap().unwrap();
        let _ = std::fs::remove_dir_all(&cache);
    }

    /// The first gives up without the data folder: the start that waits for its answer learns it
    /// from the broken connection, and can have the place itself.
    #[test]
    fn a_first_that_gives_up_leaves_its_place_to_the_start_it_kept() {
        let cache = scratch("gives");
        let mut first = transport(&cache);
        let Some(server) = first.claim().unwrap() else {
            panic!("first");
        };
        let mut second = transport(&cache);
        let Decision::Second(mut c) = decide(&mut second, true, 3, |_| {}) else {
            panic!("the place is reached before it serves");
        };
        drop(server);
        assert!(wire::hand_over(&mut c, &[]).is_err());
        // Tries for as long as a process another test starts may hold a copy of the lock.
        let until = Instant::now() + WAIT;
        let got = claim_late(&mut second, u32::MAX, |_| {
            assert!(Instant::now() < until, "the lock was never free again");
            std::thread::sleep(Duration::from_millis(20));
        });
        assert!(got.is_some());
        let _ = std::fs::remove_dir_all(&cache);
    }

    /// The lock is held: a start that never hands over runs alone instead of reaching the first.
    #[test]
    fn a_listen_only_start_runs_alone_beside_a_first() {
        let cache = scratch("listen");
        let mut first = transport(&cache);
        let Some(_server) = first.claim().unwrap() else {
            panic!("first");
        };
        let mut other = transport(&cache);
        assert!(matches!(
            decide(&mut other, false, 3, |_| {}),
            Decision::Alone
        ));
        let _ = std::fs::remove_dir_all(&cache);
    }

    #[test]
    fn a_folder_others_may_enter_is_narrowed() {
        let cache = scratch("mode");
        let dir = cache.join("latentjam-x");
        std::fs::create_dir(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o777)).unwrap();
        private_dir(&dir).unwrap();
        let mode = std::fs::metadata(&dir).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
        // A link is not a folder of ours.
        let link = cache.join("latentjam-link");
        std::os::unix::fs::symlink(&dir, &link).unwrap();
        assert!(private_dir(&link).is_err());
        let _ = std::fs::remove_dir_all(&cache);
    }

    #[test]
    fn a_socket_path_that_does_not_fit_is_not_used() {
        let cache = scratch("long").join("x".repeat(120));
        let placed = Transport::new("0123456789abcdef", &cache);
        // Linux may still place it under XDG_RUNTIME_DIR, macOS under its temporary folder.
        if let Ok(t) = placed {
            assert!(t.socket.as_os_str().len() <= MAX_SOCKET_PATH);
            assert!(!t.socket.starts_with(&cache));
            let _ = std::fs::remove_dir_all(t.socket.parent().unwrap());
        }
        let _ = std::fs::remove_dir_all(cache.parent().unwrap());
    }
}
