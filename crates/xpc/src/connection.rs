//! Connections that cancel when their owner drops, with handlers on XPC's queue.
//!
//! [`stream`] has the same types as async streams.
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

#[cfg(feature = "macos-12")]
use std::ffi::CString;
use std::{
    ffi::CStr,
    fmt,
    hash::{Hash, Hasher},
    io,
    time::Duration,
};

use crate::{
    error::{Error, ErrorKind, ReplyError},
    low_level::{
        ClosedFlag, Connection, Event, InactiveConnection, InactiveListener, ListenerConnection,
    },
    message::{Dictionary, Endpoint},
    rc::Retained,
};

/// An owned XPC connection.
///
/// Dropping it cancels the connection. Handlers borrow the `PeerConnection` of their connection.
#[must_use = "dropping a `PeerConnection` cancels its connection"]
pub struct PeerConnection {
    conn: Retained<Connection>,
    closed: ClosedFlag,
    detached: bool,
}

impl PeerConnection {
    /// Connects to the Mach service `name`, calling `handler` on XPC's queue for each message or
    /// error. `handler` runs one event at a time.
    ///
    /// It never fails, and returns before libxpc looks up `name`. If no service has that name,
    /// `handler` gets [`ConnectionInvalid`](crate::error::ErrorKind::ConnectionInvalid) soon after,
    /// and every send fails with it. A request whose reply arrives shows the service is there.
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
    /// use xpc::{connection::PeerConnection, message::{Dictionary, ValueRef}};
    ///
    /// let connection = PeerConnection::connect(c"com.example.echo", |_connection, message| match message {
    ///     Ok(dict) => println!("the service sent {dict:?}"),
    ///     Err(error) => eprintln!("connection error: {error}"),
    /// });
    ///
    /// let request = Dictionary::builder().insert(c"hello", c"hi").build();
    /// connection.send_message_with_reply(&request, |reply| match reply {
    ///     Ok(reply) => println!("echoed {:?}", reply.get(c"echo")),
    ///     Err(error) => eprintln!("no reply: {error}"),
    /// });
    ///
    /// if let Ok(reply) = connection.send_message_with_reply_sync(&request) {
    ///     if let Some(ValueRef::Dictionary(echo)) = reply.get(c"echo") {
    ///         assert_eq!(echo.get_as(c"hello"), Some(c"hi"));
    ///     }
    /// }
    /// ```
    #[doc(alias = "xpc_connection_create_mach_service")]
    #[inline]
    pub fn connect<T, F>(name: T, handler: F) -> Self
    where
        T: AsRef<CStr>,
        F: FnMut(&PeerConnection, Result<&Dictionary, Error>) + Send + 'static,
    {
        Self::start(InactiveConnection::mach_service(name), handler)
    }

    /// Returns a builder for a connection to the Mach service `name`, which can require the
    /// service to run in the system domain or to meet a [`Requirement`].
    ///
    /// A Mach service name isn't a credential. Any program the user runs can install a launch
    /// agent that registers the same name, and [`connect`](Self::connect) reaches whichever
    /// service launchd finds. [`privileged`](PeerConnectionBuilder::privileged) limits the lookup
    /// to launch daemons, which only root can install.
    /// [`peer_requirement`](PeerConnectionBuilder::peer_requirement) checks the signature of what
    /// the service sends, so the client can trust the replies it gets. Requests still reach a
    /// service that fails it, so a client that sends secrets to a launch agent should first get a
    /// reply that passes.
    ///
    /// # Examples
    ///
    #[cfg_attr(feature = "macos-12", doc = "```no_run")]
    #[cfg_attr(not(feature = "macos-12"), doc = "```ignore")]
    /// use xpc::connection::PeerConnection;
    ///
    /// let connection = PeerConnection::builder(c"com.example.echo")
    ///     .privileged()
    ///     .peer_requirement(c"anchor apple generic and certificate leaf[subject.OU] = \"TEAMID\"")
    ///     .connect(|_connection, message| println!("{message:?}"))?;
    /// # Ok::<(), std::io::Error>(())
    /// ```
    #[inline]
    pub fn builder<T>(name: &T) -> PeerConnectionBuilder<'_>
    where
        T: AsRef<CStr> + ?Sized,
    {
        PeerConnectionBuilder {
            name: name.as_ref(),
            privileged: false,
            #[cfg(feature = "macos-12")]
            requirement: None,
        }
    }

    /// Connects to the listener behind `endpoint`, calling `handler` on XPC's queue for each
    /// message or error. `handler` runs one event at a time. Each call makes a new connection.
    ///
    /// This corresponds to
    /// [`xpc_connection_create_from_endpoint`](libxpc_sys::xpc_connection_create_from_endpoint).
    ///
    /// # Aborts
    ///
    /// Aborts the process if `handler` panics.
    #[doc(alias = "xpc_connection_create_from_endpoint")]
    #[inline]
    pub fn connect_endpoint<F>(endpoint: &Endpoint, handler: F) -> Self
    where
        F: FnMut(&PeerConnection, Result<&Dictionary, Error>) + Send + 'static,
    {
        Self::start(InactiveConnection::from_endpoint(endpoint), handler)
    }

