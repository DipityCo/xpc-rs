use std::{
    cell::Cell,
    ffi::CString,
    ops::ControlFlow,
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};
#[cfg(feature = "macos-12")]
use std::{ffi::CStr, io};

#[cfg(feature = "macos-14-4")]
use super::Requirement;
use super::{Listener, PeerConnection, on_incoming, on_message};
#[cfg(feature = "macos-14-4")]
use crate::message::{self, Bool};
use crate::{
    error::{Error, ErrorKind, ReplyError},
    low_level::{Event, InactiveConnection, anonymous_listener},
    message::{Data, Dictionary, Int64, ValueRef},
    rc::Retained,
    tests::{SIGABRT, in_child, run_in_child, signal_from_child},
};

const TIMEOUT: Duration = Duration::from_secs(5);

fn message() -> Retained<Dictionary> {
    Dictionary::builder()
        .insert(c"hello", Data::new(b"hi"))
        .build()
}

fn hello(dict: &Dictionary) -> Option<Vec<u8>> {
    match dict.get(c"hello")? {
        ValueRef::Data(d) => Some(d.as_slice().to_vec()),
        _ => None,
    }
}

fn echoed_hello(reply: &Dictionary) -> Option<Vec<u8>> {
    match reply.get(c"echo")? {
        ValueRef::Dictionary(echo) => hello(echo),
        _ => None,
    }
}

/// Replies to a request with the request under `echo`, and echoes any other message back as
/// is.
pub(super) fn replying_listener() -> Listener {
    Listener::start(anonymous_listener(), |peer| {
        if let Ok(peer) = peer {
            peer.activate(|conn, message| {
                let Ok(request) = message else {
                    return;
                };
                match request.create_reply() {
                    Some(reply) => {
                        let again = request.create_reply().is_some();
                        reply
                            .insert(c"echo", request)
                            .insert(c"again", again)
                            .send();
                    }
                    None => conn.send_message(request),
                }
            })
            .detach();
        }
    })
}

/// Replies to every request from another thread after `delay`, with the request under `echo`.
fn slow_replying_listener(delay: Duration) -> Listener {
    Listener::start(anonymous_listener(), move |peer| {
        if let Ok(peer) = peer {
            peer.activate(move |_, message| {
                let Ok(request) = message else {
                    return;
                };
                let request = request.to_owned();
                std::thread::spawn(move || {
                    std::thread::sleep(delay);
                    if let Some(reply) = request.create_reply() {
                        reply.insert(c"echo", &request).send();
                    }
                });
            })
            .detach();
        }
    })
}

const MISSING: &std::ffi::CStr = c"com.example.xpc-rs.missing";

#[test]
fn missing_mach_services_report_invalid() {
    let (tx, rx) = mpsc::channel();
    let sender = PeerConnection::connect(MISSING, move |_, message| {
        let _ = tx.send(message.err().map(|error| error.kind()));
    });
    sender.send_message(message());
    assert_eq!(
        rx.recv_timeout(TIMEOUT).unwrap(),
        Some(ErrorKind::ConnectionInvalid)
    );

    let (tx, rx) = mpsc::channel();
    let listener = Listener::listen(MISSING, move |peer| {
        let _ = tx.send(peer.err().map(|error| error.kind()));
    });
    assert_eq!(
        rx.recv_timeout(TIMEOUT).unwrap(),
        Some(ErrorKind::ConnectionInvalid)
    );
    assert_eq!(listener.name(), Some(MISSING));
    #[cfg(feature = "macos-12")]
    assert!(listener.invalidation_reason().is_some());
}

#[test]
fn handlers_drop_events_of_the_other_kind() {
    use std::cell::Cell;

    let dict = Dictionary::builder().build();
    let messages = Cell::new(0);
    let count_message = |_: Result<&Dictionary, _>| messages.set(messages.get() + 1);
    on_message(Event::Message(&dict), count_message);
    on_message(
        Event::Peer(InactiveConnection::mach_service(MISSING)),
        count_message,
    );
    assert_eq!(messages.get(), 1);

    let peers = Cell::new(0);
    let count_peer = |_: Result<super::IncomingConnection, _>| peers.set(peers.get() + 1);
    on_incoming(
        Event::Peer(InactiveConnection::mach_service(MISSING)),
        count_peer,
    );
    on_incoming(Event::Message(&dict), count_peer);
    assert_eq!(peers.get(), 1);
}

#[test]
fn debug_names_the_type() {
    let (tx, rx) = mpsc::channel();
    let listener = Listener::start(anonymous_listener(), move |peer| {
        if let Ok(peer) = peer {
            let _ = tx.send(format!("{peer:?}"));
        }
    });
    let client = PeerConnection::start(listener.connect(), |_, _| {});
    client.send_message(message());

    assert_eq!(
        rx.recv_timeout(TIMEOUT).unwrap(),
        "IncomingConnection { .. }"
    );
    assert!(format!("{client:?}").starts_with("PeerConnection(<connection: 0x"));
    assert!(format!("{listener:?}").starts_with("Listener(<connection: 0x"));
}

#[test]
fn request_and_reply() {
    let listener = replying_listener();
    let (tx, rx) = mpsc::channel();
    let client = PeerConnection::start(listener.connect(), move |_, message| {
        if let Ok(dict) = message {
            let _ = tx.send(dict.to_owned());
        }
    });

    let (reply_tx, reply_rx) = mpsc::channel();
    client.send_message_with_reply(message(), move |reply| {
        let _ = reply_tx.send(reply.map(Dictionary::to_owned).ok());
    });
    let reply = reply_rx.recv_timeout(TIMEOUT).unwrap().unwrap();
    assert_eq!(echoed_hello(&reply), Some(b"hi".to_vec()));
    assert_eq!(reply.get_as::<bool>(c"again"), Some(false));

    let reply = client.send_message_with_reply_sync(message()).unwrap();
    assert_eq!(echoed_hello(&reply), Some(b"hi".to_vec()));

    // A received message is copied before the blocking send
    client.send_message(message());
    let received = rx.recv_timeout(TIMEOUT).unwrap();
    let reply = client.send_message_with_reply_sync(&received).unwrap();
    assert_eq!(echoed_hello(&reply), Some(b"hi".to_vec()));

    assert!(message().create_reply().is_none());
}

#[test]
fn builders_without_a_requirement_connect() {
    let listener = Listener::anonymous_builder()
        .listen(|peer| {
            if let Ok(peer) = peer {
                peer.activate(|_, message| {
                    if let Some(reply) = message.ok().and_then(Dictionary::create_reply) {
                        reply.send();
                    }
                })
                .detach();
            }
        })
        .unwrap();
    let client = PeerConnection::endpoint_builder(&listener.endpoint())
        .connect(|_, _| {})
        .unwrap();
    client.send_message_with_reply_sync(message()).unwrap();
}

#[test]
fn an_unsent_reply_interrupts_the_request() {
    let listener = Listener::start(anonymous_listener(), |peer| {
        if let Ok(peer) = peer {
            peer.activate(|_, message| {
                if let Ok(request) = message {
                    drop(request.create_reply());
                }
            })
            .detach();
        }
    });
    let client = PeerConnection::start(listener.connect(), |_, _| {});
    let error = client.send_message_with_reply_sync(message()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::ConnectionInterrupted);
}

