//! Connections that cancel when their owner drops, with handlers on XPC's queue.
//!
//! ```no_run
//! use xpc::connection::Listener;
//!
//! let _listener = Listener::listen(c"com.example.echo", |incoming| {
//!     let Ok(incoming) = incoming else { return };
//!     incoming.activate(|connection, message| {
//!         let Ok(request) = message else { return };
//!         match request.create_reply() {
//!             Some(reply) => reply.insert(c"echo", request).send(),
//!             None => connection.send_message(request),
//!         }
//!     })
//!     .detach();
//! });
//! loop {
//!     std::thread::park();
//! }
//! ```

#![forbid(unsafe_code)]

use std::{ffi::CStr, fmt};

use crate::{
    error::Error,
    low_level::{Connection, Event, InactiveConnection},
    message::Dictionary,
    rc::Retained,
};

/// An owned XPC connection.
///
/// Dropping it cancels the connection. Handlers borrow the `PeerConnection` of their connection.
#[must_use = "dropping a `PeerConnection` cancels its connection"]
pub struct PeerConnection {
    conn: Retained<Connection>,
    detached: bool,
}

impl PeerConnection {
    /// Connects to the Mach service `name`, calling `handler` on XPC's queue for each message or
    /// error.
    ///
    /// This corresponds to
    /// [`xpc_connection_create_mach_service`](libxpc_sys::xpc_connection_create_mach_service).
    ///
    /// # Aborts
    ///
    /// Aborts the process if `handler` panics.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use xpc::{connection::PeerConnection, message::{Dictionary, MessageRef}};
    ///
    /// let connection = PeerConnection::connect(c"com.example.echo", |_connection, message| match message {
    ///     Ok(dict) => println!("the service sent {dict:?}"),
    ///     Err(error) => eprintln!("connection error: {error}"),
    /// });
    ///
    /// let request = Dictionary::builder().insert_string(c"hello", c"hi").build();
    /// connection.send_message_with_reply(&request, |reply| match reply {
    ///     Ok(reply) => println!("echoed {:?}", reply.get(c"echo")),
    ///     Err(error) => eprintln!("no reply: {error}"),
    /// });
    ///
    /// if let Ok(reply) = connection.send_message_with_reply_sync(&request) {
    ///     if let Some(MessageRef::Dictionary(echo)) = reply.get(c"echo") {
    ///         assert_eq!(echo.get_string(c"hello"), Some(c"hi"));
    ///     }
    /// }
    /// ```
    #[doc(alias = "xpc_connection_create_mach_service")]
    #[inline]
    pub fn connect<T, F>(name: T, handler: F) -> Self
    where
        T: AsRef<CStr>,
        F: Fn(&PeerConnection, Result<&Dictionary, Error>) + Send + Sync + 'static,
    {
        Self::start(InactiveConnection::mach_service(name), handler)
    }

    pub(crate) fn start<F>(inactive: InactiveConnection, handler: F) -> Self
    where
        F: Fn(&PeerConnection, Result<&Dictionary, Error>) + Send + Sync + 'static,
    {
        let conn = inactive.activate_with(|conn| {
            // libxpc drops the handler only after the connection is invalid, so this `PeerConnection`'s
            // cancel on drop changes nothing
            let handle = Self {
                conn,
                detached: false,
            };
            move |_: &Connection, event: Event<'_>| {
                on_message(event, |message| handler(&handle, message));
            }
        });
        Self {
            conn,
            detached: false,
        }
    }

    /// Sends `dict` without waiting for it to be delivered.
    ///
    /// This corresponds to
    /// [`xpc_connection_send_message`](libxpc_sys::xpc_connection_send_message).
    ///
    /// # Aborts
    ///
    /// Aborts the process if `dict` is a request received on another connection that still awaits
    /// its reply.
    #[doc(alias = "xpc_connection_send_message")]
    #[inline]
    pub fn send_message<T>(&self, dict: T)
    where
        T: AsRef<Dictionary>,
    {
        self.conn.send_message(dict);
    }

    /// Sends `dict` and calls `handler` once with the reply, or with the error that kept it from
    /// arriving. `handler` runs on XPC's queue.
    ///
    /// This corresponds to
    /// [`xpc_connection_send_message_with_reply`](libxpc_sys::xpc_connection_send_message_with_reply).
    ///
    /// # Aborts
    ///
    /// Aborts the process if `handler` panics, or if `dict` is a request received on another
    /// connection that still awaits its reply.
    #[doc(alias = "xpc_connection_send_message_with_reply")]
    #[inline]
    pub fn send_message_with_reply<T, F>(&self, dict: T, handler: F)
    where
        T: AsRef<Dictionary>,
        F: FnOnce(Result<&Dictionary, Error>) + Send + 'static,
    {
        self.conn.send_message_with_reply(dict, handler);
    }

    /// Sends `dict` and blocks until the reply arrives. Calling it from a handler on this
    /// connection can deadlock.
    ///
    /// This corresponds to
    /// [`xpc_connection_send_message_with_reply_sync`](libxpc_sys::xpc_connection_send_message_with_reply_sync).
    ///
    /// # Errors
    ///
    /// Returns the error that kept the reply from arriving.
    #[doc(alias = "xpc_connection_send_message_with_reply_sync")]
    #[inline]
    pub fn send_message_with_reply_sync<T>(&self, dict: T) -> Result<Retained<Dictionary>, Error>
    where
        T: AsRef<Dictionary>,
    {
        self.conn.send_message_with_reply_sync(dict)
    }

    /// Cancels the connection. Its handler then receives a final
    /// [`ErrorKind::ConnectionInvalid`](crate::error::ErrorKind::ConnectionInvalid).
    ///
    /// This corresponds to [`xpc_connection_cancel`](libxpc_sys::xpc_connection_cancel).
    #[doc(alias = "xpc_connection_cancel")]
    #[inline]
    pub fn cancel(&self) {
        self.conn.cancel();
    }

    /// Leaves the connection open after the `PeerConnection` drops. The handler keeps running until the
    /// connection becomes invalid.
    #[inline]
    pub fn detach(mut self) {
        self.detached = true;
    }
}

