use std::{
    sync::atomic::Ordering::SeqCst,
    thread,
    time::{Duration, Instant},
};

#[cfg(feature = "macos-12")]
use futures::FutureExt;
use futures::{StreamExt, executor::block_on};

use super::{Flow, Listener, PeerConnection, RESUME_AT, SUSPEND_AT};
use crate::{
    error::ErrorKind,
    low_level::anonymous_listener,
    message::{Data, Dictionary, ValueRef},
};

const TIMEOUT: Duration = Duration::from_secs(5);

/// Returns whether `flow` holds back its connection. `Flow::queued` sets the flag before it decides
/// and then stores the decision, both under the lock, so only a read under the lock is settled.
fn is_suspended(flow: &Flow) -> bool {
    let _closed = flow.lock();
    flow.suspended.load(SeqCst)
}

/// Waits until `flow` suspends its connection, then checks that it stays at its limit.
fn assert_suspended(flow: &Flow) {
    wait_until(|| is_suspended(flow));
    thread::sleep(Duration::from_millis(200));
    assert_eq!(flow.queued.load(SeqCst), SUSPEND_AT);
}

/// Waits until `cond` holds.
fn wait_until(cond: impl Fn() -> bool) {
    let start = Instant::now();
    while !cond() {
        assert!(start.elapsed() < TIMEOUT, "timed out waiting");
        thread::sleep(Duration::from_millis(10));
    }
}

/// Connects `count` clients to `service`, each sending one message so it reaches the listener.
fn connect_clients(service: &Listener, count: usize) -> Vec<PeerConnection> {
    (0..count)
        .map(|_| {
            let client = PeerConnection::start(service.inner.connect());
            flood(&client, 1);
            client
        })
        .collect()
}

/// Floods the peer of `client` with `count` numbered messages.
fn flood(client: &PeerConnection, count: i64) {
    for n in 0..count {
        client.send_message(Dictionary::builder().insert(c"n", n).build());
    }
}

const MISSING: &std::ffi::CStr = c"com.example.xpc-rs.missing";

#[test]
fn missing_mach_services_report_invalid() {
    let mut client = PeerConnection::connect(MISSING);
    client.send_message(Dictionary::builder().build());
    let error = block_on(client.next()).unwrap().unwrap_err();
    assert_eq!(error.kind(), ErrorKind::ConnectionInvalid);
    assert!(block_on(client.next()).is_none());

    let mut service = Listener::listen(MISSING);
    let error = block_on(service.next()).unwrap().unwrap_err();
    assert_eq!(error.kind(), ErrorKind::ConnectionInvalid);
    assert!(block_on(service.next()).is_none());
    assert_eq!(service.name(), Some(MISSING));
    #[cfg(feature = "macos-12")]
    assert!(service.invalidation_reason().is_some());

    let anonymous = Listener::anonymous();
    assert_eq!(anonymous.name(), None);
    #[cfg(feature = "macos-12")]
    assert_eq!(anonymous.invalidation_reason(), None);
}

#[test]
fn builders_reach_missing_mach_services() {
    for privileged in [false, true] {
        let builder = PeerConnection::builder(MISSING);
        #[cfg(feature = "macos-12")]
        let builder = builder.peer_requirement(c"anchor apple");
        let builder = if privileged {
            builder.privileged()
        } else {
            builder
        };
        let mut client = builder.connect().unwrap();
        client.send_message(Dictionary::builder().build());
        let error = block_on(client.next()).unwrap().unwrap_err();
        assert_eq!(error.kind(), ErrorKind::ConnectionInvalid);
    }
    let mut client = PeerConnection::builder(MISSING).connect().unwrap();
    client.send_message(Dictionary::builder().build());
    let error = block_on(client.next()).unwrap().unwrap_err();
    assert_eq!(error.kind(), ErrorKind::ConnectionInvalid);

    let mut service = Listener::builder(MISSING).listen().unwrap();
    let error = block_on(service.next()).unwrap().unwrap_err();
    assert_eq!(error.kind(), ErrorKind::ConnectionInvalid);

    let builder = Listener::builder(MISSING);
    #[cfg(feature = "macos-12")]
    let builder = builder.peer_requirement(c"anchor apple");
    let mut service = builder.listen().unwrap();
    let error = block_on(service.next()).unwrap().unwrap_err();
    assert_eq!(error.kind(), ErrorKind::ConnectionInvalid);
}