#[test]
fn a_received_request_can_be_forwarded_with_a_blocking_send() {
    let backend_listener = replying_listener();
    let backend = Arc::new(PeerConnection::start(backend_listener.connect(), |_, _| {}));
    let front = Listener::start(anonymous_listener(), move |peer| {
        if let Ok(peer) = peer {
            let backend = backend.clone();
            peer.activate(move |_, message| {
                let Ok(request) = message else {
                    return;
                };
                let forwarded = backend.send_message_with_reply_sync(request).unwrap();
                if let Some(reply) = request.create_reply() {
                    reply.insert(c"backend", &forwarded).send();
                }
            })
            .detach();
        }
    });
    let client = PeerConnection::start(front.connect(), |_, _| {});

    let reply = client.send_message_with_reply_sync(message()).unwrap();
    let Some(ValueRef::Dictionary(backend)) = reply.get(c"backend") else {
        panic!("expected the backend's reply under \"backend\"");
    };
    assert_eq!(echoed_hello(backend), Some(b"hi".to_vec()));
}

/// Each reply handler blocks on a request of its own. That used to wait for another reply
/// handler, so enough of them at once used up the thread pool that runs reply handlers.
#[test]
fn blocking_sends_from_reply_handlers_finish() {
    const REQUESTS: usize = 200;

    let listener = slow_replying_listener(Duration::from_millis(200));
    let client = Arc::new(PeerConnection::start(listener.connect(), |_, _| {}));
    let (tx, rx) = mpsc::channel();
    let start = Instant::now();
    for _ in 0..REQUESTS {
        let tx = tx.clone();
        let inner = client.clone();
        client.send_message_with_reply(message(), move |reply| {
            let reply = reply.unwrap();
            let _ = tx.send(inner.send_message_with_reply_sync(reply).is_ok());
        });
    }
    for _ in 0..REQUESTS {
        assert!(rx.recv_timeout(Duration::from_secs(20)).unwrap());
    }
    assert!(start.elapsed() < Duration::from_secs(20));
}

#[test]
fn replies_fail_when_the_peer_is_rejected() {
    let listener = Listener::start(anonymous_listener(), |_peer| {});
    let client = PeerConnection::start(listener.connect(), |_, _| {});

    let (tx, rx) = mpsc::channel();
    client.send_message_with_reply(message(), move |reply| {
        let _ = tx.send(reply.is_err());
    });
    assert!(rx.recv_timeout(TIMEOUT).unwrap());
    assert!(client.send_message_with_reply_sync(message()).is_err());
}

#[test]
fn an_accepted_connection_dropped_at_once_never_runs_its_handler() {
    let (events_tx, events) = mpsc::channel();
    let listener = Listener::start(anonymous_listener(), move |peer| {
        if let Ok(peer) = peer {
            let events_tx = events_tx.clone();
            let _ = peer.activate(move |_, _| {
                let _ = events_tx.send(());
            });
        }
    });
    let client = PeerConnection::start(listener.connect(), |_, _| {});
    let error = client.send_message_with_reply_sync(message()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::ConnectionInterrupted);
    assert!(events.recv_timeout(Duration::from_millis(200)).is_err());
}

#[test]
fn a_received_message_can_be_walked() {
    let (tx, rx) = mpsc::channel();
    let listener = Listener::start(anonymous_listener(), move |peer| {
        let Ok(peer) = peer else { return };
        let tx = tx.clone();
        peer.activate(move |_, message| {
            let Ok(message) = message else { return };
            let mut keys: Vec<CString> = message.iter().map(|(key, _)| key.into()).collect();
            keys.sort();
            let two = message.try_for_each(|key, value| match value {
                ValueRef::Int64(n) if n.value() == 2 => ControlFlow::Break(CString::from(key)),
                _ => ControlFlow::Continue(()),
            });
            let _ = tx.send((keys, two));
        })
        .detach();
    });

    let client = PeerConnection::start(listener.connect(), |_, _| {});
    let message = Dictionary::builder()
        .insert(c"a", 1)
        .insert(c"b", 2)
        .insert(c"c", 3)
        .build();
    client.send_message(message);
    let (keys, two) = rx.recv_timeout(TIMEOUT).unwrap();
    assert_eq!(keys, [c"a", c"b", c"c"].map(CString::from));
    assert_eq!(two, ControlFlow::Break(c"b".into()));
}

#[test]
fn a_reply_extends_from_an_iterator() {
    let listener = Listener::start(anonymous_listener(), |peer| {
        let Ok(peer) = peer else { return };
        peer.activate(|_, message| {
            let Some(mut reply) = message.ok().and_then(Dictionary::create_reply) else {
                return;
            };
            reply.extend([(c"a", Int64::new(1)), (c"b", Int64::new(2))]);
            reply.send();
        })
        .detach();
    });
    let client = PeerConnection::start(listener.connect(), |_, _| {});
    let reply = client.send_message_with_reply_sync(message()).unwrap();
    assert_eq!(
        (reply.get_as::<i64>(c"a"), reply.get_as::<i64>(c"b")),
        (Some(1), Some(2))
    );
}

#[test]
fn handlers_keep_state_without_a_lock() {
    let mut clients = 0;
    let listener = Listener::start(anonymous_listener(), move |peer| {
        let Ok(peer) = peer else { return };
        clients += 1;
        let client = clients;
        // A `Cell` isn't `Sync`, so only a handler that runs one event at a time can hold one
        let seen = Cell::new(0);
        peer.activate(move |conn, message| {
            if message.is_ok() {
                seen.set(seen.get() + 1);
                let reply = Dictionary::builder()
                    .insert(c"client", client)
                    .insert(c"seen", seen.get())
                    .build();
                conn.send_message(reply);
            }
        })
        .detach();
    });

    let (tx, rx) = mpsc::channel();
    let connect = || {
        let tx = tx.clone();
        PeerConnection::start(listener.connect(), move |_, message| {
            if let Ok(reply) = message {
                let _ = tx.send((reply.get_as::<i64>(c"client"), reply.get_as::<i64>(c"seen")));
            }
        })
    };
    let first = connect();
    first.send_message(message());
    first.send_message(message());
    assert_eq!(rx.recv_timeout(TIMEOUT).unwrap(), (Some(1), Some(1)));
    assert_eq!(rx.recv_timeout(TIMEOUT).unwrap(), (Some(1), Some(2)));
    let second = connect();
    second.send_message(message());
    assert_eq!(rx.recv_timeout(TIMEOUT).unwrap(), (Some(2), Some(1)));
}

#[test]
fn echo_then_cancel() {
    let mut peers = Vec::new();
    let listener = Listener::start(anonymous_listener(), move |peer| {
        if let Ok(peer) = peer {
            let sender = peer.activate(|conn, message| {
                if let Ok(dict) = message {
                    conn.send_message(dict);
                }
            });
            peers.push(sender);
        }
    });

    let (tx, rx) = mpsc::channel();
    let client = PeerConnection::start(listener.connect(), move |_, message| {
        let event = message
            .map(hello)
            .map_err(|e| e.kind() == ErrorKind::ConnectionInvalid);
        let _ = tx.send(event);
    });

    client.send_message(message());
    assert_eq!(rx.recv_timeout(TIMEOUT).unwrap(), Ok(Some(b"hi".to_vec())));

    drop(client);
    assert_eq!(rx.recv_timeout(TIMEOUT).unwrap(), Err(true));
}

