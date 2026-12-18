// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The MPRIS model on a bus connection: takes the well-known name, answers calls on the
//! connection's thread, and sends the signals a new state calls for from the thread that hands it
//! over.
//!
//! # Connecting again
//!
//! The session bus can go away under a running program: the bus is restarted, or the listener
//! logs out and in again without the program ending. The controls would then be gone until the
//! program restarts. A service made with [`Service::with_connector`] connects again instead, on a
//! thread of its own that sleeps on a condition variable and wakes only when asked:
//!
//! - when the connection is found broken: its reading thread sees the end of the stream (the bus
//!   closed the socket), or a send fails;
//! - when the player hands over a state that would be signalled (something changed) while there
//!   is no connection;
//! - while that fails and the player is playing, after each delay of [`RETRY_DELAYS`] (1, 2, 4, 8,
//!   16, then 30, 30 and 30 seconds: about two minutes in all), and then not again until the next
//!   such state.
//!
//! At rest (connected, or disconnected and not playing) nothing wakes: there is no timer. The
//! delays fit what breaks the connection. A restarted bus is back within a second or so (systemd
//! restarts a failed unit after 100 ms unless told otherwise), and a new login starts the user's
//! bus among its first services, within seconds: the first delays catch both quickly. A bus that
//! stays away costs nine attempts in two minutes and then none until the player has news (a
//! pause, a resume, the next track), each of which makes one attempt and, while playing, one more
//! round. The player hands its state over about once a second while playing, but an unchanged
//! state is no news. An attempt never runs on the thread that hands the state over: the handshake
//! may wait up to [`crate::bus::REPLY_TIMEOUT`] on a stuck bus.
//!
//! Connected again, the service asks for its name as at the start, answers calls from the model
//! (which kept every state handed over meanwhile), and announces the whole player state in one
//! `PropertiesChanged`.

use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::{Model, PlaybackStatus, PlayerState, Request, RootState, BUS_NAME};
use crate::bus::{self, Bus, Incoming, ALREADY_OWNER, DO_NOT_QUEUE, PRIMARY_OWNER};
use crate::message::Message;
use crate::{Error, Result};

type Handler = Mutex<Option<Box<dyn Fn(Request) + Send>>>;

/// Opens a new connection to the bus that has said hello ([`Bus::session`] for the real one).
pub type Connector = Box<dyn Fn() -> Result<(Arc<Bus>, Incoming)> + Send + Sync>;

/// The waits between attempts while the connection is gone and the player plays (the module
/// documentation says why these).
pub const RETRY_DELAYS: [Duration; 8] = [
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(4),
    Duration::from_secs(8),
    Duration::from_secs(16),
    Duration::from_secs(30),
    Duration::from_secs(30),
    Duration::from_secs(30),
];

/// A running MPRIS service. Dropping it closes the connection, which releases the name.
///
/// Made with [`Service::with_connector`] (as `Service::on_session_bus` is), it connects again
/// when the bus goes away: at once when the connection is found broken, then at the next state
/// that changes something, and while the player plays after each of [`RETRY_DELAYS`]. Nothing
/// else wakes it.
pub struct Service {
    shared: Arc<Shared>,
    reconnector: Option<JoinHandle<()>>,
}

struct Shared {
    model: Mutex<Model>,
    handler: Handler,
    link: Mutex<Link>,
    /// Wakes the reconnecting thread.
    wake: Condvar,
    connect: Option<Connector>,
    delays: Vec<Duration>,
    /// Connections made, the first included.
    connections: Mutex<u32>,
}

struct Link {
    bus: Option<Arc<Bus>>,
    reader: Option<JoinHandle<()>>,
    name: String,
    /// An attempt to connect again is asked for.
    wanted: bool,
    stopping: bool,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Service {
    /// Connects to this session's bus and starts serving; connects again when the bus goes away.
    #[cfg(target_os = "linux")]
    pub fn on_session_bus(root: RootState, player: PlayerState) -> Result<Service> {
        let machine_id = ["/etc/machine-id", "/var/lib/dbus/machine-id"]
            .iter()
            .find_map(|p| std::fs::read_to_string(p).ok())
            .map(|s| s.trim().to_string())
            .filter(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()));
        Service::with_connector(
            Box::new(Bus::session),
            root,
            player,
            machine_id,
            RETRY_DELAYS.to_vec(),
        )
    }

