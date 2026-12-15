use std::{
    cell::{Cell, UnsafeCell},
    panic::{AssertUnwindSafe, catch_unwind},
    ptr,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};

use libxpc_sys::{dispatch_queue_t, xpc_connection_set_target_queue};

use super::{
    ClosedFlag, Connection, Event, InactiveConnection, InactiveListener, Serial, TakeOnce,
    anonymous_listener, connect_to, with_event,
};
use crate::{
    error::ErrorKind,
    message::{Array, Dictionary, Int64, ValueRef, lock_received},
    object::Object,
    rc::Retained,
    tests::{in_child, run_in_child},
};

const TIMEOUT: Duration = Duration::from_secs(5);

#[test]
#[expect(
    clippy::undocumented_unsafe_blocks,
    reason = "tests call unsafe internals on inputs they build"
)]
fn unexpected_events_are_dropped() {
    let other = Int64::new(1);
    let events = Cell::new(0);
    let count = |_: Event<'_>| events.set(events.get() + 1);
    with_event(other.as_object(), count);
    with_event(Dictionary::builder().build().as_object(), count);
    assert_eq!(events.get(), 1);

    let calls = Cell::new(0);
    let once = TakeOnce(UnsafeCell::new(Some(|reply: Result<&Dictionary, _>| {
        assert!(reply.is_ok());
        calls.set(calls.get() + 1);
    })));
    let reply = Dictionary::builder().build();
    unsafe {
        once.deliver(other.as_object());
        once.deliver(reply.as_object());
        once.deliver(reply.as_object());
    }
    assert_eq!(calls.get(), 1);

    let barrier = TakeOnce(UnsafeCell::new(Some(|| calls.set(calls.get() + 1))));
    unsafe {
        barrier.run();
        barrier.run();
    }
    assert_eq!(calls.get(), 2);
}

#[test]
fn a_received_message_can_be_sent_and_copied() {
    let listener = anonymous_listener().activate(|_, event| {
        if let Event::Peer(peer) = event {
            let _ = peer.activate(|conn, event| {
                if let Event::Message(message) = event {
                    match message.create_reply() {
                        Some(reply) => reply.insert(c"replied", true).send(),
                        None => conn.send_message(message),
                    }
                }
            });
        }
    });
    let (tx, rx) = mpsc::channel();
    let client = connect_to(&listener).activate(move |_, event| {
        if let Event::Message(message) = event {
            let _ = tx.send(message.to_owned());
        }
    });

    client.send_message(Dictionary::builder().insert(c"n", 1).build());
    let received = rx.recv_timeout(TIMEOUT).unwrap();
    assert_eq!(received.copy().get_as::<i64>(c"n"), Some(1));

    let (reply_tx, reply_rx) = mpsc::channel();
    client.send_message_with_reply(&received, move |reply| {
        let _ = reply_tx.send(reply.ok().map(|reply| reply.get_as::<bool>(c"replied")));
    });
    assert_eq!(reply_rx.recv_timeout(TIMEOUT).unwrap(), Some(Some(true)));
    client.cancel();
    listener.cancel();
}

#[test]
fn inactive_connections_drop_without_crashing() {
    drop(InactiveConnection::mach_service(
        c"com.example.xpc-rs.missing",
    ));
    drop(InactiveListener::mach_service(
        c"com.example.xpc-rs.missing",
    ));
    drop(anonymous_listener());
}

#[test]
fn events_follow_libxpcs_lifecycle() {
    let listener = anonymous_listener().activate(|_, event| {
        if let Event::Peer(peer) = event {
            let _ = peer.activate(|conn, event| {
                if let Event::Message(message) = event {
                    conn.send_message(message);
                }
            });
        }
    });

    let (tx, rx) = mpsc::channel();
    let client = connect_to(&listener).activate(move |_, event| {
        let _ = tx.send(match event {
            Event::Message(message) => Ok(message.get_as::<i64>(c"n")),
            Event::Error(error) => Err(error.kind()),
            Event::Peer(_) => Err(ErrorKind::Other),
        });
    });

    client.send_message(Dictionary::builder().insert(c"n", 7).build());
    assert_eq!(rx.recv_timeout(TIMEOUT).unwrap(), Ok(Some(7)));

    // Dropping the last `Retained` leaves the connection open, so only `cancel` ends it
    drop(client.clone());
    client.cancel();
    assert_eq!(
        rx.recv_timeout(TIMEOUT).unwrap(),
        Err(ErrorKind::ConnectionInvalid)
    );
    listener.cancel();
}