#[test]
fn detached_peer_lives_until_its_client_closes() {
    struct OnDrop(mpsc::Sender<&'static str>);

    impl Drop for OnDrop {
        fn drop(&mut self) {
            let _ = self.0.send("handler dropped");
        }
    }

    let (events_tx, events) = mpsc::channel();
    let listener = Listener::start(anonymous_listener(), move |peer| {
        if let Ok(peer) = peer {
            let guard = OnDrop(events_tx.clone());
            let events_tx = events_tx.clone();
            peer.activate(move |conn, message| {
                let _ = &guard;
                match message {
                    Ok(dict) => conn.send_message(dict),
                    Err(_) => {
                        let _ = events_tx.send("closed");
                    }
                }
            })
            .detach();
        }
    });

    let (tx, rx) = mpsc::channel();
    let client = PeerConnection::start(listener.connect(), move |_, message| {
        let _ = tx.send(message.ok().and_then(hello));
    });

    client.send_message(message());
    assert_eq!(rx.recv_timeout(TIMEOUT).unwrap(), Some(b"hi".to_vec()));

    drop(client);
    assert_eq!(events.recv_timeout(TIMEOUT).unwrap(), "closed");
    assert_eq!(events.recv_timeout(TIMEOUT).unwrap(), "handler dropped");
}

#[test]
fn handler_can_cancel_its_connection() {
    let listener = Listener::start(anonymous_listener(), |peer| {
        if let Ok(peer) = peer {
            peer.activate(|conn, message| {
                if let Ok(dict) = message {
                    conn.send_message(dict);
                }
            })
            .detach();
        }
    });

    let (tx, rx) = mpsc::channel();
    let client = PeerConnection::start(listener.connect(), move |conn, message| {
        if message.is_ok() {
            conn.cancel();
        }
        let _ = tx.send(message.is_ok());
    });

    client.send_message(message());
    assert!(rx.recv_timeout(TIMEOUT).unwrap());
    assert!(!rx.recv_timeout(TIMEOUT).unwrap());

    drop(client);
    assert!(rx.recv_timeout(Duration::from_millis(200)).is_err());
}

#[test]
fn panic_in_handler_aborts() {
    if !in_child() {
        let signal = signal_from_child("connection::tests::panic_in_handler_aborts");
        assert_eq!(signal, Some(SIGABRT));
        return;
    }

    let listener = Listener::start(anonymous_listener(), |peer| {
        if let Ok(peer) = peer {
            peer.activate(|_, message| {
                assert!(message.is_err(), "handler panic");
            })
            .detach();
        }
    });
    let client = PeerConnection::start(listener.connect(), |_, _| {});
    client.send_message(message());
    std::thread::sleep(TIMEOUT);
}

#[test]
fn panic_in_reply_handler_aborts() {
    if !in_child() {
        let signal = signal_from_child("connection::tests::panic_in_reply_handler_aborts");
        assert_eq!(signal, Some(SIGABRT));
        return;
    }

    let listener = replying_listener();
    let client = PeerConnection::start(listener.connect(), |_, _| {});
    client.send_message_with_reply(message(), |reply| {
        assert!(reply.is_err(), "reply handler panic");
    });
    std::thread::sleep(TIMEOUT);
}

#[test]
fn panic_in_barrier_aborts() {
    if !in_child() {
        let signal = signal_from_child("connection::tests::panic_in_barrier_aborts");
        assert_eq!(signal, Some(SIGABRT));
        return;
    }

    let listener = replying_listener();
    let client = PeerConnection::start(listener.connect(), |_, _| {});
    client.send_barrier(|| panic!("barrier panic"));
    std::thread::sleep(TIMEOUT);
}

#[test]
fn panic_while_dropping_handler_aborts() {
    struct PanicOnDrop;

    impl Drop for PanicOnDrop {
        fn drop(&mut self) {
            panic!("drop panic");
        }
    }

    if !in_child() {
        let signal = signal_from_child("connection::tests::panic_while_dropping_handler_aborts");
        assert_eq!(signal, Some(SIGABRT));
        return;
    }

    let listener = Listener::start(anonymous_listener(), |_| {});
    let state = PanicOnDrop;
    let client = PeerConnection::start(listener.connect(), move |_, _| {
        let _ = &state;
    });
    drop(client);
    std::thread::sleep(TIMEOUT);
}

#[test]
fn every_value_type_survives_a_round_trip() {
    use std::{fs::File, os::fd::AsFd};

    use crate::message::{Array, Bool, Date, Double, Fd, Int64, Null, String, Uint64, Uuid};

    let listener = Listener::start(anonymous_listener(), |peer| {
        if let Ok(peer) = peer {
            peer.activate(|conn, message| {
                if let Ok(dict) = message {
                    conn.send_message(dict);
                }
            })
            .detach();
        }
    });
    let (tx, rx) = mpsc::channel();
    let client = PeerConnection::start(listener.connect(), move |_, message| {
        if let Ok(dict) = message {
            let _ = tx.send(dict.to_owned());
        }
    });

    let file = File::open("/dev/null").unwrap();
    let sent = Dictionary::builder()
        .insert(c"array", Array::builder().push(Int64::new(1)).build())
        .insert(c"bool", Bool::new(true))
        .insert(c"data", Data::new(b"d"))
        .insert(c"date", Date::from_unix_nanos(-5))
        .insert(c"double", Double::new(2.5))
        .insert(c"fd", Fd::new(file.as_fd()).unwrap())
        .insert(c"int64", Int64::new(-3))
        .insert(c"null", Null::new())
        .insert(c"string", String::new(c"s"))
        .insert(c"uint64", Uint64::new(u64::MAX))
        .insert(c"uuid", Uuid::new([9; 16]))
        .build();
    client.send_message(&sent);
    let got = rx.recv_timeout(TIMEOUT).unwrap();

    assert_eq!(got.len(), 11);
    assert!(matches!(got.get(c"array"), Some(ValueRef::Array(a))
        if matches!(a.get(0), Some(ValueRef::Int64(i)) if i.value() == 1)));
    assert!(matches!(got.get(c"bool"), Some(ValueRef::Bool(b)) if b.value()));
    assert!(matches!(got.get(c"data"), Some(ValueRef::Data(d)) if d.as_slice() == b"d"));
    assert!(matches!(got.get(c"date"), Some(ValueRef::Date(d)) if d.unix_nanos() == -5));
    assert!(matches!(got.get(c"double"), Some(ValueRef::Double(d))
        if d.value().to_bits() == 2.5_f64.to_bits()));
    assert!(matches!(got.get(c"fd"), Some(ValueRef::Fd(f)) if f.dup().is_ok()));
    assert!(matches!(got.get(c"int64"), Some(ValueRef::Int64(i)) if i.value() == -3));
    assert!(matches!(got.get(c"null"), Some(ValueRef::Null(_))));
    assert!(matches!(got.get(c"string"), Some(ValueRef::String(s)) if s.to_str() == Ok("s")));
    assert!(matches!(got.get(c"uint64"), Some(ValueRef::Uint64(u)) if u.value() == u64::MAX));
    assert!(matches!(got.get(c"uuid"), Some(ValueRef::Uuid(u)) if u.as_bytes() == &[9; 16]));
}

#[test]
fn dropped_peer_is_rejected() {
    let listener = Listener::start(anonymous_listener(), |_peer| {});

    let (tx, rx) = mpsc::channel();
    let client = PeerConnection::start(listener.connect(), move |_, message| {
        let _ = tx.send(message.is_err());
    });

    client.send_message(message());
    assert!(rx.recv_timeout(TIMEOUT).unwrap());
}

#[test]
fn a_sender_kept_by_a_handler_sends_after_the_handler_returns() {
    let (senders, kept) = mpsc::channel();
    let (seen_tx, seen) = mpsc::channel();
    let listener = Listener::start(anonymous_listener(), move |peer| {
        if let Ok(peer) = peer {
            let senders = senders.clone();
            let seen_tx = seen_tx.clone();
            peer.activate(move |conn, message| {
                if message.is_ok() {
                    let _ = senders.send(conn.sender());
                    let _ = seen_tx.send(());
                }
            })
            .detach();
        }
    });
    let (tx, rx) = mpsc::channel();
    let client = PeerConnection::start(listener.connect(), move |_, message| {
        if let Ok(dict) = message {
            let _ = tx.send(hello(dict));
        }
    });

    client.send_message(message());
    client.send_message(message());
    let sender = kept.recv_timeout(TIMEOUT).unwrap();

    // A connection runs one handler call at a time, so once the second call starts, the first,
    // which took `sender`, has returned
    seen.recv_timeout(TIMEOUT).unwrap();
    seen.recv_timeout(TIMEOUT).unwrap();
    sender.send_message(message()).unwrap();
    assert_eq!(rx.recv_timeout(TIMEOUT).unwrap(), Some(b"hi".to_vec()));

    // Dropping every sender leaves the connection open
    drop((sender, kept));
    client.send_message(message());
    seen.recv_timeout(TIMEOUT).unwrap();
}

#[test]
fn a_sender_sends_requests_and_waits_for_replies() {
    let listener = replying_listener();
    let client = PeerConnection::start(listener.connect(), |_, _| {});
    let sender = client.sender();

    let (tx, rx) = mpsc::channel();
    sender.send_message_with_reply(message(), move |reply| {
        let _ = tx.send(reply.ok().and_then(echoed_hello));
    });
    assert_eq!(rx.recv_timeout(TIMEOUT).unwrap(), Some(b"hi".to_vec()));

    let reply = sender.send_message_with_reply_sync(message()).unwrap();
    assert_eq!(echoed_hello(&reply), Some(b"hi".to_vec()));
}

#[test]
fn senders_are_equal_when_they_send_on_one_connection() {
    use std::collections::HashSet;

    let listener = replying_listener();
    let first = PeerConnection::start(listener.connect(), |_, _| {});
    let second = PeerConnection::start(listener.connect(), |_, _| {});

    assert_eq!(first.sender(), first.sender());
    assert_ne!(first.sender(), second.sender());
    let senders: HashSet<_> = [first.sender(), first.sender(), second.sender()].into();
    assert_eq!(senders.len(), 2);
    assert!(format!("{:?}", first.sender()).starts_with("Sender("));
}

#[test]
fn a_sender_fails_once_its_owner_closes_the_connection() {
    let listener = replying_listener();

    let client = PeerConnection::start(listener.connect(), |_, _| {});
    let sender = client.sender();
    sender.send_message(message()).unwrap();
    drop(client);
    let error = sender.send_message(message()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::ConnectionInvalid);
    // The reply variants skip the closed check, and libxpc answers them with the error
    let (tx, rx) = mpsc::channel();
    sender.send_message_with_reply(message(), move |reply| {
        let _ = tx.send(reply.map(|_| ()).map_err(|e| e.kind()));
    });
    assert_eq!(
        rx.recv_timeout(TIMEOUT).unwrap(),
        Err(ErrorKind::ConnectionInvalid)
    );
    let error = sender.send_message_with_reply_sync(message()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::ConnectionInvalid);

    let client = PeerConnection::start(listener.connect(), |_, _| {});
    let sender = client.sender();
    client.cancel();
    let error = sender.send_message(message()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::ConnectionInvalid);

    // A detached connection stays open, so its senders keep working
    let (tx, rx) = mpsc::channel();
    let client = PeerConnection::start(listener.connect(), move |_, message| {
        if let Ok(dict) = message {
            let _ = tx.send(hello(dict));
        }
    });
    let sender = client.sender();
    client.detach();
    sender.send_message(message()).unwrap();
    assert_eq!(rx.recv_timeout(TIMEOUT).unwrap(), Some(b"hi".to_vec()));
}

#[test]
fn a_sender_fails_once_the_peer_leaves() {
    let (senders, kept) = mpsc::channel();
    let (left_tx, left) = mpsc::channel();
    let listener = Listener::start(anonymous_listener(), move |peer| {
        if let Ok(peer) = peer {
            let senders = senders.clone();
            let left_tx = left_tx.clone();
            peer.activate(move |conn, message| match message {
                Ok(_) => _ = senders.send(conn.sender()),
                Err(e) if e.kind() == ErrorKind::ConnectionInvalid => {
                    _ = left_tx.send(conn.sender());
                }
                Err(_) => {}
            })
            .detach();
        }
    });

    let client = PeerConnection::start(listener.connect(), |_, _| {});
    client.send_message(message());
    let sender = kept.recv_timeout(TIMEOUT).unwrap();
    sender.send_message(message()).unwrap();
    let mut senders = std::collections::HashSet::from([sender.clone()]);
    drop(client);

    // A sender taken after the connection closes still finds the one stored while it was open
    let after = left.recv_timeout(TIMEOUT).unwrap();
    assert!(senders.remove(&after));
    let error = sender.send_message(message()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::ConnectionInvalid);
}

#[cfg(feature = "macos-12")]
const APPLE_ONLY: &CStr = c"anchor apple";

#[cfg(feature = "macos-12")]
/// Returns a code-signing requirement that this test binary meets, or `None` when the binary is
/// unsigned, since unsigned code fails every requirement, even `always`. ld64 signs arm64 output
/// ad hoc with the file name as the identifier, but leaves `x86_64` output unsigned.
fn own_requirement() -> Option<CString> {
    own_identifier()
        .map(|name| CString::new(format!("identifier \"{}\"", name.to_str().unwrap())).unwrap())
}

#[cfg(feature = "macos-12")]
/// Returns the signing identifier of this test binary, or `None` when it isn't signed.
pub(super) fn own_identifier() -> Option<CString> {
    let output = std::process::Command::new("codesign")
        .arg("-dv")
        .arg(std::env::current_exe().unwrap())
        .output()
        .unwrap();
    output.status.success().then(|| {
        let identifier = String::from_utf8(output.stderr)
            .unwrap()
            .lines()
            .find_map(|line| line.strip_prefix("Identifier=").map(str::to_owned))
            .expect("codesign prints the identifier of a signed binary");
        CString::new(identifier).unwrap()
    })
}

/// Sends a request to `listener` on a connection that requires `requirement`, and returns the
/// reply's error kind, or `None` when the reply arrives. A requirement libxpc rejects returns the
/// builder's error kind.
#[cfg(feature = "macos-14-4")]
pub(super) fn reply_error(
    listener: &Listener,
    requirement: Requirement<'_>,
) -> Result<Option<ErrorKind>, io::ErrorKind> {
    let client = PeerConnection::endpoint_builder(&listener.endpoint())
        .peer_requirement(requirement)
        .connect(|_, _| {})
        .map_err(|error| error.kind())?;
    let reply = client.send_message_with_reply_sync(message());
    Ok(reply.err().map(|error| error.kind()))
}

fn id(flag: &str) -> u32 {
    let out = std::process::Command::new("id").arg(flag).output().unwrap();
    String::from_utf8(out.stdout)
        .unwrap()
        .trim()
        .parse()
        .unwrap()
}

fn reply(message: Result<&Dictionary, Error>) {
    if let Some(reply) = message.ok().and_then(Dictionary::create_reply) {
        reply.send();
    }
}

type Kinds = mpsc::Receiver<Option<ErrorKind>>;
fn error_kinds() -> (
    impl Fn(&PeerConnection, Result<&Dictionary, Error>) + Send + Sync + 'static,
    Kinds,
) {
    let (tx, rx) = mpsc::channel();
    let handler = move |_: &PeerConnection, message: Result<&Dictionary, Error>| {
        let _ = tx.send(message.err().map(|error| error.kind()));
    };
    (handler, rx)
}

#[test]
fn builders_reach_missing_mach_services() {
    let (handler, rx) = error_kinds();
    let client = PeerConnection::builder(MISSING).connect(handler).unwrap();
    client.send_message(message());
    assert_eq!(
        rx.recv_timeout(TIMEOUT).unwrap(),
        Some(ErrorKind::ConnectionInvalid)
    );

    let (handler, rx) = error_kinds();
    let builder = PeerConnection::builder(MISSING).privileged();
    #[cfg(feature = "macos-12")]
    let builder = builder.peer_requirement(APPLE_ONLY);
    let client = builder.connect(handler).unwrap();
    client.send_message(message());
    assert_eq!(
        rx.recv_timeout(TIMEOUT).unwrap(),
        Some(ErrorKind::ConnectionInvalid)
    );

    let (tx, rx) = mpsc::channel();
    let _listener = Listener::builder(MISSING)
        .listen(move |peer| {
            let _ = tx.send(peer.err().map(|error| error.kind()));
        })
        .unwrap();
    assert_eq!(
        rx.recv_timeout(TIMEOUT).unwrap(),
        Some(ErrorKind::ConnectionInvalid)
    );

    let (tx, rx) = mpsc::channel();
    let builder = Listener::builder(MISSING);
    #[cfg(feature = "macos-12")]
    let builder = builder.peer_requirement(APPLE_ONLY);
    let _listener = builder
        .listen(move |peer| {
            let _ = tx.send(peer.err().map(|error| error.kind()));
        })
        .unwrap();
    assert_eq!(
        rx.recv_timeout(TIMEOUT).unwrap(),
        Some(ErrorKind::ConnectionInvalid)
    );
}

#[cfg(feature = "macos-12")]
#[test]
fn builders_reject_an_invalid_requirement() {
    // One handler type for both outcomes, since coverage scores each instantiation separately
    let listen = |requirement: &CStr| {
        Listener::builder(MISSING)
            .peer_requirement(requirement)
            .listen(|_| {})
    };
    let listen_anonymously = |requirement: &CStr| {
        Listener::anonymous_builder()
            .peer_requirement(requirement)
            .listen(|_| {})
    };
    let listener = Listener::anonymous(|_| {});
    let endpoint = listener.endpoint();
    let connect_endpoint = |requirement: &CStr| {
        PeerConnection::endpoint_builder(&endpoint)
            .peer_requirement(requirement)
            .connect(|_, _| {})
    };
    for requirement in [c"not a requirement ((", c""] {
        let error = PeerConnection::builder(MISSING)
            .peer_requirement(requirement)
            .connect(|_, _| {})
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);

        for error in [
            listen(requirement).unwrap_err(),
            listen_anonymously(requirement).unwrap_err(),
            connect_endpoint(requirement).unwrap_err(),
        ] {
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        }
    }
    assert!(listen(APPLE_ONLY).is_ok());
    assert!(listen_anonymously(APPLE_ONLY).is_ok());
    assert!(connect_endpoint(APPLE_ONLY).is_ok());
}