    /// Returns a builder for a connection to the listener behind `endpoint`, which can require the
    /// listener's process to meet a [`Requirement`].
    ///
    /// Any process can send an endpoint, and one that arrives in a message can lead to any
    /// listener. [`peer_requirement`](EndpointConnectionBuilder::peer_requirement) checks the
    /// signature of what the listener sends, as it does for a Mach service.
    ///
    /// # Examples
    ///
    #[cfg_attr(feature = "macos-12", doc = "```")]
    #[cfg_attr(not(feature = "macos-12"), doc = "```ignore")]
    /// use xpc::connection::{Listener, PeerConnection};
    ///
    /// let listener = Listener::anonymous(|_| {});
    /// let connection = PeerConnection::endpoint_builder(&listener.endpoint())
    ///     .peer_requirement(c"anchor apple generic and certificate leaf[subject.OU] = \"TEAMID\"")
    ///     .connect(|_connection, message| println!("{message:?}"))?;
    /// # Ok::<(), std::io::Error>(())
    /// ```
    #[inline]
    pub fn endpoint_builder(endpoint: &Endpoint) -> EndpointConnectionBuilder<'_> {
        EndpointConnectionBuilder {
            endpoint,
            #[cfg(feature = "macos-12")]
            requirement: None,
        }
    }

    pub(crate) fn start<F>(inactive: InactiveConnection, mut handler: F) -> Self
    where
        F: FnMut(&PeerConnection, Result<&Dictionary, Error>) + Send + 'static,
    {
        let closed = ClosedFlag::new();
        let conn = inactive.activate_with(|conn| {
            // libxpc drops the handler only after the connection is invalid, so this `PeerConnection`'s
            // cancel on drop changes nothing
            let handle = Self {
                conn,
                closed: closed.clone(),
                detached: false,
            };
            move |_: &Connection, event: Event<'_>| {
                if matches!(event, Event::Error(e) if e.kind() == ErrorKind::ConnectionInvalid) {
                    handle.close();
                }
                on_message(event, |message| handler(&handle, message));
            }
        });
        Self {
            conn,
            closed,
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
    /// The wait has no bound. libxpc avoids priority inversion while it waits, which
    /// [`send_message_with_reply_timeout`](Self::send_message_with_reply_timeout) gives up to bound
    /// the wait.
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

    /// Sends `dict` and blocks until the reply arrives or `timeout` passes.
    ///
    /// The timeout bounds the wait for the reply, counted from the call. Sending `dict` isn't
    /// interrupted, and a reply that arrives right at the deadline may still be returned.
    ///
    /// Timing out ends the wait, not the request. The peer may still receive `dict` and act on it,
    /// so retrying a request with side effects after a timeout can make it happen twice. The
    /// connection stays open, and the caller decides whether to cancel it. libxpc can't withdraw a
    /// reply handler, so it keeps a small one for each timed-out request until the reply arrives
    /// or the connection closes. A reply that arrives after the timeout is released.
    ///
    /// A zero timeout still sends `dict`, then returns without waiting, with a reply only if one
    /// is already there. A received message is
    /// copied before it's sent, as [`send_message_with_reply_sync`](Self::send_message_with_reply_sync)
    /// does, so it can still be answered.
    ///
    /// Unlike `send_message_with_reply_sync`, it can be called from a handler on this connection.
    /// If the reply handler can't run while that handler waits, the call times out instead of
    /// deadlocking, unless the timeout is [`Duration::MAX`]. In testing, libxpc has run reply
    /// handlers while the connection's handler waited, so the reply arrived.
    ///
    /// Unlike `send_message_with_reply_sync`, the wait doesn't avoid priority inversion, so that
    /// method remains the better choice when an unbounded wait is acceptable.
    ///
    /// # Errors
    ///
    /// Returns [`ReplyError::Connection`] with the error that kept the reply from arriving, as
    /// soon as it arrives, or [`ReplyError::TimedOut`] if `timeout` passes first.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use std::time::Duration;
    ///
    /// use xpc::{connection::PeerConnection, error::ReplyError, message::Dictionary};
    ///
    /// let connection = PeerConnection::connect(c"com.example.approver", |_, _| {});
    /// let request = Dictionary::builder().insert(c"action", c"delete").build();
    /// match connection.send_message_with_reply_timeout(&request, Duration::from_secs(8)) {
    ///     Ok(reply) => println!("{reply:?}"),
    ///     // The peer may still delete, so a retry must not assume it didn't
    ///     Err(ReplyError::TimedOut) => eprintln!("no answer yet"),
    ///     Err(e) => eprintln!("{e}"),
    /// }
    /// ```
    #[inline]
    pub fn send_message_with_reply_timeout<T>(
        &self,
        dict: T,
        timeout: Duration,
    ) -> Result<Retained<Dictionary>, ReplyError>
    where
        T: AsRef<Dictionary>,
    {
        timeout::send_with_reply_timeout(&self.conn, dict.as_ref(), timeout)
    }

    /// Calls `barrier` on XPC's queue once every message sent before it has gone out.
    ///
    /// Sending returns before a message leaves the process, so a process that exits right after
    /// sending can lose the message. A barrier tells it when the messages are gone. The barrier
    /// runs on the connection's queue, so it also waits for a handler call that is running on
    /// this connection to return. Messages go out only as fast as the receiver takes them, so the
    /// barrier also waits while the receiver holds back the connection, as a
    /// [`stream`](stream#backpressure) that falls behind does. A process that waits for a barrier
    /// before exiting should bound the wait with a timeout.
    ///
    /// On a cancelled or invalid connection, libxpc discards unsent messages and calls `barrier`
    /// anyway, so a call doesn't mean the messages went out.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use std::{sync::mpsc, time::Duration};
    ///
    /// use xpc::{connection::PeerConnection, message::Dictionary};
    ///
    /// let connection = PeerConnection::connect(c"com.example.log", |_, _| {});
    /// connection.send_message(Dictionary::builder().insert(c"event", c"exiting").build());
    ///
    /// let (sent, gone) = mpsc::channel();
    /// connection.send_barrier(move || _ = sent.send(()));
    /// if gone.recv_timeout(Duration::from_secs(5)).is_ok() {
    ///     // The message has left the process, so exiting now doesn't lose it
    /// }
    /// ```
    ///
    /// This corresponds to
    /// [`xpc_connection_send_barrier`](libxpc_sys::xpc_connection_send_barrier).
    ///
    /// # Aborts
    ///
    /// Aborts the process if `barrier` panics.
    #[doc(alias = "xpc_connection_send_barrier")]
    #[inline]
    pub fn send_barrier<F>(&self, barrier: F)
    where
        F: FnOnce() + Send + 'static,
    {
        self.conn.send_barrier(barrier);
    }

    /// Returns the name of the Mach service the connection was created for, or `None` for a
    /// connection that a listener received or that was made through an endpoint.
    ///
    /// It identifies the connection in logs, or in a handler that a process shares between
    /// connections to several services.
    ///
    /// This corresponds to [`xpc_connection_get_name`](libxpc_sys::xpc_connection_get_name).
    #[doc(alias = "xpc_connection_get_name")]
    #[must_use]
    #[inline]
    pub fn name(&self) -> Option<&CStr> {
        self.conn.name()
    }

    /// Returns a description of why the connection was invalidated, or `None` while it is valid.
    ///
    /// The [`ErrorKind::ConnectionInvalid`] error says only that the connection is gone. This says
    /// why, such as a service name launchd doesn't know, a cancel, or a peer that failed a
    /// code-signing check. It is meant for logs, and its wording can change between macOS
    /// releases.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use xpc::{connection::PeerConnection, error::ErrorKind};
    ///
    /// let _connection = PeerConnection::connect(c"com.example.echo", |connection, message| {
    ///     if let Err(e) = message
    ///         && e.kind() == ErrorKind::ConnectionInvalid
    ///     {
    ///         eprintln!("connection closed: {:?}", connection.invalidation_reason());
    ///     }
    /// });
    /// ```
    ///
    /// This corresponds to
    /// [`xpc_connection_copy_invalidation_reason`](libxpc_sys::xpc_connection_copy_invalidation_reason).
    #[cfg(feature = "macos-12")]
    #[doc(alias = "xpc_connection_copy_invalidation_reason")]
    #[must_use]
    #[inline]
    pub fn invalidation_reason(&self) -> Option<CString> {
        self.conn.invalidation_reason()
    }

    /// Cancels the connection. Its handler then receives a final
    /// [`ErrorKind::ConnectionInvalid`](crate::error::ErrorKind::ConnectionInvalid).
    ///
    /// This corresponds to [`xpc_connection_cancel`](libxpc_sys::xpc_connection_cancel).
    #[doc(alias = "xpc_connection_cancel")]
    #[inline]
    pub fn cancel(&self) {
        self.close();
        self.conn.cancel();
    }

    /// Leaves the connection open after the `PeerConnection` drops. The handler keeps running until the
    /// connection becomes invalid.
    #[inline]
    pub fn detach(mut self) {
        self.detached = true;
    }

    /// Returns a [`Sender`] for this connection, which a handler can keep after it returns.
    #[must_use]
    #[inline]
    pub fn sender(&self) -> Sender {
        Sender {
            conn: self.conn.clone(),
            closed: self.closed.clone(),
        }
    }

    /// Returns the PID of the peer, or `None` while the peer is unknown.
    ///
    /// The peer's identity suits logs and decisions about the user behind the peer, such as a
    /// daemon that acts only for the user who connected. A PID can name another process once the
    /// peer exits, and a user ID says nothing about the program, so use a [`Requirement`] to check
    /// which program the peer is.
    ///
    /// A connection a listener accepted knows its peer from the start, so
    /// [`IncomingConnection::euid`] and the rest can turn a client away before it activates. A
    /// connection from [`connect`](Self::connect) learns its peer from the first message the
    /// service sends, and one whose service never answers never learns it.
    ///
    /// This corresponds to [`xpc_connection_get_pid`](libxpc_sys::xpc_connection_get_pid).
    #[doc(alias = "xpc_connection_get_pid")]
    #[must_use]
    #[inline]
    pub fn pid(&self) -> Option<i32> {
        peer_pid(&self.conn)
    }

    /// Returns the effective user ID of the peer when the connection was made, or `None` while
    /// the peer is unknown, as for [`pid`](Self::pid).
    ///
    /// This corresponds to [`xpc_connection_get_euid`](libxpc_sys::xpc_connection_get_euid).
    #[doc(alias = "xpc_connection_get_euid")]
    #[must_use]
    #[inline]
    pub fn euid(&self) -> Option<u32> {
        self.peer(Connection::euid)
    }

    /// Returns the effective group ID of the peer when the connection was made, or `None` while
    /// the peer is unknown, as for [`pid`](Self::pid).
    ///
    /// This corresponds to [`xpc_connection_get_egid`](libxpc_sys::xpc_connection_get_egid).
    #[doc(alias = "xpc_connection_get_egid")]
    #[must_use]
    #[inline]
    pub fn egid(&self) -> Option<u32> {
        self.peer(Connection::egid)
    }

    /// Returns the audit session ID of the peer when the connection was made, or `None` while
    /// the peer is unknown, as for [`pid`](Self::pid).
    ///
    /// This corresponds to [`xpc_connection_get_asid`](libxpc_sys::xpc_connection_get_asid).
    #[doc(alias = "xpc_connection_get_asid")]
    #[must_use]
    #[inline]
    pub fn asid(&self) -> Option<i32> {
        self.peer(Connection::asid)
    }

    #[inline]
    fn peer<T>(&self, credential: impl FnOnce(&Connection) -> T) -> Option<T> {
        peer(&self.conn, credential)
    }

    #[inline]
    fn close(&self) {
        self.closed.set();
    }
}