#[test]
fn a_peer_dropped_after_its_handler_returns_is_rejected() {
    let (peers_tx, peers) = mpsc::channel();
    let listener = anonymous_listener().activate(move |_, event| {
        if let Event::Peer(peer) = event {
            let _ = peers_tx.send(peer);
        }
    });
    let (tx, rx) = mpsc::channel();
    let client = connect_to(&listener).activate(move |_, event| {
        let _ = tx.send(matches!(event, Event::Error(_)));
    });
    client.send_message(Dictionary::builder().build());

    let peer = peers.recv_timeout(TIMEOUT).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    drop(peer);
    assert!(rx.recv_timeout(TIMEOUT).unwrap());
    client.cancel();
    listener.cancel();
}

#[test]
fn a_dropped_peer_is_rejected() {
    let listener = anonymous_listener().activate(|_, event| drop(event));
    let (tx, rx) = mpsc::channel();
    let client = connect_to(&listener).activate(move |_, event| {
        let _ = tx.send(matches!(event, Event::Error(_)));
    });
    client.send_message(Dictionary::builder().build());
    assert!(rx.recv_timeout(TIMEOUT).unwrap());
    client.cancel();
    listener.cancel();
}

#[cfg(debug_assertions)]
#[test]
fn a_blocking_send_rejects_a_received_message() {
    let listener = anonymous_listener().activate(|_, event| {
        if let Event::Peer(peer) = event {
            let _ = peer.activate(|conn, event| {
                if let Event::Message(message) = event {
                    conn.send_message(message);
                }
            });
        }
    });
    let (tx, rx) = mpsc::channel();
    let client = connect_to(&listener).activate(move |_, event| {
        if let Event::Message(message) = event {
            let _ = tx.send(message.to_owned());
        }
    });

    client.send_message(Dictionary::builder().build());
    let received = rx.recv_timeout(TIMEOUT).unwrap();
    let panic = catch_unwind(AssertUnwindSafe(|| {
        client.send_unreceived_with_reply_sync(&received)
    }))
    .unwrap_err();
    client.cancel();
    listener.cancel();
    assert_eq!(
        panic.downcast_ref::<&str>(),
        Some(&"a blocking send takes a copy of a received message")
    );
}

#[test]
fn a_panic_while_making_a_handler_unwinds() {
    if in_child() {
        let panic = catch_unwind(AssertUnwindSafe(|| {
            anonymous_listener()
                .0
                .activate_with(|_| -> fn(&Connection, Event<'_>) { panic!("no handler") })
        }))
        .unwrap_err();
        assert_eq!(panic.downcast_ref::<&str>(), Some(&"no handler"));
        return;
    }
    // libxpc traps if the inactive connection is released without being activated first
    assert!(run_in_child("low_level::tests::a_panic_while_making_a_handler_unwinds").success());
}

#[test]
fn a_panicking_dictionary_drops_the_reply_handler() {
    struct Panics;
    impl AsRef<Dictionary> for Panics {
        fn as_ref(&self) -> &Dictionary {
            panic!("no dictionary")
        }
    }
    struct SetOnDrop(Arc<AtomicBool>);
    impl Drop for SetOnDrop {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Relaxed);
        }
    }

    let dropped = Arc::new(AtomicBool::new(false));
    let guard = SetOnDrop(dropped.clone());
    let conn = InactiveConnection::mach_service(c"com.example.xpc-rs.missing").activate(|_, _| {});
    let panic = catch_unwind(AssertUnwindSafe(|| {
        conn.send_message_with_reply(Panics, move |_| drop(guard));
    }))
    .unwrap_err();
    conn.cancel();
    assert_eq!(panic.downcast_ref::<&str>(), Some(&"no dictionary"));
    assert!(dropped.load(Ordering::Relaxed));
}

const RACE_ROUNDS: i64 = 500;

fn race_threads() -> usize {
    thread::available_parallelism().map_or(2, |n| n.get().clamp(2, 8))
}