#[cfg(feature = "macos-12")]
#[test]
fn a_second_requirement_replaces_the_first() {
    let invalid = c"not a requirement ((";
    assert!(
        PeerConnection::builder(MISSING)
            .peer_requirement(invalid)
            .peer_requirement(APPLE_ONLY)
            .connect(|_, _| {})
            .is_ok()
    );
    assert!(
        Listener::builder(MISSING)
            .peer_requirement(invalid)
            .peer_requirement(APPLE_ONLY)
            .listen(|_| {})
            .is_ok()
    );
}

#[cfg(feature = "macos-12")]
#[test]
fn a_service_that_fails_the_requirement_is_refused() {
    let listener = replying_listener();
    let (handler, rx) = error_kinds();
    let client = PeerConnection::endpoint_builder(&listener.endpoint())
        .peer_requirement(APPLE_ONLY)
        .connect(handler)
        .unwrap();

    let error = client.send_message_with_reply_sync(message()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::PeerCodeSigningRequirement);
    assert!(rx.try_recv().is_err());

    // `replying_listener` echoes a plain message back, so the handler gets the error instead
    client.send_message(message());
    assert_eq!(
        rx.recv_timeout(TIMEOUT).unwrap(),
        Some(ErrorKind::PeerCodeSigningRequirement)
    );
}