impl Drop for PeerConnection {
    #[inline]
    fn drop(&mut self) {
        if !self.detached {
            self.cancel();
        }
    }
}

/// A handle that sends on a connection without owning it.
///
/// A `Sender` doesn't keep its connection open. The connection closes once its [`PeerConnection`]
/// is cancelled or dropped without being [detached](PeerConnection::detach), or once it becomes
/// invalid. After that, [`send_message`](Self::send_message) returns
/// [`ConnectionInvalid`](crate::error::ErrorKind::ConnectionInvalid) without sending. The reply
/// variants skip that check, and libxpc answers them with `ConnectionInvalid`. Dropping a `Sender`
/// leaves the connection open.
///
/// Two senders are equal when they send on the same connection, so a set of senders can drop one
/// from inside that connection's handler.
///
/// A `Sender` holds a reference to its connection object. One stored in state that the
/// connection's own handler holds forms a reference cycle, which ends when the connection
/// becomes invalid and libxpc releases the handler.
///
/// # Examples
///
/// ```no_run
/// use std::{collections::HashSet, sync::{Arc, Mutex}};
///
/// use xpc::{connection::{Listener, Sender}, error::ErrorKind};
///
/// let watchers = Arc::new(Mutex::new(HashSet::<Sender>::new()));
/// let _listener = Listener::listen(c"com.example.counter", move |incoming| {
///     let Ok(incoming) = incoming else { return };
///     let watchers = Arc::clone(&watchers);
///     incoming
///         .activate(move |connection, message| match message {
///             Ok(_) => _ = watchers.lock().unwrap().insert(connection.sender()),
///             Err(e) if e.kind() == ErrorKind::ConnectionInvalid => {
///                 watchers.lock().unwrap().remove(&connection.sender());
///             }
///             Err(_) => {}
///         })
///         .detach();
/// });
/// ```
#[derive(Clone)]
pub struct Sender {
    conn: Retained<Connection>,
    closed: ClosedFlag,
}