/// Releases its threads together. A parking barrier wakes them one at a time, which leaves too
/// little overlap for the races these tests catch. Waiters yield after a short spin, so threads
/// still on their way to the barrier get a CPU when there are fewer CPUs than threads.
struct SpinBarrier {
    waiting: AtomicUsize,
    threads: usize,
}

impl SpinBarrier {
    fn new(threads: usize) -> Self {
        Self {
            waiting: AtomicUsize::new(0),
            threads,
        }
    }

    fn wait(&self) {
        self.waiting.fetch_add(1, Ordering::AcqRel);
        let mut spins = 0_u32;
        while self.waiting.load(Ordering::Acquire) < self.threads {
            if spins < 1000 {
                spins += 1;
                std::hint::spin_loop();
            } else {
                thread::yield_now();
            }
        }
    }
}

#[test]
fn concurrent_sends_of_one_received_message_all_arrive() {
    let listener = anonymous_listener().activate(|_, event| {
        if let Event::Peer(peer) = event {
            let _ = peer.activate(|conn, event| {
                if let Event::Message(message) = event {
                    let (conn, message) = (conn.to_owned(), message.to_owned());
                    let threads = race_threads();
                    let barrier = SpinBarrier::new(threads);
                    thread::scope(|scope| {
                        for _ in 0..threads {
                            scope.spawn(|| {
                                barrier.wait();
                                conn.send_message(&message);
                            });
                        }
                    });
                }
            });
        }
    });
    let (tx, rx) = mpsc::channel();
    let client = connect_to(&listener).activate(move |_, event| {
        if let Event::Message(message) = event {
            let _ = tx.send(message.get_as::<i64>(c"n"));
        }
    });

    for n in 0..RACE_ROUNDS {
        client.send_message(Dictionary::builder().insert(c"n", n).build());
        for _ in 0..race_threads() {
            assert_eq!(rx.recv_timeout(TIMEOUT).unwrap(), Some(n));
        }
    }
    client.cancel();
    listener.cancel();
}

#[test]
fn debug_of_a_received_message_races_its_reply_safely() {
    let listener = anonymous_listener().activate(|_, event| {
        if let Event::Peer(peer) = event {
            let _ = peer.activate(|_, event| {
                if let Event::Message(message) = event {
                    let message = message.to_owned();
                    let barrier = SpinBarrier::new(2);
                    thread::scope(|scope| {
                        scope.spawn(|| {
                            barrier.wait();
                            assert!(format!("{message:?}").contains("transaction"));
                        });
                        scope.spawn(|| {
                            barrier.wait();
                            if let Some(reply) = message.create_reply() {
                                reply.insert(c"replied", true).send();
                            }
                        });
                    });
                }
            });
        }
    });
    let client = connect_to(&listener).activate(|_, _| {});

    for n in 0..RACE_ROUNDS {
        let reply = client
            .send_message_with_reply_sync(Dictionary::builder().insert(c"n", n).build())
            .unwrap();
        assert_eq!(reply.get_as::<bool>(c"replied"), Some(true));
    }
    client.cancel();
    listener.cancel();
}

#[test]
fn debug_of_a_container_locks_the_received_messages_in_it() {
    let listener = anonymous_listener().activate(|_, event| {
        if let Event::Peer(peer) = event {
            let _ = peer.activate(|_, event| {
                if let Event::Message(message) = event {
                    let message = message.to_owned();
                    // Holding the message twice checks that its lock is taken once
                    let list = Array::builder().push(&message).push(1).build();
                    let container = Dictionary::builder()
                        .insert(c"message", &message)
                        .insert(c"list", &list)
                        .build();
                    assert_eq!(lock_received(ValueRef::from(&*list)).len(), 1);
                    assert_eq!(lock_received(ValueRef::from(&*container)).len(), 1);
                    let barrier = SpinBarrier::new(2);
                    thread::scope(|scope| {
                        scope.spawn(|| {
                            barrier.wait();
                            assert!(format!("{container:?}").contains("transaction"));
                        });
                        scope.spawn(|| {
                            barrier.wait();
                            if let Some(reply) = message.create_reply() {
                                reply.insert(c"replied", true).send();
                            }
                        });
                    });
                }
            });
        }
    });
    let client = connect_to(&listener).activate(|_, _| {});

    for n in 0..RACE_ROUNDS {
        let reply = client
            .send_message_with_reply_sync(Dictionary::builder().insert(c"n", n).build())
            .unwrap();
        assert_eq!(reply.get_as::<bool>(c"replied"), Some(true));
    }
    client.cancel();
    listener.cancel();
}