#[cfg(feature = "macos-12")]
#[test]
fn a_service_that_meets_the_requirement_replies() {
    let Some(requirement) = own_requirement() else {
        return;
    };
    let listener = replying_listener();
    let client = PeerConnection::endpoint_builder(&listener.endpoint())
        .peer_requirement(&requirement)
        .connect(|_, _| {})
        .unwrap();
    let reply = client.send_message_with_reply_sync(message()).unwrap();
    assert_eq!(echoed_hello(&reply), Some(b"hi".to_vec()));
}

#[cfg(feature = "macos-14-4")]
#[test]
fn each_requirement_kind_refuses_a_service_without_it() {
    // An arm64 test binary is signed ad hoc, with no team, entitlements or Apple signature. An
    // x86_64 one is unsigned, and libxpc rejects every kind but code signing there, including this
    // lightweight requirement, which names a signing fact.
    let refused = if own_identifier().is_some() {
        Ok(Some(ErrorKind::PeerCodeSigningRequirement))
    } else {
        Err(io::ErrorKind::InvalidInput)
    };
    let listener = replying_listener();
    let lwcr = Dictionary::builder()
        .insert(c"team-identifier", c"8XCUU22SN2")
        .build();
    let (admin, role, level) = (
        Bool::new(true),
        message::String::new(c"admin"),
        Int64::new(2),
    );
    for requirement in [
        Requirement::team_identity(None),
        Requirement::team_identity(Some(c"com.example.helper")),
        Requirement::platform_identity(None),
        Requirement::platform_identity(Some(c"com.apple.example")),
        Requirement::entitlement(c"com.example.missing"),
        Requirement::entitlement_value(c"com.example.admin", &*admin),
        Requirement::entitlement_value(c"com.example.role", &*role),
        Requirement::entitlement_value(c"com.example.level", &level),
        Requirement::lightweight_code(&lwcr),
    ] {
        assert_eq!(
            reply_error(&listener, requirement),
            refused,
            "{requirement:?}"
        );
    }
}

#[cfg(feature = "macos-14-4")]
#[test]
fn a_service_that_meets_a_lightweight_requirement_replies() {
    let Some(identifier) = own_identifier() else {
        return;
    };
    let lwcr = Dictionary::builder()
        .insert(c"signing-identifier", &identifier)
        .build();
    let requirement = Requirement::lightweight_code(&lwcr);
    assert_eq!(reply_error(&replying_listener(), requirement), Ok(None));
}