impl Sender {
    /// Sends `dict`, as [`PeerConnection::send_message`] does.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::ConnectionInvalid`] without sending once the connection is closed.
    /// `Ok` means libxpc took the message, not that it arrived. The connection can still close
    /// before it goes out.
    ///
    /// # Aborts
    ///
    /// Aborts the process if `dict` is a request received on another connection that still awaits
    /// its reply.
    #[doc(alias = "xpc_connection_send_message")]
    #[inline]
    pub fn send_message<T>(&self, dict: T) -> Result<(), Error>
    where
        T: AsRef<Dictionary>,
    {
        if self.closed.is_set() {
            return Err(Error::connection_invalid());
        }
        self.conn.send_message(dict);
        Ok(())
    }

    /// Sends `dict` and calls `handler` with the reply, as
    /// [`PeerConnection::send_message_with_reply`] does. Once the connection is closed, `handler`
    /// gets [`ErrorKind::ConnectionInvalid`].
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

    /// Sends `dict` and blocks until the reply arrives, as
    /// [`PeerConnection::send_message_with_reply_sync`] does.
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

    /// Sends `dict` and blocks until the reply arrives or `timeout` passes, as
    /// [`PeerConnection::send_message_with_reply_timeout`] does.
    ///
    /// # Errors
    ///
    /// Returns [`ReplyError::Connection`] with the error that kept the reply from arriving, as
    /// soon as it arrives, or [`ReplyError::TimedOut`] if `timeout` passes first.
    #[inline]
    pub fn send_message_with_reply_timeout<T>(
        &self,
        dict: T,
        timeout: Duration,
    ) -> Result<Retained<Dictionary>, ReplyError>
    where
        T: AsRef<Dictionary>,
    {
        timeout::send_with_reply_timeout(&self.conn, dict.as_ref(), timeout)
    }

    /// Calls `barrier` once every message sent before it has gone out, as
    /// [`PeerConnection::send_barrier`] does.
    #[doc(alias = "xpc_connection_send_barrier")]
    #[inline]
    pub fn send_barrier<F>(&self, barrier: F)
    where
        F: FnOnce() + Send + 'static,
    {
        self.conn.send_barrier(barrier);
    }
}

impl PartialEq for Sender {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.conn.as_ptr() == other.conn.as_ptr()
    }
}

impl Eq for Sender {}

impl Hash for Sender {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.conn.as_ptr().hash(state);
    }
}

/// A listener on a Mach service, or an anonymous one that clients reach through its endpoint.
///
/// Dropping it stops listening.
#[must_use = "dropping a `Listener` cancels it"]
pub struct Listener {
    conn: ListenerConnection,
}