const DATA_VALUES: usize = 256;

fn data_list() -> Retained<Array> {
    (0..DATA_VALUES)
        .fold(Array::builder(), |list, n| list.push(&n.to_le_bytes()[..]))
        .build()
}

/// Has several threads read and compare `list` at once, and returns whether every read saw the
/// bytes `data_list` sent.
fn data_reads_race_cleanly(list: Option<ValueRef<'_>>) -> bool {
    let Some(ValueRef::Array(list)) = list else {
        return false;
    };
    let expected = data_list();
    let threads = race_threads();
    let barrier = SpinBarrier::new(threads);
    thread::scope(|scope| {
        let readers: Vec<_> = (0..threads)
            .map(|_| {
                scope.spawn(|| {
                    barrier.wait();
                    let bytes = list.iter().enumerate().all(|(n, value)| {
                        matches!(value, ValueRef::Data(data) if data.as_slice() == n.to_le_bytes())
                    });
                    bytes && *list == *expected
                })
            })
            .collect();
        readers.into_iter().all(|reader| reader.join().unwrap())
    })
}

#[test]
fn threads_racing_to_read_received_data_see_its_bytes() {
    let listener = anonymous_listener().activate(|_, event| {
        if let Event::Peer(peer) = event {
            let _ = peer.activate(|_, event| {
                if let Event::Message(message) = event {
                    let clean = data_reads_race_cleanly(message.get(c"list"));
                    if let Some(reply) = message.create_reply() {
                        reply
                            .insert(c"clean", clean)
                            .insert(c"list", data_list())
                            .send();
                    }
                }
            });
        }
    });
    let client = connect_to(&listener).activate(|_, _| {});
    let request = || Dictionary::builder().insert(c"list", data_list()).build();

    for _ in 0..RACE_ROUNDS {
        let reply = client.send_message_with_reply_sync(request()).unwrap();
        assert_eq!(reply.get_as::<bool>(c"clean"), Some(true));
        assert!(data_reads_race_cleanly(reply.copy().get(c"list")));

        let (tx, rx) = mpsc::channel();
        client.send_message_with_reply(request(), move |reply| {
            let list = reply.ok().and_then(|reply| {
                reply
                    .iter()
                    .find_map(|(key, value)| (key == c"list").then_some(value))
            });
            let _ = tx.send(data_reads_race_cleanly(list));
        });
        assert!(rx.recv_timeout(TIMEOUT).unwrap());
    }
    client.cancel();
    listener.cancel();
}

const BYTES: &[u8] = b"bytes";

fn nested() -> Retained<Dictionary> {
    Dictionary::builder().insert(c"data", BYTES).build()
}

fn list() -> Retained<Array> {
    Array::builder().push(BYTES).build()
}

/// Lists what doesn't hold of how libxpc vends a received message's values. `Data` stays `Sync`
/// only if each lookup on the message unpacks a fresh copy of the value, and the values nested in
/// it, or in a copy of the message, stay the same object.
fn unpacking_surprises(message: &Dictionary) -> Vec<&'static str> {
    let stable = |dict: &Dictionary| {
        ptr::eq(
            dict.get_object(c"data").unwrap(),
            dict.get_object(c"data").unwrap(),
        )
    };
    let mut surprises = Vec::new();
    if !message.is_received() {
        surprises.push("message isn't received");
    }
    if stable(message) {
        surprises.push("lookups share a value");
    }
    match message.iter().find(|(key, _)| *key == c"data") {
        Some((_, ValueRef::Data(data)))
            if !ptr::addr_eq(data, message.get_object(c"data").unwrap()) => {}
        _ => surprises.push("iteration shares a value with lookups"),
    }
    match message.get(c"nested") {
        Some(ValueRef::Dictionary(nested)) if stable(nested) => {}
        _ => surprises.push("a nested dictionary's value changes"),
    }
    match message.get(c"list") {
        Some(ValueRef::Array(list))
            if ptr::eq(list.get_object(0).unwrap(), list.get_object(0).unwrap()) => {}
        _ => surprises.push("a nested array's value changes"),
    }
    if !stable(&message.copy()) {
        surprises.push("a copy's value changes");
    }
    surprises
}

