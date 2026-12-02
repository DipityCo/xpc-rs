use futures::{StreamExt, executor::block_on};

use super::{Barrier, Listener, PeerConnection, Reply, forward};
use crate::{
    connection,
    error::ErrorKind,
    low_level::anonymous_listener,
    message::{Data, Dictionary, MessageRef},
};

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
}

#[test]
fn builders_reach_missing_mach_services() {
    for privileged in [false, true] {
        let builder = PeerConnection::builder(MISSING).peer_requirement(c"anchor apple");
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

    let mut service = Listener::builder(MISSING)
        .peer_requirement(c"anchor apple")
        .listen()
        .unwrap();
    let error = block_on(service.next()).unwrap().unwrap_err();
    assert_eq!(error.kind(), ErrorKind::ConnectionInvalid);
}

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

#[test]
fn a_stream_service_that_fails_the_requirement_is_refused() {
    let mut service = Listener::start(anonymous_listener());
    let (handler, messages) = forward();
    let mut client = PeerConnection {
        connection: connection::PeerConnection::start_requiring(
            service.inner.connect(),
            Some(c"anchor apple"),
            handler,
        )
        .unwrap(),
        messages,
    };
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
    let (tx, reply) = futures_channel::oneshot::channel();
    drop(tx);
    let error = block_on(Reply { reply }).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::ConnectionInvalid);
}

#[test]
fn a_barrier_whose_handler_is_dropped_resolves() {
    let (tx, done) = futures_channel::oneshot::channel();
    drop(tx);
    block_on(Barrier { done });
}

#[test]
fn named_connections_report_their_service() {
    let mut client = PeerConnection::connect(MISSING);
    assert_eq!(client.name(), Some(MISSING));
    client.send_message(Dictionary::builder().build());
    block_on(client.next()).unwrap().unwrap_err();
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
    assert_eq!(peer.invalidation_reason(), None);

    drop(client);
    let error = block_on(peer.next()).unwrap().unwrap_err();
    assert_eq!(error.kind(), ErrorKind::ConnectionInvalid);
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
    let Some(MessageRef::Data(data)) = echoed.get(c"hello") else {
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
    let Some(MessageRef::Data(data)) = reply.get(c"answer") else {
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
    assert!(matches!(message.get(c"hello"), Some(MessageRef::Data(_))));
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
    assert!(matches!(
        reply.get(c"echo"),
        Some(MessageRef::Dictionary(_))
    ));
}