impl Listener {
    /// Listens on the Mach service `name`, calling `handler` on XPC's queue for each connecting
    /// client or error. `handler` runs one event at a time, though the handlers of the clients it
    /// accepts run in parallel with it and with each other. The process's launchd plist must list
    /// `name` under `MachServices`.
    ///
    /// It never fails. If the plist doesn't list `name`, `handler` gets
    /// [`ConnectionInvalid`](crate::error::ErrorKind::ConnectionInvalid) at once.
    ///
    /// This corresponds to
    /// [`xpc_connection_create_mach_service`](libxpc_sys::xpc_connection_create_mach_service) with
    /// [`XPC_CONNECTION_MACH_SERVICE_LISTENER`](libxpc_sys::XPC_CONNECTION_MACH_SERVICE_LISTENER).
    ///
    /// # Aborts
    ///
    /// Aborts the process if `handler` panics.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use xpc::connection::Listener;
    ///
    /// let _listener = Listener::listen(c"com.example.echo", |incoming| {
    ///     let incoming = match incoming {
    ///         Ok(incoming) => incoming,
    ///         Err(error) => {
    ///             eprintln!("the listener failed: {error}");
    ///             return;
    ///         }
    ///     };
    ///     incoming
    ///         .activate(|connection, message| {
    ///             if let Ok(message) = message {
    ///                 connection.send_message(message);
    ///             }
    ///         })
    ///         .detach();
    /// });
    /// loop {
    ///     std::thread::park();
    /// }
    /// ```
    #[doc(alias = "xpc_connection_create_mach_service")]
    #[inline]
    pub fn listen<T, F>(name: T, handler: F) -> Self
    where
        T: AsRef<CStr>,
        F: FnMut(Result<IncomingConnection, Error>) + Send + 'static,
    {
        Self::start(InactiveListener::mach_service(name), handler)
    }

    /// Returns a builder for a listener on the Mach service `name`, which can require each client
    /// to meet a [`Requirement`].
    ///
    /// Any process that can look up the name can connect. A service that should answer only its
    /// own programs, such as the app that installs it, sets a
    /// [`peer_requirement`](ListenerBuilder::peer_requirement) that names their signature, and
    /// libxpc turns everyone else away before the handler runs.
    ///
    /// # Examples
    ///
    #[cfg_attr(feature = "macos-14-4", doc = "```no_run")]
    #[cfg_attr(not(feature = "macos-14-4"), doc = "```ignore")]
    /// use xpc::connection::{Listener, Requirement};
    ///
    /// // Only apps signed by this service's own team
    /// let _listener = Listener::builder(c"com.example.echo")
    ///     .peer_requirement(Requirement::team_identity(None))
    ///     .listen(|incoming| {
    ///         let Ok(incoming) = incoming else { return };
    ///         incoming.activate(|_connection, message| println!("{message:?}")).detach();
    ///     })?;
    /// # Ok::<(), std::io::Error>(())
    /// ```
    #[inline]
    pub fn builder<T>(name: &T) -> ListenerBuilder<'_>
    where
        T: AsRef<CStr> + ?Sized,
    {
        ListenerBuilder {
            name: Some(name.as_ref()),
            #[cfg(feature = "macos-12")]
            requirement: None,
        }
    }