#[cfg(feature = "macos-14-4")]
#[test]
fn an_invalid_lightweight_requirement_is_rejected() {
    let listener = replying_listener();
    let endpoint = listener.endpoint();
    for lwcr in [
        Dictionary::builder().build(),
        Dictionary::builder().insert(c"no-such-fact", 1).build(),
    ] {
        let error = PeerConnection::endpoint_builder(&endpoint)
            .peer_requirement(Requirement::lightweight_code(&lwcr))
            .connect(|_, _| {})
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    }
}

#[cfg(feature = "macos-14-4")]
#[test]
fn a_listener_never_sees_a_client_without_the_entitlement() {
    let (tx, rx) = mpsc::channel();
    let listener = Listener::anonymous_builder()
        .peer_requirement(Requirement::entitlement(c"com.example.missing"))
        .listen(move |peer| {
            let _ = tx.send(peer.is_ok());
        });
    let Some(_) = own_identifier() else {
        assert_eq!(listener.unwrap_err().kind(), io::ErrorKind::InvalidInput);
        return;
    };
    let listener = listener.unwrap();
    let client = PeerConnection::connect_endpoint(&listener.endpoint(), |_, _| {});

    let error = client.send_message_with_reply_sync(message()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::ConnectionInterrupted);
    assert!(rx.recv_timeout(Duration::from_millis(200)).is_err());
}

#[cfg(feature = "macos-12")]
#[test]
fn a_listener_never_sees_a_client_that_fails_the_requirement() {
    let (tx, rx) = mpsc::channel();
    let listener = Listener::anonymous_builder()
        .peer_requirement(APPLE_ONLY)
        .listen(move |peer| {
            let _ = tx.send(peer.is_ok());
        })
        .unwrap();
    let client = PeerConnection::start(listener.connect(), |_, _| {});

    let error = client.send_message_with_reply_sync(message()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::ConnectionInterrupted);
    assert!(rx.recv_timeout(Duration::from_millis(200)).is_err());
}

#[cfg(feature = "macos-12")]
#[test]
fn a_listener_accepts_a_client_that_meets_the_requirement() {
    let Some(requirement) = own_requirement() else {
        return;
    };
    let listener = Listener::anonymous_builder()
        .peer_requirement(&requirement)
        .listen(|peer| {
            if let Ok(peer) = peer {
                peer.activate(|_, message| reply(message)).detach();
            }
        })
        .unwrap();
    let client = PeerConnection::start(listener.connect(), |_, _| {});
    assert!(client.send_message_with_reply_sync(message()).is_ok());
}

#[test]
fn peers_report_the_process_on_the_other_side() {
    let (tx, rx) = mpsc::channel();
    let listener = Listener::start(anonymous_listener(), move |peer| {
        if let Ok(peer) = peer {
            let tx = tx.clone();
            peer.activate(move |conn, message| {
                let _ = tx.send((conn.pid(), conn.euid(), conn.egid(), conn.asid()));
                reply(message);
            })
            .detach();
        }
    });
    let client = PeerConnection::start(listener.connect(), |_, _| {});

    // A connecting client learns its peer from the first message the peer sends
    assert_eq!(
        (client.pid(), client.euid(), client.egid(), client.asid()),
        (None, None, None, None)
    );
    client.send_message_with_reply_sync(message()).unwrap();

    let pid = i32::try_from(std::process::id()).unwrap();
    let (user, group) = (id("-u"), id("-g"));
    let (peer_pid, peer_user, peer_group, asid) = rx.recv_timeout(TIMEOUT).unwrap();
    assert_eq!(
        (peer_pid, peer_user, peer_group),
        (Some(pid), Some(user), Some(group))
    );
    assert!(asid.is_some());
    assert_eq!(
        (client.pid(), client.euid(), client.egid(), client.asid()),
        (Some(pid), Some(user), Some(group), asid)
    );
}

#[test]
fn an_incoming_client_is_known_before_it_activates() {
    let (tx, rx) = mpsc::channel();
    let listener = Listener::start(anonymous_listener(), move |peer| {
        if let Ok(peer) = peer {
            let _ = tx.send((peer.pid(), peer.euid(), peer.egid(), peer.asid()));
            peer.activate(|_, message| reply(message)).detach();
        }
    });
    let client = PeerConnection::start(listener.connect(), |_, _| {});
    client.send_message_with_reply_sync(message()).unwrap();

    let pid = i32::try_from(std::process::id()).unwrap();
    let (peer_pid, peer_user, peer_group, asid) = rx.recv_timeout(TIMEOUT).unwrap();
    assert_eq!(
        (peer_pid, peer_user, peer_group),
        (Some(pid), Some(id("-u")), Some(id("-g")))
    );
    assert!(asid.is_some());
}

#[cfg(feature = "macos-12")]
#[test]
fn a_client_refused_by_its_listener_never_learns_its_peer() {
    let listener = Listener::anonymous_builder()
        .peer_requirement(APPLE_ONLY)
        .listen(|_| {})
        .unwrap();
    let client = PeerConnection::start(listener.connect(), |_, _| {});
    assert!(client.send_message_with_reply_sync(message()).is_err());

    // libxpc reports euid `u32::MAX` here, but the PID stays 0
    assert_eq!(
        (client.pid(), client.euid(), client.egid(), client.asid()),
        (None, None, None, None)
    );
}

#[test]
fn an_endpoint_in_a_reply_connects_to_its_listener() {
    let private = replying_listener();
    let endpoint = private.endpoint();
    let service = Listener::anonymous(move |peer| {
        let Ok(peer) = peer else { return };
        let endpoint = endpoint.clone();
        peer.activate(move |_, message| {
            if let Some(reply) = message.ok().and_then(Dictionary::create_reply) {
                reply.insert(c"private", &endpoint).send();
            }
        })
        .detach();
    });

    let client = PeerConnection::connect_endpoint(&service.endpoint(), |_, _| {});
    let reply = client.send_message_with_reply_sync(message()).unwrap();
    let Some(ValueRef::Endpoint(private_endpoint)) = reply.get(c"private") else {
        panic!("expected an endpoint under \"private\"");
    };

    let private_client = PeerConnection::connect_endpoint(private_endpoint, |_, _| {});
    let echo = private_client
        .send_message_with_reply_sync(message())
        .unwrap();
    assert_eq!(echoed_hello(&echo), Some(b"hi".to_vec()));
}

#[test]
fn dropping_an_anonymous_listener_ends_its_connections() {
    let listener = replying_listener();
    let endpoint = listener.endpoint();
    let (tx, rx) = mpsc::channel();
    let client = PeerConnection::connect_endpoint(&endpoint, move |_, message| {
        let _ = tx.send(message.err().map(|error| error.kind()));
    });
    assert!(client.send_message_with_reply_sync(message()).is_ok());

    let sender = client.sender();
    drop(listener);
    assert_eq!(
        rx.recv_timeout(TIMEOUT).unwrap(),
        Some(ErrorKind::ConnectionInterrupted)
    );
    assert!(sender.send_message(message()).is_ok());

    // A request finds the listener gone and closes the connection
    let error = client.send_message_with_reply_sync(message()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::ConnectionInvalid);
    assert_eq!(
        rx.recv_timeout(TIMEOUT).unwrap(),
        Some(ErrorKind::ConnectionInvalid)
    );
    assert!(sender.send_message(message()).is_err());

    let later = PeerConnection::connect_endpoint(&endpoint, |_, _| {});
    let error = later.send_message_with_reply_sync(message()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::ConnectionInvalid);
}

