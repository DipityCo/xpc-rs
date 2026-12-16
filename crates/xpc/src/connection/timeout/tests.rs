use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use super::{Delivery, Waiter, wait};
use crate::{
    error::{ErrorKind, ReplyError},
    message::Dictionary,
};

fn waiting() -> (Arc<Waiter>, Delivery) {
    let waiter = Arc::new(Waiter::default());
    let delivery = Delivery(Arc::downgrade(&waiter));
    (waiter, delivery)
}

#[test]
fn a_handler_dropped_unsent_wakes_the_caller_as_invalid() {
    let (waiter, delivery) = waiting();
    let dropper = thread::spawn(move || {
        thread::sleep(Duration::from_millis(50));
        drop(delivery);
    });
    let start = Instant::now();
    let Err(ReplyError::Connection(error)) = wait(&waiter, start, Duration::from_secs(5)) else {
        panic!("expected a connection error");
    };
    assert_eq!(error.kind(), ErrorKind::ConnectionInvalid);
    assert!(start.elapsed() < Duration::from_secs(5));
    dropper.join().unwrap();
}

#[test]
fn a_zero_timeout_returns_a_reply_already_there() {
    let (waiter, delivery) = waiting();
    delivery.send(Ok(&Dictionary::builder().insert(c"n", 1).build()));
    let reply = wait(&waiter, Instant::now(), Duration::ZERO).unwrap();
    assert_eq!(reply.get_as::<i64>(c"n"), Some(1));
}

#[test]
fn wakeups_without_a_reply_keep_the_deadline() {
    let (waiter, _delivery) = waiting();
    let timeout = Duration::from_millis(200);
    let done = AtomicBool::new(false);
    let start = Instant::now();
    let result = thread::scope(|scope| {
        scope.spawn(|| {
            while !done.load(Ordering::Relaxed) {
                waiter.arrived.notify_all();
                thread::sleep(Duration::from_millis(1));
            }
        });
        let result = wait(&waiter, start, timeout);
        done.store(true, Ordering::Relaxed);
        result
    });
    assert!(matches!(result, Err(ReplyError::TimedOut)));
    assert!(start.elapsed() >= timeout);
}

#[test]
fn a_reply_handler_doesnt_keep_the_waiting_state() {
    let (waiter, delivery) = waiting();
    drop(waiter);
    assert_eq!(delivery.0.strong_count(), 0);
    // A late reply finds nothing to fill
    delivery.send(Ok(&Dictionary::builder().build()));
}

#[test]
fn the_longest_timeout_waits_for_the_reply() {
    let (waiter, delivery) = waiting();
    let reply = Dictionary::builder().insert(c"n", 1).build();
    let sent = reply.clone();
    let sender = thread::spawn(move || {
        thread::sleep(Duration::from_millis(50));
        delivery.send(Ok(&sent));
    });
    let received = wait(&waiter, Instant::now(), Duration::MAX).unwrap();
    assert_eq!(received.get_as::<i64>(c"n"), Some(1));
    sender.join().unwrap();
}
