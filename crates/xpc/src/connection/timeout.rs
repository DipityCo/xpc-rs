//! The bounded wait behind `send_message_with_reply_timeout`.

use std::{
    mem,
    sync::{Arc, Condvar, Mutex, PoisonError, Weak},
    time::{Duration, Instant},
};

use crate::{
    error::{Error, ReplyError},
    low_level::Connection,
    message::Dictionary,
    rc::Retained,
};

type Reply = Result<Retained<Dictionary>, Error>;

/// The longest single wait. Older Rust releases hand macOS waits longer than `u64::MAX`
/// nanoseconds, which overflow there and can end at once, so a longer wait goes in pieces.
const MAX_WAIT: Duration = Duration::from_secs(24 * 60 * 60);

/// Where the reply handler leaves the reply for the waiting caller.
#[derive(Default)]
struct Waiter {
    reply: Mutex<Option<Reply>>,
    arrived: Condvar,
}

impl Waiter {
    fn deliver(&self, reply: Reply) {
        *self.reply.lock().unwrap_or_else(PoisonError::into_inner) = Some(reply);
        self.arrived.notify_one();
    }
}

/// The reply handler's link to its waiter. It holds the waiter weakly, so once the caller stops
/// waiting, the waiter's lock, condition variable and any reply are dropped, and a late reply is
/// released at once. Only the waiter's memory stays until libxpc drops the handler. The reply handler is
/// dropped without a call when libxpc delivers neither a message nor an error, and dropping this
/// unsent ends the wait with `ConnectionInvalid`, as the stream's `Reply` does.
struct Delivery(Weak<Waiter>);

impl Delivery {
    fn send(mut self, reply: Result<&Dictionary, Error>) {
        if let Some(waiter) = mem::take(&mut self.0).upgrade() {
            waiter.deliver(reply.map(Dictionary::to_owned));
        }
    }
}

impl Drop for Delivery {
    fn drop(&mut self) {
        if let Some(waiter) = self.0.upgrade() {
            waiter.deliver(Err(Error::connection_invalid()));
        }
    }
}

pub(super) fn send_with_reply_timeout(
    conn: &Connection,
    dict: &Dictionary,
    timeout: Duration,
) -> Result<Retained<Dictionary>, ReplyError> {
    let start = Instant::now();
    let waiter = Arc::new(Waiter::default());
    let delivery = Delivery(Arc::downgrade(&waiter));
    // A copy carries no reply context, so the original can still be answered
    let copy = dict.is_received().then(|| dict.copy());
    conn.send_message_with_reply(copy.as_deref().unwrap_or(dict), move |reply| {
        delivery.send(reply);
    });
    wait(&waiter, start, timeout)
}

/// Waits until a reply is in `waiter` or `timeout` has passed since `start`. A wait can end
/// early, so each wakeup measures the time left again.
fn wait(
    waiter: &Waiter,
    start: Instant,
    timeout: Duration,
) -> Result<Retained<Dictionary>, ReplyError> {
    let mut reply = waiter.reply.lock().unwrap_or_else(PoisonError::into_inner);
    loop {
        if let Some(reply) = reply.take() {
            return reply.map_err(ReplyError::Connection);
        }
        let left = timeout.saturating_sub(start.elapsed());
        if left.is_zero() {
            return Err(ReplyError::TimedOut);
        }
        reply = waiter
            .arrived
            .wait_timeout(reply, left.min(MAX_WAIT))
            .unwrap_or_else(PoisonError::into_inner)
            .0;
    }
}

#[cfg(test)]
mod tests;