#[test]
fn dropping_an_anonymous_listener_invalidates_its_accepted_connections() {
    let (tx, rx) = mpsc::channel();
    let listener = Listener::anonymous(move |peer| {
        if let Ok(peer) = peer {
            let tx = tx.clone();
            peer.activate(move |_, message| {
                let _ = tx.send(message.err().map(|error| error.kind()));
            })
            .detach();
        }
    });
    let client = PeerConnection::connect_endpoint(&listener.endpoint(), |_, _| {});
    client.send_message(message());
    assert_eq!(rx.recv_timeout(TIMEOUT).unwrap(), None);

    drop(listener);
    assert_eq!(
        rx.recv_timeout(TIMEOUT).unwrap(),
        Some(ErrorKind::ConnectionInvalid)
    );
    assert!(rx.recv_timeout(Duration::from_millis(200)).is_err());
}

#[test]
fn a_mach_service_listener_makes_an_endpoint_without_checking_in() {
    if !in_child() {
        let status = run_in_child(
            "connection::tests::a_mach_service_listener_makes_an_endpoint_without_checking_in",
        );
        assert!(status.success(), "{status:?}");
        return;
    }

    let listener = Listener::listen(MISSING, |_| {});
    let client = PeerConnection::connect_endpoint(&listener.endpoint(), |_, _| {});
    let _ = client.send_message_with_reply_sync(message());
}

#[test]
fn barriers_run_after_earlier_messages() {
    let listener = replying_listener();
    let client = PeerConnection::start(listener.connect(), |_, _| {});
    client.send_message(message());

    let (tx, rx) = mpsc::channel();
    let first = tx.clone();
    client.send_barrier(move || _ = first.send("connection"));
    client.sender().send_barrier(move || _ = tx.send("sender"));

    assert_eq!(rx.recv_timeout(TIMEOUT).unwrap(), "connection");
    assert_eq!(rx.recv_timeout(TIMEOUT).unwrap(), "sender");
}

#[test]
fn barriers_wait_for_the_handler_that_sent_them() {
    use std::sync::atomic::{AtomicBool, Ordering};

    // libxpc runs a barrier on the connection's queue, after the handler call that sent it
    let listener = replying_listener();
    let (tx, rx) = mpsc::channel();
    let client = PeerConnection::start(listener.connect(), move |conn, message| {
        if message.is_ok() {
            let returned = Arc::new(AtomicBool::new(false));
            let seen = Arc::clone(&returned);
            let tx = tx.clone();
            conn.send_barrier(move || _ = tx.send(seen.load(Ordering::SeqCst)));
            std::thread::sleep(Duration::from_millis(100));
            returned.store(true, Ordering::SeqCst);
        }
    });
    client.send_message(message());
    assert!(rx.recv_timeout(TIMEOUT).unwrap());
}

#[test]
fn barriers_drop_their_captures_once() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct CountDrops(Arc<AtomicUsize>);

    impl Drop for CountDrops {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    fn wait_for(drops: &AtomicUsize, count: usize) {
        let deadline = Instant::now() + TIMEOUT;
        while drops.load(Ordering::SeqCst) < count && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(drops.load(Ordering::SeqCst), count);
    }

    let listener = replying_listener();
    let client = PeerConnection::start(listener.connect(), |_, _| {});
    let drops = Arc::new(AtomicUsize::new(0));
    let (tx, rx) = mpsc::channel();

    let guard = CountDrops(Arc::clone(&drops));
    let ran = tx.clone();
    client.send_barrier(move || {
        let _ = &guard;
        let _ = ran.send(());
    });
    rx.recv_timeout(TIMEOUT).unwrap();
    wait_for(&drops, 1);

    client.cancel();
    let guard = CountDrops(Arc::clone(&drops));
    client.sender().send_barrier(move || {
        let _ = &guard;
        let _ = tx.send(());
    });
    rx.recv_timeout(TIMEOUT).unwrap();
    wait_for(&drops, 2);
}

#[test]
fn barriers_run_on_closed_connections() {
    let listener = replying_listener();
    let client = PeerConnection::start(listener.connect(), |_, _| {});
    let sender = client.sender();
    let (tx, rx) = mpsc::channel();
    for _ in 0..100 {
        client.send_message(message());
    }
    let pending = tx.clone();
    client.send_barrier(move || _ = pending.send("pending"));
    client.cancel();
    assert_eq!(rx.recv_timeout(TIMEOUT).unwrap(), "pending");

    let cancelled = tx.clone();
    client.send_barrier(move || _ = cancelled.send("cancelled"));
    assert_eq!(rx.recv_timeout(TIMEOUT).unwrap(), "cancelled");

    drop(client);
    sender.send_barrier(move || _ = tx.send("dropped"));
    assert_eq!(rx.recv_timeout(TIMEOUT).unwrap(), "dropped");

    let (tx, rx) = mpsc::channel();
    let missing = PeerConnection::connect(MISSING, move |_, message| {
        let _ = tx.send(message.err().map(|error| error.kind()));
    });
    missing.send_message(message());
    assert_eq!(
        rx.recv_timeout(TIMEOUT).unwrap(),
        Some(ErrorKind::ConnectionInvalid)
    );
    let (tx, rx) = mpsc::channel();
    missing.send_barrier(move || _ = tx.send("invalid"));
    assert_eq!(rx.recv_timeout(TIMEOUT).unwrap(), "invalid");
    #[cfg(feature = "macos-12")]
    assert!(missing.invalidation_reason().is_some());
}

#[test]
fn names_come_from_the_service() {
    let named = PeerConnection::connect(MISSING, |_, _| {});
    assert_eq!(named.name(), Some(MISSING));

    let (tx, rx) = mpsc::channel();
    let listener = Listener::start(anonymous_listener(), move |peer| {
        if let Ok(peer) = peer {
            let tx = tx.clone();
            peer.activate(move |conn, message| {
                if message.is_ok() {
                    let _ = tx.send(conn.name().map(ToOwned::to_owned));
                }
            })
            .detach();
        }
    });
    let client = PeerConnection::start(listener.connect(), |_, _| {});
    client.send_message(message());
    assert_eq!(client.name(), None);
    assert_eq!(rx.recv_timeout(TIMEOUT).unwrap(), None);
    assert_eq!(listener.name(), None);
    #[cfg(feature = "macos-12")]
    assert_eq!(listener.invalidation_reason(), None);
}

#[cfg(feature = "macos-12")]
#[test]
fn invalidation_reasons_appear_once_invalid() {
    let listener = replying_listener();
    let (tx, rx) = mpsc::channel();
    let client = PeerConnection::start(listener.connect(), move |conn, message| {
        if message.is_err() {
            let _ = tx.send(conn.invalidation_reason());
        }
    });
    assert_eq!(client.invalidation_reason(), None);
    client.cancel();
    let reason = rx.recv_timeout(TIMEOUT).unwrap();
    assert!(reason.is_some_and(|reason| !reason.is_empty()));
}

fn request(n: i64, reply: bool) -> Retained<Dictionary> {
    Dictionary::builder()
        .insert(c"n", n)
        .insert(c"reply", reply)
        .build()
}