#[test]
fn each_lookup_on_a_received_message_unpacks_a_fresh_value() {
    let (server_tx, server_rx) = mpsc::channel();
    let listener = anonymous_listener().activate(move |_, event| {
        if let Event::Peer(peer) = event {
            let server_tx = server_tx.clone();
            let _ = peer.activate(move |_, event| {
                if let Event::Message(message) = event {
                    let _ = server_tx.send(unpacking_surprises(message));
                    if let Some(reply) = message.create_reply() {
                        reply
                            .insert(c"data", BYTES)
                            .insert(c"nested", nested())
                            .insert(c"list", list())
                            .send();
                    }
                }
            });
        }
    });
    let client = connect_to(&listener).activate(|_, _| {});
    let request = || {
        Dictionary::builder()
            .insert(c"data", BYTES)
            .insert(c"nested", nested())
            .insert(c"list", list())
            .build()
    };

    let reply = client.send_message_with_reply_sync(request()).unwrap();
    assert_eq!(unpacking_surprises(&reply), Vec::<&str>::new());
    assert_eq!(server_rx.recv_timeout(TIMEOUT).unwrap(), Vec::<&str>::new());

    let (tx, rx) = mpsc::channel();
    client.send_message_with_reply(request(), move |reply| {
        let _ = tx.send(reply.map(unpacking_surprises));
    });
    assert_eq!(
        rx.recv_timeout(TIMEOUT).unwrap().unwrap(),
        Vec::<&str>::new()
    );
    assert_eq!(server_rx.recv_timeout(TIMEOUT).unwrap(), Vec::<&str>::new());
    client.cancel();
    listener.cancel();
}

#[test]
fn a_reply_racing_a_send_answers_once() {
    let listener = anonymous_listener().activate(|_, event| {
        if let Event::Peer(peer) = event {
            let _ = peer.activate(|conn, event| {
                if let Event::Message(message) = event {
                    let (conn, message) = (conn.to_owned(), message.to_owned());
                    let barrier = SpinBarrier::new(2);
                    thread::scope(|scope| {
                        scope.spawn(|| {
                            barrier.wait();
                            if let Some(reply) = message.create_reply() {
                                reply.insert(c"replied", true).send();
                            }
                        });
                        scope.spawn(|| {
                            barrier.wait();
                            conn.send_message(&message);
                        });
                    });
                }
            });
        }
    });
    let (forwards_tx, forwards) = mpsc::channel();
    let client = connect_to(&listener).activate(move |_, event| {
        if let Event::Message(message) = event {
            let _ = forwards_tx.send(message.get_as::<i64>(c"n"));
        }
    });

    for n in 0..RACE_ROUNDS {
        let (reply_tx, reply_rx) = mpsc::channel();
        client.send_message_with_reply(
            Dictionary::builder().insert(c"n", n).build(),
            move |reply| {
                let reply = reply.unwrap();
                let _ =
                    reply_tx.send((reply.get_as::<bool>(c"replied"), reply.get_as::<i64>(c"n")));
            },
        );
        // Whichever call takes the reply port first answers the request. The forward then arrives
        // as the reply, or as a message after the built reply.
        match reply_rx.recv_timeout(TIMEOUT).unwrap() {
            (Some(true), _) => assert_eq!(forwards.recv_timeout(TIMEOUT).unwrap(), Some(n)),
            (_, forwarded) => assert_eq!(forwarded, Some(n)),
        }
    }
    thread::sleep(Duration::from_millis(100));
    assert!(forwards.try_recv().is_err(), "a request was answered twice");
    client.cancel();
    listener.cancel();
}

#[test]
fn a_closed_flag_is_freed_with_its_last_handle() {
    let flag = ClosedFlag::new();
    // SAFETY: The pointer came from `Arc::into_raw`, and `ManuallyDrop` keeps this view from
    // giving up the flag's strong count
    let view = std::mem::ManuallyDrop::new(unsafe { Arc::from_raw(flag.0.as_ptr().cast_const()) });
    let weak = Arc::downgrade(&view);

    let copy = flag.clone();
    assert_eq!(weak.strong_count(), 2);
    copy.set();
    assert!(flag.is_set());
    drop(copy);
    assert_eq!(weak.strong_count(), 1);
    drop(flag);
    assert!(weak.upgrade().is_none());
}

