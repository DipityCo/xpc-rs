//! Keeps named counters in memory and pushes each change to watching clients.
//!
//! It uses the callback API, so handlers run on XPC's threads and no runtime is needed.

#![deny(clippy::all)]
#![warn(clippy::pedantic)]

use std::{
    collections::HashMap,
    ffi::{CStr, CString},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, RecvTimeoutError, Sender},
    },
    time::Duration,
};

use counter::{BY, ERROR, NAME, OP, SERVICE, VALUE};
use xpc::{
    connection::{IncomingConnection, Listener, PeerConnection},
    error::ErrorKind,
    message::Dictionary,
};

const IDLE: Duration = Duration::from_secs(30);

struct Client {
    connection: PeerConnection,
    watching: bool,
}

#[derive(Default)]
struct State {
    counts: Mutex<HashMap<CString, i64>>,
    clients: Mutex<HashMap<u64, Client>>,
    next_id: AtomicU64,
}

impl State {
    fn accept(self: &Arc<Self>, incoming: IncomingConnection, activity: Sender<()>) {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let state = Arc::clone(self);

        // The handler can run as soon as the connection is active. Holding the lock until the
        // connection is stored makes the handler wait for it.
        let mut clients = self.clients.lock().unwrap();
        let connection = incoming.activate(move |_, message| {
            let _ = activity.send(());
            match message {
                Ok(request) => state.handle(id, request),
                Err(e) if matches!(e.kind(), ErrorKind::ConnectionInvalid) => {
                    println!("client {id} left");
                    state.clients.lock().unwrap().remove(&id);
                }
                Err(e) => println!("client {id}: {e}"),
            }
        });
        clients.insert(
            id,
            Client {
                connection,
                watching: false,
            },
        );
        println!("client {id} connected");
    }

    fn handle(&self, id: u64, request: &Dictionary) {
        // Every operation is a request. A one-way message has nothing to answer.
        let Some(reply) = request.create_reply() else {
            return;
        };
        match (
            request.get_string(OP).map(CStr::to_bytes),
            request.get_string(NAME),
        ) {
            (Some(b"incr"), Some(name)) => {
                let value = {
                    let mut counts = self.counts.lock().unwrap();
                    let count = counts.entry(name.to_owned()).or_default();
                    *count = count.saturating_add(request.get_int64(BY));
                    *count
                };
                reply.insert_int64(VALUE, value).send();
                self.publish(name, value);
            }
            (Some(b"get"), Some(name)) => match self.counts.lock().unwrap().get(name) {
                Some(&value) => reply.insert_int64(VALUE, value).send(),
                None => reply.insert_string(ERROR, c"no such counter").send(),
            },
            (Some(b"watch"), _) => {
                if let Some(client) = self.clients.lock().unwrap().get_mut(&id) {
                    client.watching = true;
                }
                reply.send();
            }
            _ => reply.insert_string(ERROR, c"unknown request").send(),
        }
    }

    fn publish(&self, name: &CStr, value: i64) {
        let update = Dictionary::builder()
            .insert_string(NAME, name)
            .insert_int64(VALUE, value)
            .build();
        for client in self.clients.lock().unwrap().values() {
            if client.watching {
                client.connection.send_message(&update);
            }
        }
    }
}

fn main() {
    let state = Arc::new(State::default());
    let (activity, events) = mpsc::channel();
    let _listener = Listener::listen(SERVICE, {
        let state = Arc::clone(&state);
        move |incoming| match incoming {
            Ok(incoming) => state.accept(incoming, activity.clone()),
            // Returning from `main` drops the listener, which cancels it
            Err(e) if matches!(e.kind(), ErrorKind::ConnectionInvalid) => {}
            Err(e) => println!("listener: {e}"),
        }
    });
    println!("listening on {}", SERVICE.to_string_lossy());

    // launchd starts the service again on the next message, so it exits once it has had no
    // messages and no clients for `IDLE`. The counts live in memory and start over.
    loop {
        match events.recv_timeout(IDLE) {
            Err(RecvTimeoutError::Timeout) if state.clients.lock().unwrap().is_empty() => break,
            Ok(()) | Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    println!("idle, exiting");
}