    /// Returns a builder for an anonymous listener, which can require each client to meet a
    /// [`Requirement`], as [`builder`](Self::builder) does for a Mach service.
    ///
    /// Any process that holds the listener's endpoint can connect, including one that got it
    /// passed on from the process it was sent to.
    ///
    /// # Examples
    ///
    #[cfg_attr(feature = "macos-12", doc = "```")]
    #[cfg_attr(not(feature = "macos-12"), doc = "```ignore")]
    /// use xpc::connection::Listener;
    ///
    /// let listener = Listener::anonymous_builder()
    ///     .peer_requirement(c"anchor apple generic and certificate leaf[subject.OU] = \"TEAMID\"")
    ///     .listen(|incoming| {
    ///         let Ok(incoming) = incoming else { return };
    ///         incoming.activate(|_connection, message| println!("{message:?}")).detach();
    ///     })?;
    /// let _endpoint = listener.endpoint();
    /// # Ok::<(), std::io::Error>(())
    /// ```
    #[inline]
    pub fn anonymous_builder() -> ListenerBuilder<'static> {
        ListenerBuilder {
            name: None,
            #[cfg(feature = "macos-12")]
            requirement: None,
        }
    }

    /// Listens without a name, calling `handler` on XPC's queue for each connecting client or
    /// error. `handler` runs one event at a time, though the handlers of the clients it accepts run
    /// in parallel with it and with each other. Clients connect through the listener's
    /// [`endpoint`](Self::endpoint), which a message can carry to another process.
    ///
    /// Dropping the listener invalidates the connections it accepted, and their handlers get a
    /// final [`ErrorKind::ConnectionInvalid`]. Their clients get
    /// [`ErrorKind::ConnectionInterrupted`]. A client's next request, or one on a new connection
    /// through the endpoint, fails with [`ErrorKind::ConnectionInvalid`], which closes that
    /// connection.
    ///
    /// This corresponds to [`xpc_connection_create`](libxpc_sys::xpc_connection_create) with a
    /// null name.
    ///
    /// # Aborts
    ///
    /// Aborts the process if `handler` panics.
    ///
    /// # Examples
    ///
    /// ```
    /// use xpc::connection::{Listener, PeerConnection};
    ///
    /// let listener = Listener::anonymous(|incoming| {
    ///     let Ok(incoming) = incoming else { return };
    ///     incoming
    ///         .activate(|connection, message| {
    ///             if let Ok(request) = message {
    ///                 connection.send_message(request);
    ///             }
    ///         })
    ///         .detach();
    /// });
    ///
    /// let (tx, rx) = std::sync::mpsc::channel();
    /// let client = PeerConnection::connect_endpoint(&listener.endpoint(), move |_, message| {
    ///     let _ = tx.send(message.map(|echo| echo.get_as::<i64>(c"n")));
    /// });
    /// client.send_message(xpc::message::Dictionary::builder().insert(c"n", 7).build());
    /// assert_eq!(rx.recv().unwrap()?, Some(7));
    /// # Ok::<(), xpc::error::Error>(())
    /// ```
    #[doc(alias = "xpc_connection_create")]
    #[inline]
    pub fn anonymous<F>(handler: F) -> Self
    where
        F: FnMut(Result<IncomingConnection, Error>) + Send + 'static,
    {
        Self::start(InactiveListener::anonymous(), handler)
    }

    /// Returns an endpoint that clients connect to this listener through. A message can carry it
    /// to another process.
    ///
    /// This corresponds to [`xpc_endpoint_create`](libxpc_sys::xpc_endpoint_create).
    #[doc(alias = "xpc_endpoint_create")]
    #[must_use]
    #[inline]
    pub fn endpoint(&self) -> Retained<Endpoint> {
        self.conn.endpoint()
    }

    /// Returns the name of the Mach service the listener listens on, or `None` for an anonymous
    /// listener.
    ///
    /// This corresponds to [`xpc_connection_get_name`](libxpc_sys::xpc_connection_get_name).
    #[doc(alias = "xpc_connection_get_name")]
    #[must_use]
    #[inline]
    pub fn name(&self) -> Option<&CStr> {
        self.conn.name()
    }

    /// Returns a description of why the listener was invalidated, or `None` while it is valid, as
    /// [`PeerConnection::invalidation_reason`] does. Read it once the handler gets
    /// [`ErrorKind::ConnectionInvalid`], for example to log that the launchd plist doesn't list the
    /// name.
    ///
    /// This corresponds to
    /// [`xpc_connection_copy_invalidation_reason`](libxpc_sys::xpc_connection_copy_invalidation_reason).
    #[cfg(feature = "macos-12")]
    #[doc(alias = "xpc_connection_copy_invalidation_reason")]
    #[must_use]
    #[inline]
    pub fn invalidation_reason(&self) -> Option<CString> {
        self.conn.invalidation_reason()
    }

    pub(crate) fn start<F>(inactive: InactiveListener, mut handler: F) -> Self
    where
        F: FnMut(Result<IncomingConnection, Error>) + Send + 'static,
    {
        let conn = inactive.activate(move |_, event| on_incoming(event, &mut handler));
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
/// [`IncomingConnection::activate`] accepts it, and dropping it rejects it. Dropping the
/// [`PeerConnection`] that `activate` returns cancels the client too.
pub struct IncomingConnection {
    inactive: InactiveConnection,
}

impl IncomingConnection {
    /// Accepts the client, calling `handler` on XPC's queue for each message or error. `handler`
    /// runs one event at a time, in parallel with other clients' handlers.
    ///
    /// The returned [`PeerConnection`] owns the client's connection, and dropping it cancels the
    /// client. A listener's handler usually returns long before the client is done, so keep the
    /// `PeerConnection`, or call [`detach`](PeerConnection::detach) so the connection lives until
    /// the client closes it. `let _ = incoming.activate(…)` drops it at once. `handler` then never
    /// runs, and the client's messages fail with
    /// [`ConnectionInterrupted`](crate::error::ErrorKind::ConnectionInterrupted).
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
        F: FnMut(&PeerConnection, Result<&Dictionary, Error>) + Send + 'static,
    {
        PeerConnection::start(self.inactive, handler)
    }

    /// Returns the PID of the client, as [`PeerConnection::pid`] does.
    ///
    /// The client is known before it activates, so a listener can check it and drop the
    /// `IncomingConnection` to turn the client away.
    ///
    /// ```no_run
    /// use xpc::connection::Listener;
    ///
    /// let _listener = Listener::listen(c"com.example.helper", |incoming| {
    ///     let Ok(incoming) = incoming else { return };
    ///     if incoming.euid() != Some(0) {
    ///         return;
    ///     }
    ///     incoming
    ///         .activate(|_connection, message| println!("request from root: {message:?}"))
    ///         .detach();
    /// });
    /// ```
    ///
    /// This corresponds to [`xpc_connection_get_pid`](libxpc_sys::xpc_connection_get_pid).
    #[doc(alias = "xpc_connection_get_pid")]
    #[must_use]
    #[inline]
    pub fn pid(&self) -> Option<i32> {
        peer_pid(self.inactive.connection())
    }

    /// Returns the effective user ID of the client when it connected, as
    /// [`PeerConnection::euid`] does.
    ///
    /// This corresponds to [`xpc_connection_get_euid`](libxpc_sys::xpc_connection_get_euid).
    #[doc(alias = "xpc_connection_get_euid")]
    #[must_use]
    #[inline]
    pub fn euid(&self) -> Option<u32> {
        peer(self.inactive.connection(), Connection::euid)
    }

    /// Returns the effective group ID of the client when it connected, as
    /// [`PeerConnection::egid`] does.
    ///
    /// This corresponds to [`xpc_connection_get_egid`](libxpc_sys::xpc_connection_get_egid).
    #[doc(alias = "xpc_connection_get_egid")]
    #[must_use]
    #[inline]
    pub fn egid(&self) -> Option<u32> {
        peer(self.inactive.connection(), Connection::egid)
    }

    /// Returns the audit session ID of the client when it connected, as
    /// [`PeerConnection::asid`] does.
    ///
    /// This corresponds to [`xpc_connection_get_asid`](libxpc_sys::xpc_connection_get_asid).
    #[doc(alias = "xpc_connection_get_asid")]
    #[must_use]
    #[inline]
    pub fn asid(&self) -> Option<i32> {
        peer(self.inactive.connection(), Connection::asid)
    }
}

/// Returns the PID of the peer on `conn`. libxpc reports PID 0, which no peer process can have,
/// until it knows the peer.
#[inline]
fn peer_pid(conn: &Connection) -> Option<i32> {
    Some(conn.pid()).filter(|&pid| pid != 0)
}

/// Reads a credential of the peer on `conn`. The credentials mean nothing until libxpc knows the
/// peer, and an euid of 0 would read as root.
#[inline]
fn peer<T>(conn: &Connection, credential: impl FnOnce(&Connection) -> T) -> Option<T> {
    peer_pid(conn).map(|_| credential(conn))
}

/// A builder for a [`PeerConnection`] to a Mach service, from [`PeerConnection::builder`].
#[derive(Clone, Copy, Debug)]
#[must_use = "a builder does nothing until it connects"]
pub struct PeerConnectionBuilder<'a> {
    name: &'a CStr,
    privileged: bool,
    #[cfg(feature = "macos-12")]
    requirement: Option<Requirement<'a>>,
}