    /// Serves on a connection that said hello: asks for [`BUS_NAME`] (or, when another copy of
    /// the program holds it, `BUS_NAME.instance<pid>`), then answers calls on its own thread.
    /// Without a way to connect again, the service ends with this connection.
    pub fn start(
        bus: Arc<Bus>,
        incoming: Incoming,
        root: RootState,
        player: PlayerState,
        machine_id: Option<String>,
    ) -> Result<Service> {
        let shared = Shared::new(root, player, machine_id, None, Vec::new());
        shared.attach(bus, incoming)?;
        Ok(Service {
            shared,
            reconnector: None,
        })
    }

    /// Connects through `connect` and serves as [`Service::start`] does; when the connection
    /// breaks, connects through it again (see the module documentation), waiting `delays` between
    /// attempts while the player plays. Fails when the first connection fails.
    pub fn with_connector(
        connect: Connector,
        root: RootState,
        player: PlayerState,
        machine_id: Option<String>,
        delays: Vec<Duration>,
    ) -> Result<Service> {
        let (bus, incoming) = connect()?;
        let shared = Shared::new(root, player, machine_id, Some(connect), delays);
        shared.attach(bus, incoming)?;
        let spawned = {
            let shared = shared.clone();
            std::thread::Builder::new()
                .name("dbus-reconnect".into())
                .spawn(move || shared.reconnect_loop())
        };
        let mut service = Service {
            shared,
            reconnector: None,
        };
        // Dropped on failure, the service closes the connection it made.
        service.reconnector = Some(spawned?);
        Ok(service)
    }

    /// The well-known name the service holds (after connecting again it may be the instance name,
    /// when another copy took the plain one meanwhile).
    pub fn bus_name(&self) -> String {
        lock(&self.shared.link).name.clone()
    }

    /// Whether a connection stands now (the bus may go away).
    pub fn is_connected(&self) -> bool {
        self.shared.is_connected()
    }

    /// How many connections were made, the first included.
    pub fn connections(&self) -> u32 {
        *lock(&self.shared.connections)
    }

    /// Where requests from clients go. They are called on the connection's thread.
    pub fn set_handler(&self, handler: Box<dyn Fn(Request) + Send>) {
        *lock(&self.shared.handler) = Some(handler);
    }

    /// Takes the player's state and sends what changed. The signals are sent under the model's
    /// lock so they leave in the order the states came. Without a connection, a state that
    /// changed something asks for one.
    pub fn set_player(&self, state: PlayerState) {
        let mut model = lock(&self.shared.model);
        let signals = model.set_player(state, Instant::now());
        self.shared.send(&signals);
    }

    /// Takes the program's state and sends what changed.
    pub fn set_root(&self, root: RootState) {
        let mut model = lock(&self.shared.model);
        let signals = model.set_root(root);
        self.shared.send(&signals);
    }
}

impl Shared {
    fn new(
        root: RootState,
        player: PlayerState,
        machine_id: Option<String>,
        connect: Option<Connector>,
        delays: Vec<Duration>,
    ) -> Arc<Shared> {
        let mut model = Model::new(root, player, Instant::now());
        model.set_machine_id(machine_id);
        Arc::new(Shared {
            model: Mutex::new(model),
            handler: Mutex::new(None),
            link: Mutex::new(Link {
                bus: None,
                reader: None,
                name: String::new(),
                wanted: false,
                stopping: false,
            }),
            wake: Condvar::new(),
            connect,
            delays,
            connections: Mutex::new(0),
        })
    }

    fn is_connected(&self) -> bool {
        lock(&self.link)
            .bus
            .as_ref()
            .is_some_and(|b| !b.is_closed())
    }

    /// Asks the reconnecting thread for an attempt (nothing happens without one).
    fn kick(&self) {
        let mut link = lock(&self.link);
        if !link.stopping {
            link.wanted = true;
            self.wake.notify_all();
        }
    }

    /// Sends `signals` on the connection; without one (or when sending broke it), asks for one.
    /// Called under the model's lock.
    fn send(&self, signals: &[Message]) {
        if signals.is_empty() {
            return;
        }
        let bus = lock(&self.link).bus.clone();
        match bus {
            Some(bus) if !bus.is_closed() => {
                for signal in signals {
                    let _ = bus.send(signal);
                }
                if bus.is_closed() {
                    self.kick();
                }
            }
            _ => self.kick(),
        }
    }

