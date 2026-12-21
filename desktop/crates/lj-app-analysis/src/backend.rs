// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Starting the analysis process: the app's own program with [`WORKER_ARG`](crate::WORKER_ARG),
//! its standard input and output piped, its errors going where the app's go.

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex, PoisonError};

use crate::protocol::{self, FromWorker, ToWorker};

/// What a running analysis process says, in order; `Exited` is the last.
#[derive(Clone, Debug, PartialEq)]
pub enum WorkerEvent {
    Message(FromWorker),
    /// The process ended; `clean` when it exited by itself with success.
    Exited {
        clean: bool,
    },
}

/// Receives a process's events, on a thread of the backend's.
pub type Sink = Box<dyn FnMut(WorkerEvent) + Send>;

/// A running analysis process.
pub trait WorkerHandle: Send {
    /// Sends a message; an error when the process is gone.
    fn send(&mut self, message: &ToWorker) -> std::io::Result<()>;
    /// Closes its input: it cancels what it does, saves and ends.
    fn close(&mut self);
    /// Ends it at once.
    fn kill(&mut self);
}

/// Starts analysis processes.
pub trait Backend: Send {
    fn spawn(&mut self, sink: Sink) -> std::io::Result<Box<dyn WorkerHandle>>;
}

/// A program and its arguments, run as the analysis process.
pub struct ChildBackend {
    program: PathBuf,
    args: Vec<String>,
    envs: Vec<(String, String)>,
}

impl ChildBackend {
    /// This program, started with [`WORKER_ARG`](crate::WORKER_ARG), told which build it is
    /// started by ([`protocol::APP_BUILD_ENV`]): the file is read now, at the app's start, so a
    /// program replaced on disk later (an update under a running app) refuses to serve it.
    pub fn this_program() -> std::io::Result<ChildBackend> {
        let program = std::env::current_exe()?;
        let build = protocol::build_identity(Some(&program));
        Ok(ChildBackend {
            program,
            args: vec![crate::WORKER_ARG.to_string()],
            envs: vec![(protocol::APP_BUILD_ENV.to_string(), build)],
        })
    }

    /// Another program (tests: the test binary running its worker entry).
    pub fn new(program: PathBuf, args: Vec<String>, envs: Vec<(String, String)>) -> ChildBackend {
        ChildBackend {
            program,
            args,
            envs,
        }
    }
}

struct ChildHandle {
    child: Arc<Mutex<Child>>,
    stdin: Option<ChildStdin>,
}

impl WorkerHandle for ChildHandle {
    fn send(&mut self, message: &ToWorker) -> std::io::Result<()> {
        let stdin = self
            .stdin
            .as_mut()
            .ok_or_else(|| std::io::Error::other("closed"))?;
        writeln!(stdin, "{}", protocol::encode(message))?;
        stdin.flush()
    }

    fn close(&mut self) {
        self.stdin = None;
    }

    fn kill(&mut self) {
        self.stdin = None;
        let _ = self
            .child
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .kill();
    }
}

impl Backend for ChildBackend {
    fn spawn(&mut self, mut sink: Sink) -> std::io::Result<Box<dyn WorkerHandle>> {
        let mut command = Command::new(&self.program);
        command
            .args(&self.args)
            .envs(self.envs.iter().map(|(k, v)| (k, v)))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        let mut child = command.spawn()?;
        let stdin = child.stdin.take();
        let stdout = child.stdout.take();
        let child = Arc::new(Mutex::new(child));
        let reader_child = Arc::clone(&child);
        std::thread::Builder::new()
            .name("lj-analysis-reader".into())
            .spawn(move || {
                if let Some(out) = stdout {
                    for line in BufReader::new(out).lines() {
                        let Ok(line) = line else { break };
                        if let Some(m) = protocol::decode::<FromWorker>(&line) {
                            sink(WorkerEvent::Message(m));
                        }
                    }
                }
                // The output closed: the process is ending.
                let status = reader_child
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .wait();
                sink(WorkerEvent::Exited {
                    clean: status.is_ok_and(|s| s.success()),
                });
            })?;
        Ok(Box::new(ChildHandle { child, stdin }))
    }
}