#[cfg(feature = "macos-12")]
#[test]
fn builders_reject_an_invalid_requirement() {
    let error = PeerConnection::builder(MISSING)
        .peer_requirement(c"not a requirement ((")
        .connect()
        .unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);

    let error = Listener::builder(MISSING)
        .peer_requirement(c"not a requirement ((")
        .listen()
        .unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);

    let error = Listener::anonymous_builder()
        .peer_requirement(c"not a requirement ((")
        .listen()
        .unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);

    let service = Listener::anonymous();
    let error = PeerConnection::endpoint_builder(&service.endpoint())
        .peer_requirement(c"not a requirement ((")
        .connect()
        .unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
}

#[test]
fn stream_builders_without_a_requirement_connect() {
    let mut service = Listener::anonymous_builder().listen().unwrap();
    let client = PeerConnection::endpoint_builder(&service.endpoint())
        .connect()
        .unwrap();
    let reply = client.send_message_with_reply(Dictionary::builder().build());

    let mut peer = block_on(service.next()).unwrap().unwrap();
    let request = block_on(peer.next()).unwrap().unwrap();
    request.create_reply().unwrap().send();
    block_on(reply).unwrap();
}

#[cfg(feature = "macos-12")]
#[test]
fn a_stream_listener_never_yields_a_client_that_fails_the_requirement() {
    let mut service = Listener::anonymous_builder()
        .peer_requirement(c"anchor apple")
        .listen()
        .unwrap();
    let client = PeerConnection::connect_endpoint(&service.endpoint());
    let error =
        block_on(client.send_message_with_reply(Dictionary::builder().build())).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::ConnectionInterrupted);
    assert!(service.next().now_or_never().is_none());
}

#[test]
fn stream_peers_report_the_process_on_the_other_side() {
    let mut service = Listener::start(anonymous_listener());
    let client = PeerConnection::start(service.inner.connect());
    assert_eq!(
        (client.pid(), client.euid(), client.egid(), client.asid()),
        (None, None, None, None)
    );
    let reply = client.send_message_with_reply(Dictionary::builder().build());

    let mut peer = block_on(service.next()).unwrap().unwrap();
    let pid = i32::try_from(std::process::id()).unwrap();
    assert_eq!(peer.pid(), Some(pid));
    let request = block_on(peer.next()).unwrap().unwrap();
    request.create_reply().unwrap().send();
    block_on(reply).unwrap();

    assert!(peer.euid().is_some() && peer.egid().is_some() && peer.asid().is_some());
    assert_eq!(
        (client.pid(), client.euid(), client.egid(), client.asid()),
        (peer.pid(), peer.euid(), peer.egid(), peer.asid())
    );
}

#[cfg(feature = "macos-12")]
#[test]
fn a_stream_service_that_fails_the_requirement_is_refused() {
    let mut service = Listener::start(anonymous_listener());
    let mut client = PeerConnection::endpoint_builder(&service.endpoint())
        .peer_requirement(c"anchor apple")
        .connect()
        .unwrap();
    let reply = client.send_message_with_reply(Dictionary::builder().build());

    let mut peer = block_on(service.next()).unwrap().unwrap();
    let request = block_on(peer.next()).unwrap().unwrap();
    request.create_reply().unwrap().send();
    let error = block_on(reply).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::PeerCodeSigningRequirement);

    peer.send_message(Dictionary::builder().build());
    let error = block_on(client.next()).unwrap().unwrap_err();
    assert_eq!(error.kind(), ErrorKind::PeerCodeSigningRequirement);
}

#[test]
fn a_reply_whose_handler_is_dropped_is_invalid() {
    let service = Listener::start(anonymous_listener());
    let client = PeerConnection::start(service.inner.connect());
    let (handler, reply) = super::reply(&client.flow, &client.connection.conn);
    drop(handler);
    assert_eq!(client.flow.pending.load(SeqCst), 0);
    let error = block_on(reply).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::ConnectionInvalid);
}

