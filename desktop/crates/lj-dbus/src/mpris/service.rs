// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The MPRIS model on a bus connection: takes the well-known name, answers calls on the
//! connection's thread, and sends the signals a new state calls for from the thread that hands it
//! over.

use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::Instant;

use super::{Model, PlayerState, Request, RootState, BUS_NAME};
use crate::bus::{self, Bus, Incoming, ALREADY_OWNER, DO_NOT_QUEUE, PRIMARY_OWNER};
use crate::{Error, Result};

type Handler = Arc<Mutex<Option<Box<dyn Fn(Request) + Send>>>>;

/// A running MPRIS service. Dropping it closes the connection, which releases the name.
pub struct Service {
    bus: Arc<Bus>,
    model: Arc<Mutex<Model>>,
    handler: Handler,
    thread: Option<JoinHandle<()>>,
    name: String,
}

impl Service {
    /// Connects to this session's bus and starts serving.
    #[cfg(target_os = "linux")]
    pub fn on_session_bus(root: RootState, player: PlayerState) -> Result<Service> {
        let (bus, incoming) = Bus::session()?;
        let machine_id = ["/etc/machine-id", "/var/lib/dbus/machine-id"]
            .iter()
            .find_map(|p| std::fs::read_to_string(p).ok())
            .map(|s| s.trim().to_string())
            .filter(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()));
        Service::start(bus, incoming, root, player, machine_id)
    }

    /// Serves on a connection that said hello: asks for [`BUS_NAME`] (or, when another copy of
    /// the program holds it, `BUS_NAME.instance<pid>`), then answers calls on its own thread.
    pub fn start(
        bus: Arc<Bus>,
        mut incoming: Incoming,
        root: RootState,
        player: PlayerState,
        machine_id: Option<String>,
    ) -> Result<Service> {
        let mut name = BUS_NAME.to_string();
        let mut code = bus.request_name(&mut incoming, &name, DO_NOT_QUEUE)?;
        if code != PRIMARY_OWNER && code != ALREADY_OWNER {
            name = format!("{BUS_NAME}.instance{}", std::process::id());
            code = bus.request_name(&mut incoming, &name, DO_NOT_QUEUE)?;
        }
        if code != PRIMARY_OWNER && code != ALREADY_OWNER {
            bus.close();
            return Err(Error::Remote {
                name: "RequestName".into(),
                text: format!("the bus did not give the name {name} (answer {code})"),
            });
        }
        let mut model = Model::new(root, player, Instant::now());
        model.set_machine_id(machine_id);
        let model = Arc::new(Mutex::new(model));
        let handler: Handler = Arc::new(Mutex::new(None));
        let thread = {
            let model = model.clone();
            let handler = handler.clone();
            bus::serve(bus.clone(), incoming, move |bus, message| {
                let outcome = model
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .handle(&message, Instant::now());
                if let Some(reply) = outcome.reply {
                    let _ = bus.send(&reply);
                }
                if let Some(request) = outcome.request {
                    if let Some(h) = handler
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .as_ref()
                    {
                        h(request);
                    }
                }
            })?
        };
        Ok(Service {
            bus,
            model,
            handler,
            thread: Some(thread),
            name,
        })
    }

    /// The well-known name the service holds.
    pub fn bus_name(&self) -> &str {
        &self.name
    }

    /// Whether the connection still stands (the bus may go away).
    pub fn is_connected(&self) -> bool {
        !self.bus.is_closed()
    }

    /// Where requests from clients go. They are called on the connection's thread.
    pub fn set_handler(&self, handler: Box<dyn Fn(Request) + Send>) {
        *self.handler.lock().unwrap_or_else(PoisonError::into_inner) = Some(handler);
    }

    /// Takes the player's state and sends what changed. The signals are sent under the model's
    /// lock so they leave in the order the states came.
    pub fn set_player(&self, state: PlayerState) {
        let mut model = self.model.lock().unwrap_or_else(PoisonError::into_inner);
        for signal in model.set_player(state, Instant::now()) {
            let _ = self.bus.send(&signal);
        }
    }

    /// Takes the program's state and sends what changed.
    pub fn set_root(&self, root: RootState) {
        let mut model = self.model.lock().unwrap_or_else(PoisonError::into_inner);
        for signal in model.set_root(root) {
            let _ = self.bus.send(&signal);
        }
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        self.bus.close();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