/// Replies with `n` to each request that sets `reply`, and holds the others unanswered. Sends
/// each request's `n` to the receiver as it arrives.
fn selective_listener() -> (Listener, mpsc::Receiver<i64>) {
    let (tx, rx) = mpsc::channel();
    let listener = Listener::start(anonymous_listener(), move |peer| {
        if let Ok(peer) = peer {
            let tx = tx.clone();
            let mut held = Vec::new();
            peer.activate(move |_, message| {
                let Ok(request) = message else {
                    return;
                };
                let n = request.get_as::<i64>(c"n").unwrap();
                let _ = tx.send(n);
                // A reply builder dropped unsent would interrupt the request
                if request.get_as::<bool>(c"reply") == Some(true) {
                    request.create_reply().unwrap().insert(c"n", n).send();
                } else {
                    held.push(request.to_owned());
                }
            })
            .detach();
        }
    });
    (listener, rx)
}

fn echoed_n(reply: &Dictionary) -> Option<i64> {
    match reply.get(c"echo")? {
        ValueRef::Dictionary(echo) => echo.get_as::<i64>(c"n"),
        _ => None,
    }
}

#[test]
fn a_timed_request_gets_its_reply() {
    let (listener, _) = selective_listener();
    let client = PeerConnection::start(listener.connect(), |_, _| {});

    let reply = client
        .send_message_with_reply_timeout(request(1, true), TIMEOUT)
        .unwrap();
    assert_eq!(reply.get_as::<i64>(c"n"), Some(1));
    let reply = client
        .sender()
        .send_message_with_reply_timeout(request(2, true), Duration::MAX)
        .unwrap();
    assert_eq!(reply.get_as::<i64>(c"n"), Some(2));
}

#[test]
fn a_timed_request_without_a_reply_times_out_and_leaves_the_connection_open() {
    let (listener, received) = selective_listener();
    let client = PeerConnection::start(listener.connect(), |_, _| {});

    let timeout = Duration::from_millis(100);
    let start = Instant::now();
    let result = client.send_message_with_reply_timeout(request(1, false), timeout);
    assert!(matches!(result, Err(ReplyError::TimedOut)));
    assert!(start.elapsed() >= timeout);
    assert_eq!(received.recv_timeout(TIMEOUT).unwrap(), 1);

    // A zero timeout still sends the request
    let result = client.send_message_with_reply_timeout(request(2, false), Duration::ZERO);
    assert!(matches!(result, Err(ReplyError::TimedOut)));
    assert_eq!(received.recv_timeout(TIMEOUT).unwrap(), 2);

    let reply = client
        .send_message_with_reply_timeout(request(3, true), TIMEOUT)
        .unwrap();
    assert_eq!(reply.get_as::<i64>(c"n"), Some(3));
}

#[test]
fn a_reply_after_the_timeout_is_dropped() {
    let listener = slow_replying_listener(Duration::from_millis(200));
    let client = PeerConnection::start(listener.connect(), |_, _| {});

    let result =
        client.send_message_with_reply_timeout(request(1, true), Duration::from_millis(20));
    assert!(matches!(result, Err(ReplyError::TimedOut)));
    // The first reply arrives during this wait and goes nowhere
    let reply = client
        .send_message_with_reply_timeout(request(2, true), TIMEOUT)
        .unwrap();
    assert_eq!(echoed_n(&reply), Some(2));
}

#[test]
fn a_connection_error_ends_a_timed_wait_at_once() {
    let listener = Listener::start(anonymous_listener(), |peer| {
        if let Ok(peer) = peer {
            peer.activate(|_, message| {
                if let Ok(request) = message {
                    drop(request.create_reply());
                }
            })
            .detach();
        }
    });
    let client = PeerConnection::start(listener.connect(), |_, _| {});
    let long = Duration::from_secs(60);

    let start = Instant::now();
    let Err(ReplyError::Connection(error)) =
        client.send_message_with_reply_timeout(message(), long)
    else {
        panic!("expected a connection error");
    };
    assert_eq!(error.kind(), ErrorKind::ConnectionInterrupted);
    assert!(start.elapsed() < TIMEOUT);

    let sender = client.sender();
    drop(client);
    let Err(ReplyError::Connection(error)) =
        sender.send_message_with_reply_timeout(message(), long)
    else {
        panic!("expected a connection error");
    };
    assert_eq!(error.kind(), ErrorKind::ConnectionInvalid);
    assert!(start.elapsed() < TIMEOUT);
}

#[test]
fn cancelling_the_connection_ends_a_timed_wait() {
    let (listener, received) = selective_listener();
    let client = PeerConnection::start(listener.connect(), |_, _| {});

    let start = Instant::now();
    let result = std::thread::scope(|scope| {
        let waiting = scope.spawn(|| {
            client.send_message_with_reply_timeout(request(1, false), Duration::from_secs(60))
        });
        assert_eq!(received.recv_timeout(TIMEOUT).unwrap(), 1);
        client.cancel();
        waiting.join().unwrap()
    });
    let Err(ReplyError::Connection(error)) = result else {
        panic!("expected a connection error");
    };
    assert_eq!(error.kind(), ErrorKind::ConnectionInvalid);
    assert!(start.elapsed() < TIMEOUT);
}

#[test]
fn concurrent_timed_requests_keep_their_own_deadlines() {
    let delay = Duration::from_secs(1);
    let listener = slow_replying_listener(delay);
    let client = PeerConnection::start(listener.connect(), |_, _| {});

    let start = Instant::now();
    let timed = |n, timeout| {
        let result = client.send_message_with_reply_timeout(request(n, true), timeout);
        (result, start.elapsed())
    };
    let ((short, short_took), (long, long_took)) = std::thread::scope(|scope| {
        let short = scope.spawn(|| timed(1, Duration::from_millis(100)));
        let long = scope.spawn(|| timed(2, TIMEOUT));
        (short.join().unwrap(), long.join().unwrap())
    });
    assert!(matches!(short, Err(ReplyError::TimedOut)));
    assert!(short_took < delay);
    assert_eq!(echoed_n(&long.unwrap()), Some(2));
    assert!(long_took >= delay);
}

#[test]
fn a_received_request_can_be_forwarded_with_a_timed_send() {
    let backend_listener = replying_listener();
    let backend = Arc::new(PeerConnection::start(backend_listener.connect(), |_, _| {}));
    let front = Listener::start(anonymous_listener(), move |peer| {
        if let Ok(peer) = peer {
            let backend = backend.clone();
            peer.activate(move |_, message| {
                let Ok(request) = message else {
                    return;
                };
                let forwarded = backend
                    .send_message_with_reply_timeout(request, TIMEOUT)
                    .unwrap();
                if let Some(reply) = request.create_reply() {
                    reply.insert(c"backend", &forwarded).send();
                }
            })
            .detach();
        }
    });
    let client = PeerConnection::start(front.connect(), |_, _| {});

    let reply = client
        .send_message_with_reply_timeout(message(), TIMEOUT)
        .unwrap();
    let Some(ValueRef::Dictionary(backend)) = reply.get(c"backend") else {
        panic!("expected the backend's reply under \"backend\"");
    };
    assert_eq!(echoed_hello(backend), Some(b"hi".to_vec()));
}

#[test]
fn a_timed_request_from_a_handler_on_its_connection_gets_its_reply() {
    let listener = replying_listener();
    let (tx, rx) = mpsc::channel();
    let client = PeerConnection::start(listener.connect(), move |conn, event| {
        if event.is_ok() {
            let reply = conn.send_message_with_reply_timeout(message(), TIMEOUT);
            let _ = tx.send(reply.ok().as_deref().and_then(echoed_hello));
        }
    });

    // The peer echoes this back, which runs the handler
    client.send_message(message());
    assert_eq!(rx.recv_timeout(TIMEOUT).unwrap(), Some(b"hi".to_vec()));
}