#[cfg(feature = "macos-12")]
impl<'a> PeerConnectionBuilder<'a> {
    /// Requires the service to meet `requirement`, such as a code-signing requirement or the team
    /// that signed it. [`Requirement`] lists the kinds, and a `&CStr` converts into a code-signing
    /// requirement.
    ///
    /// libxpc checks every message the service sends. A failing reply arrives as an
    /// [`ErrorKind::PeerCodeSigningRequirement`] error in its place, and a failing message without
    /// a reply arrives as that error in the handler. Messages the client sends still reach a
    /// service that fails the requirement.
    ///
    /// A connection holds one requirement, so a second call replaces the first.
    #[doc(alias = "xpc_connection_set_peer_code_signing_requirement")]
    #[inline]
    pub fn peer_requirement<R>(mut self, requirement: R) -> Self
    where
        R: Into<Requirement<'a>>,
    {
        self.requirement = Some(requirement.into());
        self
    }
}

impl PeerConnectionBuilder<'_> {
    /// Connects only to a service in the system domain, such as a launch daemon, so a user's own
    /// agent can't stand in for it.
    ///
    /// This corresponds to
    /// [`XPC_CONNECTION_MACH_SERVICE_PRIVILEGED`](libxpc_sys::XPC_CONNECTION_MACH_SERVICE_PRIVILEGED).
    #[doc(alias = "XPC_CONNECTION_MACH_SERVICE_PRIVILEGED")]
    #[inline]
    pub fn privileged(mut self) -> Self {
        self.privileged = true;
        self
    }

    /// Connects, calling `handler` on XPC's queue for each message or error, as
    /// [`PeerConnection::connect`] does.
    ///
    /// This corresponds to
    /// [`xpc_connection_create_mach_service`](libxpc_sys::xpc_connection_create_mach_service).
    ///
    /// # Errors
    ///
    /// Returns an [`io::ErrorKind::InvalidInput`] error when libxpc rejects the requirement, such as
    /// a code-signing requirement it can't parse, or a [`Requirement`] that needs a code signature
    /// in an unsigned process.
    ///
    /// # Aborts
    ///
    /// Aborts the process if `handler` panics.
    #[doc(alias = "xpc_connection_create_mach_service")]
    #[inline]
    pub fn connect<F>(self, handler: F) -> io::Result<PeerConnection>
    where
        F: FnMut(&PeerConnection, Result<&Dictionary, Error>) + Send + 'static,
    {
        let inactive = if self.privileged {
            InactiveConnection::privileged_mach_service(self.name)
        } else {
            InactiveConnection::mach_service(self.name)
        };
        #[cfg(feature = "macos-12")]
        let inactive = inactive.require(self.requirement.map(|r| r.0))?;
        Ok(PeerConnection::start(inactive, handler))
    }
}

/// A builder for a [`PeerConnection`] through an endpoint, from
/// [`PeerConnection::endpoint_builder`].
#[derive(Clone, Copy, Debug)]
#[must_use = "a builder does nothing until it connects"]
pub struct EndpointConnectionBuilder<'a> {
    endpoint: &'a Endpoint,
    #[cfg(feature = "macos-12")]
    requirement: Option<Requirement<'a>>,
}

#[cfg(feature = "macos-12")]
impl<'a> EndpointConnectionBuilder<'a> {
    /// Requires the listener's process to meet `requirement`, as
    /// [`PeerConnectionBuilder::peer_requirement`] does for a service.
    #[doc(alias = "xpc_connection_set_peer_code_signing_requirement")]
    #[inline]
    pub fn peer_requirement<R>(mut self, requirement: R) -> Self
    where
        R: Into<Requirement<'a>>,
    {
        self.requirement = Some(requirement.into());
        self
    }
}

