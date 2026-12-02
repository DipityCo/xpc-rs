//! Keeps named counters in memory and pushes each change to watching clients.
//!
//! It uses the callback API, so handlers run on XPC's threads and no runtime is needed.

#![deny(clippy::all)]
#![warn(clippy::pedantic)]

use std::{
    collections::{HashMap, HashSet},
    ffi::{CStr, CString},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
        mpsc::{self, RecvTimeoutError},
    },
    time::Duration,
};

use counter::{BY, ERROR, NAME, OP, SERVICE, VALUE};
use xpc::{
    connection::{IncomingConnection, Listener, PeerConnection, Sender},
    error::ErrorKind,
    message::Dictionary,
};

const IDLE: Duration = Duration::from_secs(30);

#[derive(Default)]
struct State {
    counts: Mutex<HashMap<CString, i64>>,
    watchers: Mutex<HashSet<Sender>>,
    clients: AtomicUsize,
}

impl State {
    fn accept(self: &Arc<Self>, incoming: IncomingConnection, activity: mpsc::Sender<()>) {
        self.clients.fetch_add(1, Ordering::Relaxed);
        let state = Arc::clone(self);
        incoming
            .activate(move |connection, message| {
                let _ = activity.send(());
                match message {
                    Ok(request) => state.handle(connection, request),
                    Err(e) if e.kind() == ErrorKind::ConnectionInvalid => {
                        state.watchers.lock().unwrap().remove(&connection.sender());
                        state.clients.fetch_sub(1, Ordering::Relaxed);
                    }
                    Err(e) => println!("{e}"),
                }
            })
            .detach();
    }

    fn handle(&self, connection: &PeerConnection, request: &Dictionary) {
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
                    *count = count.saturating_add(request.get_int64(BY).unwrap_or(1));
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
                self.watchers.lock().unwrap().insert(connection.sender());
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
        // A watcher whose client leaves mid-publish fails to send, which drops it from the set
        self.watchers
            .lock()
            .unwrap()
            .retain(|watcher| watcher.send_message(&update).is_ok());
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
            Err(e) if e.kind() == ErrorKind::ConnectionInvalid => {}
            Err(e) => println!("listener: {e}"),
        }
    });
    println!("listening on {}", SERVICE.to_string_lossy());

    // launchd starts the service again on the next message, so it exits once it has had no
    // messages and no clients for `IDLE`. The counts live in memory and start over.
    loop {
        match events.recv_timeout(IDLE) {
            Err(RecvTimeoutError::Timeout) if state.clients.load(Ordering::Relaxed) == 0 => break,
            Ok(()) | Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    println!("idle, exiting");
}