    /// Takes the name on a connection that said hello and starts answering on it.
    fn attach(self: &Arc<Self>, bus: Arc<Bus>, mut incoming: Incoming) -> Result<()> {
        let name = match request_our_name(&bus, &mut incoming) {
            Ok(name) => name,
            Err(e) => {
                bus.close();
                return Err(e);
            }
        };
        let answering = self.clone();
        let ended = self.clone();
        let reader = bus::serve_then(
            bus.clone(),
            incoming,
            move |bus, message| answering.answer(bus, &message),
            move || ended.kick(),
        );
        let reader = match reader {
            Ok(reader) => reader,
            Err(e) => {
                bus.close();
                return Err(e.into());
            }
        };
        *lock(&self.connections) += 1;
        let mut link = lock(&self.link);
        link.bus = Some(bus);
        link.reader = Some(reader);
        link.name = name;
        Ok(())
    }

    /// One incoming message, on the reading thread of the connection `bus`.
    fn answer(&self, bus: &Bus, message: &Message) {
        let outcome = lock(&self.model).handle(message, Instant::now());
        if let Some(reply) = outcome.reply {
            let _ = bus.send(&reply);
        }
        if let Some(request) = outcome.request {
            if let Some(h) = lock(&self.handler).as_ref() {
                h(request);
            }
        }
    }

    /// One attempt: the old connection's thread is let go, a new connection is made, and the
    /// whole state is announced on it.
    fn try_connect(self: &Arc<Self>) -> bool {
        let Some(connect) = &self.connect else {
            return false;
        };
        let old = {
            let mut link = lock(&self.link);
            if let Some(bus) = link.bus.take() {
                bus.close();
            }
            link.reader.take()
        };
        // Its bus is closed, so it has ended or ends now.
        if let Some(reader) = old {
            let _ = reader.join();
        }
        if connect()
            .and_then(|(bus, incoming)| self.attach(bus, incoming))
            .is_err()
        {
            return false;
        }
        let model = lock(&self.model);
        let bus = lock(&self.link).bus.clone();
        if let Some(bus) = bus {
            let _ = bus.send(&model.announce());
        }
        true
    }

    fn playing(&self) -> bool {
        lock(&self.model).player().status == PlaybackStatus::Playing
    }

    /// The reconnecting thread: sleeps until an attempt is asked for, then makes one, and while
    /// that fails and the player plays, one after each of the delays.
    fn reconnect_loop(self: Arc<Self>) {
        loop {
            {
                let mut link = lock(&self.link);
                while !link.wanted && !link.stopping {
                    link = self.wake.wait(link).unwrap_or_else(PoisonError::into_inner);
                }
                if link.stopping {
                    return;
                }
            }
            let mut step = 0;
            loop {
                {
                    // Whatever asked for an attempt is answered by this one.
                    let mut link = lock(&self.link);
                    if link.stopping {
                        return;
                    }
                    link.wanted = false;
                }
                if self.is_connected() || self.try_connect() {
                    break;
                }
                if !self.playing() || step >= self.delays.len() {
                    break;
                }
                let delay = self.delays[step];
                step += 1;
                // Only stopping cuts the wait short: news from the player meanwhile does not make
                // the attempts come faster.
                let link = lock(&self.link);
                let (link, _) = self
                    .wake
                    .wait_timeout_while(link, delay, |l| !l.stopping)
                    .unwrap_or_else(PoisonError::into_inner);
                if link.stopping {
                    return;
                }
            }
        }
    }
}

/// Asks for [`BUS_NAME`], or for the instance name when another copy holds it.
fn request_our_name(bus: &Bus, incoming: &mut Incoming) -> Result<String> {
    let mut name = BUS_NAME.to_string();
    let mut code = bus.request_name(incoming, &name, DO_NOT_QUEUE)?;
    if code != PRIMARY_OWNER && code != ALREADY_OWNER {
        name = format!("{BUS_NAME}.instance{}", std::process::id());
        code = bus.request_name(incoming, &name, DO_NOT_QUEUE)?;
    }
    if code != PRIMARY_OWNER && code != ALREADY_OWNER {
        return Err(Error::Remote {
            name: "RequestName".into(),
            text: format!("the bus did not give the name {name} (answer {code})"),
        });
    }
    Ok(name)
}

impl Drop for Service {
    fn drop(&mut self) {
        {
            let mut link = lock(&self.shared.link);
            link.stopping = true;
            self.shared.wake.notify_all();
        }
        // An attempt under way finishes first; after it nothing connects any more.
        if let Some(reconnector) = self.reconnector.take() {
            let _ = reconnector.join();
        }
        let reader = {
            let mut link = lock(&self.shared.link);
            if let Some(bus) = link.bus.take() {
                bus.close();
            }
            link.reader.take()
        };
        if let Some(reader) = reader {
            let _ = reader.join();
        }
    }
}