impl EndpointConnectionBuilder<'_> {
    /// Connects, calling `handler` on XPC's queue for each message or error, as
    /// [`PeerConnection::connect_endpoint`] does.
    ///
    /// This corresponds to
    /// [`xpc_connection_create_from_endpoint`](libxpc_sys::xpc_connection_create_from_endpoint).
    ///
    /// # Errors
    ///
    /// Returns an [`io::ErrorKind::InvalidInput`] error when libxpc rejects the requirement, such as
    /// a code-signing requirement it can't parse, or a [`Requirement`] that needs a code signature
    /// in an unsigned process.
    ///
    /// # Aborts
    ///
    /// Aborts the process if `handler` panics.
    #[doc(alias = "xpc_connection_create_from_endpoint")]
    #[inline]
    pub fn connect<F>(self, handler: F) -> io::Result<PeerConnection>
    where
        F: FnMut(&PeerConnection, Result<&Dictionary, Error>) + Send + 'static,
    {
        let inactive = InactiveConnection::from_endpoint(self.endpoint);
        #[cfg(feature = "macos-12")]
        let inactive = inactive.require(self.requirement.map(|r| r.0))?;
        Ok(PeerConnection::start(inactive, handler))
    }
}

/// A builder for a [`Listener`], from [`Listener::builder`] for a Mach service or
/// [`Listener::anonymous_builder`].
#[derive(Clone, Copy, Debug)]
#[must_use = "a builder does nothing until it listens"]
pub struct ListenerBuilder<'a> {
    /// The Mach service name, or `None` for an anonymous listener.
    name: Option<&'a CStr>,
    #[cfg(feature = "macos-12")]
    requirement: Option<Requirement<'a>>,
}

#[cfg(feature = "macos-12")]
impl<'a> ListenerBuilder<'a> {
    /// Requires every client to meet `requirement`. [`Requirement`] lists the kinds, and a
    /// `&CStr` converts into a code-signing requirement.
    ///
    /// The handler never sees a client that fails it. libxpc drops that client's messages, and
    /// the client's requests fail with
    /// [`ErrorKind::ConnectionInterrupted`](crate::error::ErrorKind::ConnectionInterrupted).
    ///
    /// A listener holds one requirement, so a second call replaces the first.
    #[doc(alias = "xpc_connection_set_peer_code_signing_requirement")]
    #[inline]
    pub fn peer_requirement<R>(mut self, requirement: R) -> Self
    where
        R: Into<Requirement<'a>>,
    {
        self.requirement = Some(requirement.into());
        self
    }
}

impl ListenerBuilder<'_> {
    /// Listens, calling `handler` on XPC's queue for each connecting client or error, as
    /// [`Listener::listen`] or [`Listener::anonymous`] does.
    ///
    /// This corresponds to
    /// [`xpc_connection_create_mach_service`](libxpc_sys::xpc_connection_create_mach_service) with
    /// [`XPC_CONNECTION_MACH_SERVICE_LISTENER`](libxpc_sys::XPC_CONNECTION_MACH_SERVICE_LISTENER),
    /// or to [`xpc_connection_create`](libxpc_sys::xpc_connection_create) for an anonymous
    /// listener.
    ///
    /// # Errors
    ///
    /// Returns an [`io::ErrorKind::InvalidInput`] error when libxpc rejects the requirement, such as
    /// a code-signing requirement it can't parse, or a [`Requirement`] that needs a code signature
    /// in an unsigned process.
    ///
    /// # Aborts
    ///
    /// Aborts the process if `handler` panics.
    #[doc(alias = "xpc_connection_create_mach_service")]
    #[inline]
    pub fn listen<F>(self, handler: F) -> io::Result<Listener>
    where
        F: FnMut(Result<IncomingConnection, Error>) + Send + 'static,
    {
        Ok(Listener::start(self.inactive()?, handler))
    }

    /// Returns the listener unactivated, with its requirement set. The stream layer activates it
    /// with a handler that can suspend it, which [`listen`](Self::listen) doesn't allow.
    #[cfg_attr(
        not(feature = "macos-12"),
        expect(
            clippy::unnecessary_wraps,
            reason = "only setting a requirement can fail"
        )
    )]
    #[inline]
    pub(crate) fn inactive(self) -> io::Result<InactiveListener> {
        let inactive = self
            .name
            .map_or_else(InactiveListener::anonymous, InactiveListener::mach_service);
        #[cfg(feature = "macos-12")]
        let inactive = inactive.require(self.requirement.map(|r| r.0))?;
        Ok(inactive)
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

impl fmt::Debug for Sender {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Sender")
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

#[cfg(feature = "macos-14-4")]
mod entitlement;
#[cfg(feature = "macos-14-4")]
mod lightweight;
#[cfg(feature = "macos-12")]
mod requirement;
#[cfg(feature = "stream")]
pub mod stream;
mod timeout;

#[cfg(feature = "macos-14-4")]
pub use entitlement::EntitlementValue;
#[cfg(feature = "macos-14-4")]
pub use lightweight::{
    Condition, EntitlementCheck, EntitlementQuery, EntitlementType, LightweightRequirement,
    LightweightRequirementBuilder, LightweightRequirementError, ValidationCategory,
};
#[cfg(feature = "macos-12")]
pub use requirement::Requirement;
#[cfg(test)]
mod tests;