#[test]
fn a_suspended_connection_holds_events_but_still_sends() {
    let listener = anonymous_listener().activate(|_, event| {
        if let Event::Peer(peer) = event {
            let _ = peer.activate(|conn, event| {
                if let Event::Message(message) = event {
                    match message.create_reply() {
                        Some(reply) => reply.send(),
                        None => conn.send_message(message),
                    }
                }
            });
        }
    });
    let (events, received) = mpsc::channel();
    let client = connect_to(&listener).activate(move |_, event| {
        if let Event::Message(_) = event {
            let _ = events.send(());
        }
    });
    client.send_message(Dictionary::builder().build());
    received.recv_timeout(TIMEOUT).unwrap();

    client.suspend();
    // The echo goes out and comes back, but its event waits for `resume`
    client.send_message(Dictionary::builder().build());
    let (reply_tx, reply_rx) = mpsc::channel();
    client.send_message_with_reply(Dictionary::builder().build(), move |reply| {
        let _ = reply_tx.send(reply.is_ok());
    });
    assert!(reply_rx.recv_timeout(TIMEOUT).unwrap());
    assert!(received.recv_timeout(Duration::from_millis(200)).is_err());

    client.resume();
    received.recv_timeout(TIMEOUT).unwrap();
}

unsafe extern "C" {
    safe fn dispatch_get_global_queue(identifier: isize, flags: usize) -> dispatch_queue_t;
}

/// Moves the connection's handler to a concurrent queue, where libxpc still runs it one event at
/// a time.
fn on_a_concurrent_queue(inactive: &InactiveConnection) {
    // SAFETY: The connection is live and inactive, and global queues are never freed
    unsafe {
        xpc_connection_set_target_queue(
            inactive.conn.as_conn_ptr(),
            dispatch_get_global_queue(0, 0),
        );
    }
}

#[test]
fn a_handler_on_a_concurrent_queue_runs_one_event_at_a_time() {
    const SENDS: i64 = 200;

    let inactive = anonymous_listener();
    on_a_concurrent_queue(&inactive.0);
    let listener = inactive.activate(|_, event| {
        if let Event::Peer(peer) = event {
            on_a_concurrent_queue(&peer);
            let mut seen = 0;
            let _ = peer.activate(move |conn, event| {
                if let Event::Message(_) = event {
                    // A read and a write with a pause between, so overlapping calls would lose a count
                    let next = seen + 1;
                    thread::sleep(Duration::from_micros(50));
                    seen = next;
                    conn.send_message(Dictionary::builder().insert(c"seen", seen).build());
                }
            });
        }
    });
    let (tx, rx) = mpsc::channel();
    let client = connect_to(&listener).activate(move |_, event| {
        if let Event::Message(message) = event {
            let _ = tx.send(message.get_as::<i64>(c"seen"));
        }
    });

    thread::scope(|scope| {
        for _ in 0..race_threads() {
            scope.spawn(|| {
                for _ in 0..SENDS {
                    client.send_message(Dictionary::builder().build());
                }
            });
        }
    });
    let total = SENDS * i64::try_from(race_threads()).unwrap();
    let last = (0..total)
        .map(|_| rx.recv_timeout(TIMEOUT).unwrap())
        .max()
        .flatten();
    assert_eq!(last, Some(total));
    client.cancel();
    listener.cancel();
}

#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "an event handler ran while another call to it was running")]
#[expect(
    clippy::undocumented_unsafe_blocks,
    reason = "the test breaks `Serial::call`'s contract on purpose"
)]
fn overlapping_handler_calls_panic_in_debug_builds() {
    type Handler = Box<dyn FnMut(&Object)>;

    let this: Rc<Cell<*const Serial<Handler>>> = Rc::new(Cell::new(std::ptr::null()));
    let inner = this.clone();
    let serial = Serial::new(
        Box::new(move |event: &Object| unsafe { (*inner.get()).call(event) }) as Handler,
    );
    this.set(&raw const serial);
    unsafe { serial.call(Int64::new(1).as_object()) };
}
