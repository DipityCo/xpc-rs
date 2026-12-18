//! Launch events as an async stream.
//!
//! ```no_run
//! # async fn run() {
//! use std::ffi::CStr;
//!
//! use futures::StreamExt;
//! use xpc::event_stream::{NAME_KEY, stream};
//!
//! // SAFETY: Nothing else in the process sets a handler for this stream
//! let mut events = unsafe { stream::events(c"com.apple.iokit.matching") };
//! while let Some(event) = events.next().await {
//!     println!("{:?} matched", event.get_as::<&CStr>(NAME_KEY));
//! }
//! # }
//! ```
//!
//! The handler that [`events`] sets moves each event into a buffer, and by then the event is
//! already consumed, as the [module docs](super) describe. Events still in the buffer are lost if
//! the process exits or crashes.
//!
//! ## Backpressure
//!
//! libxpc can't pause an event stream, so events wait unread in the buffer until the stream is
//! read. The buffer has no limit, so a consumer that can't keep up makes the process's memory grow
//! until it runs out.

use std::{
    ffi::CStr,
    pin::Pin,
    task::{Context, Poll},
};

use futures_channel::mpsc::{UnboundedReceiver, unbounded};
use futures_core::Stream;

use super::Setter;
use crate::{message::Dictionary, rc::Retained};

/// The launch events of one stream, which [`events`] returns.
///
/// The stream never ends. Dropping it doesn't remove the handler, which libxpc can't do, so later
/// events of the stream are discarded, and the process can't set another handler for it.
#[derive(Debug)]
#[must_use = "dropping `Events` discards every later event of its stream"]
pub struct Events {
    events: UnboundedReceiver<Retained<Dictionary>>,
}

/// Sets the handler for the launch events of `stream`, as
/// [`event_stream::set_handler`](super::set_handler) does, and returns the events as a stream.
///
/// # Safety
///
/// Nothing else in the process may set a handler for `stream`, before, during or after this call,
/// as [`event_stream::set_handler`](super::set_handler#safety) describes. Dropping the returned
/// [`Events`] doesn't make room for another.
///
/// # Panics
///
/// Panics if this function or [`event_stream::set_handler`](super::set_handler) in this copy of
/// the crate already set a handler for `stream`, as `set_handler` describes.
#[doc(alias = "xpc_set_event_stream_handler")]
#[inline]
pub unsafe fn events<T: AsRef<CStr>>(stream: T) -> Events {
    // SAFETY: The caller guarantees that nothing else sets a handler for `stream`
    unsafe { events_with(stream.as_ref(), Setter::LIBXPC) }
}

/// Sets `stream`'s handler through `set`, as [`events`] does.
///
/// # Safety
///
/// If `set` reaches libxpc, nothing else in the process may set a handler for `stream`, as
/// [`events`] describes.
pub(super) unsafe fn events_with(stream: &CStr, set: Setter) -> Events {
    let (tx, events) = unbounded();
    // SAFETY: The caller meets `register`'s contract, which is this function's
    unsafe {
        super::register(
            stream,
            move |event: &Dictionary| {
                // Fails only once the receiver is gone, and then there is nobody to deliver to
                let _ = tx.unbounded_send(event.to_owned());
            },
            set,
        );
    }
    Events { events }
}

impl Stream for Events {
    type Item = Retained<Dictionary>;

    #[inline]
    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        Pin::new(&mut self.events).poll_next(cx)
    }
}