#[test]
fn a_barrier_whose_handler_is_dropped_resolves() {
    let service = Listener::start(anonymous_listener());
    let client = PeerConnection::start(service.inner.connect());
    let (handler, barrier) = super::barrier(&client.flow, &client.connection.conn);
    drop(handler);
    assert_eq!(client.flow.pending.load(SeqCst), 0);
    block_on(barrier);
}

#[test]
fn a_dropped_reply_or_barrier_settles_its_count_once() {
    let service = Listener::start(anonymous_listener());
    let client = PeerConnection::start(service.inner.connect());
    let pending = || client.flow.pending.load(SeqCst);

    let (handler, reply) = super::reply(&client.flow, &client.connection.conn);
    assert_eq!(pending(), 1);
    drop(reply);
    assert_eq!(pending(), 0);
    handler(Ok(&Dictionary::builder().build()));
    assert_eq!(pending(), 0);

    let (handler, barrier) = super::barrier(&client.flow, &client.connection.conn);
    assert_eq!(pending(), 1);
    drop(barrier);
    assert_eq!(pending(), 0);
    handler();
    assert_eq!(pending(), 0);
}

#[test]
fn named_connections_report_their_service() {
    let mut client = PeerConnection::connect(MISSING);
    assert_eq!(client.name(), Some(MISSING));
    client.send_message(Dictionary::builder().build());
    block_on(client.next()).unwrap().unwrap_err();
    #[cfg(feature = "macos-12")]
    assert!(client.invalidation_reason().is_some());
    block_on(client.send_barrier());
}

#[test]
fn barriers_resolve_after_earlier_messages() {
    let mut service = Listener::start(anonymous_listener());
    let client = PeerConnection::start(service.inner.connect());
    let sender = client.sender();
    client.send_message(Dictionary::builder().build());
    block_on(client.send_barrier());
    block_on(sender.send_barrier());

    let mut peer = block_on(service.next()).unwrap().unwrap();
    block_on(peer.next()).unwrap().unwrap();
    assert_eq!(client.name(), None);
    assert_eq!(peer.name(), None);
    #[cfg(feature = "macos-12")]
    assert_eq!(peer.invalidation_reason(), None);

    drop(client);
    let error = block_on(peer.next()).unwrap().unwrap_err();
    assert_eq!(error.kind(), ErrorKind::ConnectionInvalid);
    #[cfg(feature = "macos-12")]
    assert!(peer.invalidation_reason().is_some());
    block_on(sender.send_barrier());
}

#[test]
fn stream_echo() {
    let mut service = Listener::start(anonymous_listener());
    let mut client = PeerConnection::start(service.inner.connect());
    client.send_message(
        Dictionary::builder()
            .insert(c"hello", Data::new(b"hi"))
            .build(),
    );

    let mut peer = block_on(service.next()).unwrap().unwrap();
    let received = block_on(peer.next()).unwrap().unwrap();
    peer.send_message(&received);

    let echoed = block_on(client.next()).unwrap().unwrap();
    let Some(ValueRef::Data(data)) = echoed.get(c"hello") else {
        panic!("expected data under \"hello\"");
    };
    assert_eq!(data.as_slice(), b"hi");
}

#[test]
fn stream_request_and_reply() {
    let mut service = Listener::start(anonymous_listener());
    let client = PeerConnection::start(service.inner.connect());
    let reply = client.send_message_with_reply(
        Dictionary::builder()
            .insert(c"hello", Data::new(b"hi"))
            .build(),
    );

    let mut peer = block_on(service.next()).unwrap().unwrap();
    let request = block_on(peer.next()).unwrap().unwrap();
    request
        .create_reply()
        .unwrap()
        .insert(c"answer", Data::new(b"yes"))
        .send();

    let reply = block_on(reply).unwrap();
    let Some(ValueRef::Data(data)) = reply.get(c"answer") else {
        panic!("expected data under \"answer\"");
    };
    assert_eq!(data.as_slice(), b"yes");
}