impl Drop for PeerConnection {
    #[inline]
    fn drop(&mut self) {
        if !self.detached {
            self.conn.cancel();
        }
    }
}

/// A listener on a Mach service.
///
/// Dropping it stops listening.
#[must_use = "dropping a `Listener` cancels it"]
pub struct Listener {
    conn: Retained<Connection>,
}

impl Listener {
    /// Listens on the Mach service `name`, calling `handler` on XPC's queue for each connecting
    /// client or error. The process's launchd plist must list `name` under `MachServices`.
    ///
    /// This corresponds to
    /// [`xpc_connection_create_mach_service`](libxpc_sys::xpc_connection_create_mach_service) with
    /// [`XPC_CONNECTION_MACH_SERVICE_LISTENER`](libxpc_sys::XPC_CONNECTION_MACH_SERVICE_LISTENER).
    ///
    /// # Aborts
    ///
    /// Aborts the process if `handler` panics.
    #[doc(alias = "xpc_connection_create_mach_service")]
    #[inline]
    pub fn listen<T, F>(name: T, handler: F) -> Self
    where
        T: AsRef<CStr>,
        F: Fn(Result<IncomingConnection, Error>) + Send + Sync + 'static,
    {
        Self::start(InactiveConnection::mach_service_listener(name), handler)
    }

    pub(crate) fn start<F>(inactive: InactiveConnection, handler: F) -> Self
    where
        F: Fn(Result<IncomingConnection, Error>) + Send + Sync + 'static,
    {
        let conn = inactive.activate(move |_, event| on_incoming(event, &handler));
        Self { conn }
    }
}

impl Drop for Listener {
    #[inline]
    fn drop(&mut self) {
        self.conn.cancel();
    }
}

/// A client connecting to a listener.
///
/// [`IncomingConnection::activate`] accepts it, and dropping it rejects it.
pub struct IncomingConnection {
    inactive: InactiveConnection,
}

impl IncomingConnection {
    /// Accepts the client, calling `handler` on XPC's queue for each message or error.
    ///
    /// This corresponds to
    /// [`xpc_connection_set_event_handler`](libxpc_sys::xpc_connection_set_event_handler) and
    /// [`xpc_connection_activate`](libxpc_sys::xpc_connection_activate).
    ///
    /// # Aborts
    ///
    /// Aborts the process if `handler` panics.
    #[doc(alias = "xpc_connection_activate")]
    #[inline]
    pub fn activate<F>(self, handler: F) -> PeerConnection
    where
        F: Fn(&PeerConnection, Result<&Dictionary, Error>) + Send + Sync + 'static,
    {
        PeerConnection::start(self.inactive, handler)
    }
}

/// Calls `f` with a message or error. Peers only reach a listener, so `f` never sees them.
#[inline]
fn on_message(event: Event<'_>, f: impl FnOnce(Result<&Dictionary, Error>)) {
    if let Some(message) = message(event) {
        f(message);
    }
}

/// Calls `f` with an incoming connection or error. Messages only reach a connection, so `f` never sees them.
#[inline]
fn on_incoming(event: Event<'_>, f: impl FnOnce(Result<IncomingConnection, Error>)) {
    if let Some(incoming) = incoming(event) {
        f(incoming);
    }
}

#[inline]
#[expect(
    clippy::needless_pass_by_value,
    reason = "an `Event::Peer` drops here, before the handler runs"
)]
fn message(event: Event<'_>) -> Option<Result<&Dictionary, Error>> {
    match event {
        Event::Message(message) => Some(Ok(message)),
        Event::Error(error) => Some(Err(error)),
        _ => None,
    }
}

#[inline]
fn incoming(event: Event<'_>) -> Option<Result<IncomingConnection, Error>> {
    match event {
        Event::Peer(inactive) => Some(Ok(IncomingConnection { inactive })),
        Event::Error(error) => Some(Err(error)),
        Event::Message(_) => None,
    }
}

impl fmt::Debug for PeerConnection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("PeerConnection")
            .field(&self.conn.as_object())
            .finish()
    }
}

impl fmt::Debug for Listener {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Listener")
            .field(&self.conn.as_object())
            .finish()
    }
}

impl fmt::Debug for IncomingConnection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IncomingConnection").finish_non_exhaustive()
    }
}

#[cfg(test)]
impl Listener {
    pub(crate) fn connect(&self) -> InactiveConnection {
        crate::low_level::connect_to(&self.conn)
    }
}

#[cfg(feature = "stream")]
pub mod stream;
#[cfg(test)]
mod tests;