#[test]
fn a_stream_sender_sends_while_another_task_reads() {
    use std::collections::HashSet;

    let mut service = Listener::start(anonymous_listener());
    let client = PeerConnection::start(service.inner.connect());
    let sender = client.sender();
    assert_eq!(sender, client.sender());
    assert_eq!(HashSet::from([sender.clone(), client.sender()]).len(), 1);
    assert!(format!("{sender:?}").starts_with("Sender"));
    drop(client.sender());

    sender
        .send_message(
            Dictionary::builder()
                .insert(c"hello", Data::new(b"hi"))
                .build(),
        )
        .unwrap();
    let reply = sender.send_message_with_reply(Dictionary::builder().build());

    let mut peer = block_on(service.next()).unwrap().unwrap();
    let message = block_on(peer.next()).unwrap().unwrap();
    assert!(matches!(message.get(c"hello"), Some(ValueRef::Data(_))));
    let request = block_on(peer.next()).unwrap().unwrap();
    request
        .create_reply()
        .unwrap()
        .insert(c"answer", Data::new(b"yes"))
        .send();
    assert!(block_on(reply).unwrap().contains_key(c"answer"));

    drop(client);
    let error = sender
        .send_message(Dictionary::builder().build())
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::ConnectionInvalid);
}

#[test]
fn a_future_holding_a_borrowed_value_is_send() {
    async fn reads_across_await(client: PeerConnection) {
        let reply = client
            .send_message_with_reply(Dictionary::builder().build())
            .await;
        let value = reply.as_deref().ok().and_then(|reply| reply.get(c"hello"));
        futures::future::ready(()).await;
        let _ = value.is_some();
    }
    fn assert_send<F: Future + Send>(_: fn(PeerConnection) -> F) {}
    assert_send(reads_across_await);
}

#[test]
fn an_anonymous_stream_listener_serves_clients_through_its_endpoint() {
    let mut service = Listener::anonymous();
    let client = PeerConnection::connect_endpoint(&service.endpoint());
    let reply = client.send_message_with_reply(
        Dictionary::builder()
            .insert(c"hello", Data::new(b"hi"))
            .build(),
    );

    let mut peer = block_on(service.next()).unwrap().unwrap();
    let request = block_on(peer.next()).unwrap().unwrap();
    request
        .create_reply()
        .unwrap()
        .insert(c"echo", &request)
        .send();

    let reply = block_on(reply).unwrap();
    assert!(matches!(reply.get(c"echo"), Some(ValueRef::Dictionary(_))));
}

#[test]
fn a_stream_that_falls_behind_suspends_until_it_catches_up() {
    const COUNT: i64 = 1000;
    let mut service = Listener::start(anonymous_listener());
    let client = PeerConnection::start(service.inner.connect());
    flood(&client, COUNT);

    let mut peer = block_on(service.next()).unwrap().unwrap();
    assert_suspended(&peer.flow);

    for _ in RESUME_AT..SUSPEND_AT {
        block_on(peer.next()).unwrap().unwrap();
    }

    let rest: Vec<_> = block_on(
        peer.by_ref()
            .take(usize::try_from(COUNT).unwrap() - (SUSPEND_AT - RESUME_AT))
            .map(|message| message.unwrap().get_as::<i64>(c"n"))
            .collect(),
    );
    let first = i64::try_from(SUSPEND_AT - RESUME_AT).unwrap();
    assert!(rest.iter().copied().eq((first..COUNT).map(Some)));
}

#[test]
fn a_suspended_stream_drops_cleanly() {
    let mut service = Listener::start(anonymous_listener());
    let client = PeerConnection::start(service.inner.connect());
    flood(&client, 1000);
    let peer = block_on(service.next()).unwrap().unwrap();
    assert_suspended(&peer.flow);

    // libxpc traps if the last reference to a suspended connection is released
    drop(peer);
    flood(&client, 10);
    drop(client);

    let clients = connect_clients(&service, 200);
    assert_suspended(&service.flow);
    drop(service);
    drop(clients);
}

#[test]
fn a_listener_that_falls_behind_holds_back_new_clients() {
    const COUNT: usize = 200;
    let mut service = Listener::start(anonymous_listener());
    let clients = connect_clients(&service, COUNT);
    assert_suspended(&service.flow);

    let peers: Vec<_> = block_on(service.by_ref().take(COUNT).collect());
    assert!(peers.iter().all(Result::is_ok));
    assert!(!is_suspended(&service.flow));
    drop(clients);
}

#[test]
fn a_pending_reply_keeps_a_stream_that_falls_behind_live() {
    let mut service = Listener::start(anonymous_listener());
    let mut client = PeerConnection::start(service.inner.connect());
    flood(&client, 1000);
    let peer = block_on(service.next()).unwrap().unwrap();
    assert_suspended(&peer.flow);

    // libxpc holds a failed reply's error while the connection is suspended, so the reply resumes it
    let reply = peer
        .sender()
        .send_message_with_reply(Dictionary::builder().build());
    assert!(!is_suspended(&peer.flow));
    wait_until(|| peer.flow.queued.load(SeqCst) > SUSPEND_AT);

    // Dropping the request unanswered fails the reply as interrupted. Dropping the client instead
    // races its cancel, which fails the reply as invalid, against the release of the queued request.
    drop(block_on(client.next()).unwrap().unwrap());
    let (tx, rx) = std::sync::mpsc::channel();
    thread::spawn(move || tx.send(block_on(reply).map(drop).map_err(|e| e.kind())));
    assert_eq!(
        rx.recv_timeout(TIMEOUT).unwrap(),
        Err(ErrorKind::ConnectionInterrupted)
    );
    assert_eq!(peer.flow.pending.load(SeqCst), 0);
}

#[test]
fn a_stream_that_drops_its_reply_suspends_again() {
    let mut service = Listener::start(anonymous_listener());
    let client = PeerConnection::start(service.inner.connect());
    flood(&client, 1000);
    let peer = block_on(service.next()).unwrap().unwrap();
    assert_suspended(&peer.flow);

    drop(
        peer.sender()
            .send_message_with_reply(Dictionary::builder().build()),
    );
    assert_eq!(peer.flow.pending.load(SeqCst), 0);
    wait_until(|| peer.flow.queued.load(SeqCst) > SUSPEND_AT);
    wait_until(|| is_suspended(&peer.flow));
}

#[test]
fn a_barrier_waits_while_its_receiver_falls_behind() {
    let mut service = Listener::start(anonymous_listener());
    let client = PeerConnection::start(service.inner.connect());
    flood(&client, 1000);
    let mut peer = block_on(service.next()).unwrap().unwrap();
    assert_suspended(&peer.flow);

    let barrier = client.send_barrier();
    let (tx, rx) = std::sync::mpsc::channel();
    thread::spawn(move || {
        block_on(barrier);
        tx.send(())
    });
    assert!(rx.recv_timeout(Duration::from_millis(500)).is_err());

    for _ in 0..1000 {
        block_on(peer.next()).unwrap().unwrap();
    }
    rx.recv_timeout(TIMEOUT).unwrap();
}

#[test]
fn a_pending_barrier_keeps_a_stream_that_falls_behind_live() {
    let mut service = Listener::start(anonymous_listener());
    let client = PeerConnection::start(service.inner.connect());
    flood(&client, 1000);
    let peer = block_on(service.next()).unwrap().unwrap();
    assert_suspended(&peer.flow);

    // libxpc holds a barrier while the connection is suspended, so resolving shows the barrier
    // resumed it. Once it resolves nothing is pending, and the stream can suspend again at any time.
    let barrier = peer.sender().send_barrier();
    let (tx, rx) = std::sync::mpsc::channel();
    thread::spawn(move || {
        block_on(barrier);
        tx.send(())
    });
    rx.recv_timeout(TIMEOUT).unwrap();
    assert_eq!(peer.flow.pending.load(SeqCst), 0);
    wait_until(|| peer.flow.queued.load(SeqCst) > SUSPEND_AT);
}
