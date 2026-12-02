//! Connections as async streams, with the same names as the callback types in
//! [`connection`](super).
//!
//! ```no_run
//! # async fn run() -> Result<(), xpc::error::Error> {
//! use xpc::{connection::stream::PeerConnection, message::Dictionary};
//!
//! let connection = PeerConnection::connect(c"com.example.echo");
//! let request = Dictionary::builder().insert_string(c"hello", c"hi").build();
//! let reply = connection.send_message_with_reply(request).await?;
//! println!("{reply:?}");
//! # Ok(()) }
//! ```
//!
//! A service serves each client in its own future, so one client's stream doesn't hold up the
//! rest. [`for_each_concurrent`] runs them all in one task, which needs no runtime. Work that keeps
//! the CPU busy belongs in a spawned task.
//!
//! [`for_each_concurrent`]: https://docs.rs/futures/latest/futures/stream/trait.StreamExt.html#method.for_each_concurrent
//!
//! ```no_run
//! # async fn run() {
//! use futures::StreamExt;
//! use xpc::connection::stream::Listener;
//!
//! Listener::listen(c"com.example.echo")
//!     .for_each_concurrent(None, |connection| async move {
//!         let Ok(mut connection) = connection else { return };
//!         while let Some(Ok(request)) = connection.next().await {
//!             match request.create_reply() {
//!                 Some(reply) => reply.insert(c"echo", &request).send(),
//!                 None => connection.send_message(&request),
//!             }
//!         }
//!     })
//!     .await;
//! # }
//! ```

#![forbid(unsafe_code)]

use std::{
    ffi::{CStr, CString},
    future::Future,
    io,
    pin::Pin,
    task::{Context, Poll},
};

use futures_channel::{
    mpsc::{UnboundedReceiver, unbounded},
    oneshot,
};
use futures_core::Stream;

use crate::{
    connection::{self, IncomingConnection},
    error::Error,
    low_level::{InactiveConnection, InactiveListener},
    message::{Dictionary, Endpoint},
    rc::Retained,
};

type Item = Result<Retained<Dictionary>, Error>;
type Incoming = Result<PeerConnection, Error>;

/// An XPC connection as an async stream of messages.
///
/// It yields each message the other side sends, or an error. Replies go to the [`Reply`] of their
/// request. Dropping it cancels the connection.
///
/// An [`ErrorKind::ConnectionInterrupted`](crate::error::ErrorKind::ConnectionInterrupted) means
/// the other side went away, but the stream stays open. The next send can reach a relaunched
/// service, or fail. An
/// [`ErrorKind::ConnectionInvalid`](crate::error::ErrorKind::ConnectionInvalid) is always the last
/// item, and the stream ends after it. A loop on `Some(item)` rather than `Some(Ok(item))` keeps
/// reading past an interruption.
#[derive(Debug)]
pub struct PeerConnection {
    connection: connection::PeerConnection,
    messages: UnboundedReceiver<Item>,
}

/// A handle that sends on a connection without owning it.
///
/// A task that reads a [`PeerConnection`] can hand senders to other tasks, which send while it
/// reads. As with [`connection::Sender`], a closed connection fails each send.
/// [`send_message`](Self::send_message) returns
/// [`ConnectionInvalid`](crate::error::ErrorKind::ConnectionInvalid), and a [`Reply`] resolves to
/// it. Two senders are equal when they send on the same connection.
///
/// # Examples
///
/// ```no_run
/// # async fn run() {
/// use futures::StreamExt;
/// use xpc::{connection::stream::PeerConnection, message::Dictionary};
///
/// let mut connection = PeerConnection::connect(c"com.example.counter");
/// let sender = connection.sender();
/// let reader = async move {
///     while let Some(message) = connection.next().await {
///         println!("{message:?}");
///     }
/// };
/// let request = Dictionary::builder().insert_string(c"op", c"watch").build();
/// let _ = sender.send_message_with_reply(request).await;
/// reader.await;
/// # }
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Sender {
    sender: connection::Sender,
}

/// A future for the reply to a message.
///
/// It resolves to the reply, or to the error that kept it from arriving.
#[derive(Debug)]
#[must_use = "dropping a `Reply` discards the reply"]
pub struct Reply {
    reply: oneshot::Receiver<Item>,
}

/// A future that resolves once no message sent before its barrier is still waiting to go out.
///
/// Await it before exiting, or before work that must follow the messages, since sending returns
/// before a message leaves the process.
///
/// ```no_run
/// # async fn run() {
/// use xpc::{connection::stream::PeerConnection, message::Dictionary};
///
/// let connection = PeerConnection::connect(c"com.example.log");
/// connection.send_message(Dictionary::builder().insert_string(c"event", c"exiting").build());
/// connection.send_barrier().await;
/// // The message has left the process, so exiting now doesn't lose it
/// # }
/// ```
///
/// The messages went out, or the connection was cancelled or became invalid and libxpc discarded
/// them, so resolving doesn't mean they were sent. It also resolves if libxpc drops the barrier
/// without running it.
#[derive(Debug)]
#[must_use = "dropping a `Barrier` discards the barrier's completion"]
pub struct Barrier {
    done: oneshot::Receiver<()>,
}

/// A listener on a Mach service, or an anonymous one, as an async stream of peer connections.
///
/// It yields each client that connects, or an error from the listener itself. An
/// [`ErrorKind::ConnectionInvalid`](crate::error::ErrorKind::ConnectionInvalid) is always the last
/// item, for example when the process's launchd plist doesn't list the name, and the stream ends
/// after it. Dropping it stops listening.
#[derive(Debug)]
pub struct Listener {
    inner: connection::Listener,
    connections: UnboundedReceiver<Incoming>,
}

impl PeerConnection {
    /// Connects to the Mach service `name`.
    ///
    /// It never fails, and returns before libxpc looks up `name`. If no service has that name, the
    /// stream yields [`ConnectionInvalid`](crate::error::ErrorKind::ConnectionInvalid) soon after,
    /// and every send fails with it. A request whose reply arrives shows the service is there.
    ///
    /// This corresponds to
    /// [`xpc_connection_create_mach_service`](libxpc_sys::xpc_connection_create_mach_service).
    #[doc(alias = "xpc_connection_create_mach_service")]
    #[inline]
    pub fn connect<T>(name: T) -> Self
    where
        T: AsRef<CStr>,
    {
        Self::start(InactiveConnection::mach_service(name))
    }

    /// Returns a builder for a connection to the Mach service `name`, which can require the
    /// service to run in the system domain or to satisfy a code-signing requirement, as
    /// [`connection::PeerConnection::builder`] does.
    #[inline]
    pub fn builder<T>(name: &T) -> PeerConnectionBuilder<'_>
    where
        T: AsRef<CStr> + ?Sized,
    {
        PeerConnectionBuilder {
            builder: connection::PeerConnection::builder(name),
        }
    }

    /// Connects to the listener behind `endpoint`. Each call makes a new connection.
    ///
    /// This corresponds to
    /// [`xpc_connection_create_from_endpoint`](libxpc_sys::xpc_connection_create_from_endpoint).
    #[doc(alias = "xpc_connection_create_from_endpoint")]
    #[must_use]
    #[inline]
    pub fn connect_endpoint(endpoint: &Endpoint) -> Self {
        Self::start(InactiveConnection::from_endpoint(endpoint))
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
        self.connection.send_message(dict);
    }

    /// Sends `dict` and returns a future for its reply. The message goes out before this returns.
    ///
    /// This corresponds to
    /// [`xpc_connection_send_message_with_reply`](libxpc_sys::xpc_connection_send_message_with_reply).
    ///
    /// # Aborts
    ///
    /// Aborts the process if `dict` is a request received on another connection that still awaits
    /// its reply.
    #[doc(alias = "xpc_connection_send_message_with_reply")]
    pub fn send_message_with_reply<T>(&self, dict: T) -> Reply
    where
        T: AsRef<Dictionary>,
    {
        let (handler, reply) = reply();
        self.connection.send_message_with_reply(dict, handler);
        reply
    }

    /// Issues a barrier and returns a future that resolves once every message sent before it has
    /// gone out, as described on [`Barrier`]. The barrier is issued before this returns.
    ///
    /// This corresponds to
    /// [`xpc_connection_send_barrier`](libxpc_sys::xpc_connection_send_barrier).
    #[doc(alias = "xpc_connection_send_barrier")]
    pub fn send_barrier(&self) -> Barrier {
        let (handler, done) = barrier();
        self.connection.send_barrier(handler);
        done
    }

    /// Returns the name of the Mach service the connection was created for, or `None` for a
    /// connection that a [`Listener`] yielded. It identifies the connection in logs.
    ///
    /// This corresponds to [`xpc_connection_get_name`](libxpc_sys::xpc_connection_get_name).
    #[doc(alias = "xpc_connection_get_name")]
    #[must_use]
    #[inline]
    pub fn name(&self) -> Option<&CStr> {
        self.connection.name()
    }

    /// Returns a description of why the connection was invalidated, or `None` while it is valid,
    /// as [`connection::PeerConnection::invalidation_reason`] does. Read it once the stream yields
    /// [`ErrorKind::ConnectionInvalid`](crate::error::ErrorKind::ConnectionInvalid), to log why
    /// the connection closed.
    ///
    /// This corresponds to
    /// [`xpc_connection_copy_invalidation_reason`](libxpc_sys::xpc_connection_copy_invalidation_reason).
    #[doc(alias = "xpc_connection_copy_invalidation_reason")]
    #[must_use]
    #[inline]
    pub fn invalidation_reason(&self) -> Option<CString> {
        self.connection.invalidation_reason()
    }

    /// Returns a [`Sender`] for this connection, which other tasks can send on while one task
    /// reads the messages.
    #[must_use]
    #[inline]
    pub fn sender(&self) -> Sender {
        Sender {
            sender: self.connection.sender(),
        }
    }

    /// Returns the PID of the peer, or `None` while the peer is unknown, as
    /// [`connection::PeerConnection::pid`] does.
    ///
    /// This corresponds to [`xpc_connection_get_pid`](libxpc_sys::xpc_connection_get_pid).
    #[doc(alias = "xpc_connection_get_pid")]
    #[must_use]
    #[inline]
    pub fn pid(&self) -> Option<i32> {
        self.connection.pid()
    }

    /// Returns the effective user ID of the peer, or `None` while the peer is unknown, as
    /// [`connection::PeerConnection::euid`] does.
    ///
    /// This corresponds to [`xpc_connection_get_euid`](libxpc_sys::xpc_connection_get_euid).
    #[doc(alias = "xpc_connection_get_euid")]
    #[must_use]
    #[inline]
    pub fn euid(&self) -> Option<u32> {
        self.connection.euid()
    }

    /// Returns the effective group ID of the peer, or `None` while the peer is unknown, as
    /// [`connection::PeerConnection::egid`] does.
    ///
    /// This corresponds to [`xpc_connection_get_egid`](libxpc_sys::xpc_connection_get_egid).
    #[doc(alias = "xpc_connection_get_egid")]
    #[must_use]
    #[inline]
    pub fn egid(&self) -> Option<u32> {
        self.connection.egid()
    }

    /// Returns the audit session ID of the peer, or `None` while the peer is unknown, as
    /// [`connection::PeerConnection::asid`] does.
    ///
    /// This corresponds to [`xpc_connection_get_asid`](libxpc_sys::xpc_connection_get_asid).
    #[doc(alias = "xpc_connection_get_asid")]
    #[must_use]
    #[inline]
    pub fn asid(&self) -> Option<i32> {
        self.connection.asid()
    }

    fn start(inactive: InactiveConnection) -> Self {
        let (handler, messages) = forward();
        Self {
            connection: connection::PeerConnection::start(inactive, handler),
            messages,
        }
    }

    fn from_incoming(incoming: IncomingConnection) -> Self {
        let (handler, messages) = forward();
        Self {
            connection: incoming.activate(handler),
            messages,
        }
    }
}

impl Sender {
    /// Sends `dict`, as [`PeerConnection::send_message`] does.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::ConnectionInvalid`](crate::error::ErrorKind::ConnectionInvalid) without
    /// sending once the connection is closed.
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
        self.sender.send_message(dict)
    }

    /// Sends `dict` and returns a future for its reply, as
    /// [`PeerConnection::send_message_with_reply`] does. Once the connection is closed, the reply
    /// is [`ErrorKind::ConnectionInvalid`](crate::error::ErrorKind::ConnectionInvalid).
    ///
    /// # Aborts
    ///
    /// Aborts the process if `dict` is a request received on another connection that still awaits
    /// its reply.
    #[doc(alias = "xpc_connection_send_message_with_reply")]
    pub fn send_message_with_reply<T>(&self, dict: T) -> Reply
    where
        T: AsRef<Dictionary>,
    {
        let (handler, reply) = reply();
        self.sender.send_message_with_reply(dict, handler);
        reply
    }

    /// Issues a barrier and returns a future for it, as [`PeerConnection::send_barrier`] does.
    #[doc(alias = "xpc_connection_send_barrier")]
    pub fn send_barrier(&self) -> Barrier {
        let (handler, done) = barrier();
        self.sender.send_barrier(handler);
        done
    }
}

impl Listener {
    /// Listens on the Mach service `name`. The process's launchd plist must list `name` under
    /// `MachServices`.
    ///
    /// It never fails. If the plist doesn't list `name`, the stream yields
    /// [`ConnectionInvalid`](crate::error::ErrorKind::ConnectionInvalid) at once.
    ///
    /// This corresponds to
    /// [`xpc_connection_create_mach_service`](libxpc_sys::xpc_connection_create_mach_service) with
    /// [`XPC_CONNECTION_MACH_SERVICE_LISTENER`](libxpc_sys::XPC_CONNECTION_MACH_SERVICE_LISTENER).
    #[doc(alias = "xpc_connection_create_mach_service")]
    #[inline]
    pub fn listen<T>(name: T) -> Self
    where
        T: AsRef<CStr>,
    {
        Self::start(InactiveListener::mach_service(name))
    }

    /// Returns a builder for a listener on the Mach service `name`, which can require each client
    /// to satisfy a code-signing requirement, as [`connection::Listener::builder`] does.
    #[inline]
    pub fn builder<T>(name: &T) -> ListenerBuilder<'_>
    where
        T: AsRef<CStr> + ?Sized,
    {
        ListenerBuilder {
            builder: connection::Listener::builder(name),
        }
    }

    /// Listens without a name. Clients connect through the listener's
    /// [`endpoint`](Self::endpoint), which a message can carry to another process. Dropping it
    /// affects its connections as [`connection::Listener::anonymous`] describes.
    ///
    /// This corresponds to [`xpc_connection_create`](libxpc_sys::xpc_connection_create) with a
    /// null name.
    #[doc(alias = "xpc_connection_create")]
    #[inline]
    #[must_use]
    pub fn anonymous() -> Self {
        Self::start(InactiveListener::anonymous())
    }

    /// Returns an endpoint that clients connect to this listener through, as
    /// [`connection::Listener::endpoint`] does.
    ///
    /// This corresponds to [`xpc_endpoint_create`](libxpc_sys::xpc_endpoint_create).
    #[doc(alias = "xpc_endpoint_create")]
    #[must_use]
    #[inline]
    pub fn endpoint(&self) -> Retained<Endpoint> {
        self.inner.endpoint()
    }

    fn start(inactive: InactiveListener) -> Self {
        let (handler, connections) = accept();
        Self {
            inner: connection::Listener::start(inactive, handler),
            connections,
        }
    }
}

/// A builder for a [`PeerConnection`] to a Mach service, from [`PeerConnection::builder`].
///
/// It mirrors [`connection::PeerConnectionBuilder`].
#[derive(Clone, Copy, Debug)]
#[must_use = "a builder does nothing until it connects"]
pub struct PeerConnectionBuilder<'a> {
    builder: connection::PeerConnectionBuilder<'a>,
}

impl<'a> PeerConnectionBuilder<'a> {
    /// Requires the service to satisfy the code-signing `requirement`, as
    /// [`connection::PeerConnectionBuilder::peer_requirement`] does. A message or reply that fails
    /// it arrives as an
    /// [`ErrorKind::PeerCodeSigningRequirement`](crate::error::ErrorKind::PeerCodeSigningRequirement)
    /// error.
    ///
    /// This corresponds to
    /// [`xpc_connection_set_peer_code_signing_requirement`](libxpc_sys::xpc_connection_set_peer_code_signing_requirement).
    #[doc(alias = "xpc_connection_set_peer_code_signing_requirement")]
    #[inline]
    pub fn peer_requirement<T>(self, requirement: &'a T) -> Self
    where
        T: AsRef<CStr> + ?Sized,
    {
        Self {
            builder: self.builder.peer_requirement(requirement),
        }
    }

    /// Connects only to a service in the system domain, as
    /// [`connection::PeerConnectionBuilder::privileged`] does.
    ///
    /// This corresponds to
    /// [`XPC_CONNECTION_MACH_SERVICE_PRIVILEGED`](libxpc_sys::XPC_CONNECTION_MACH_SERVICE_PRIVILEGED).
    #[doc(alias = "XPC_CONNECTION_MACH_SERVICE_PRIVILEGED")]
    #[inline]
    pub fn privileged(self) -> Self {
        Self {
            builder: self.builder.privileged(),
        }
    }

    /// Connects, as [`PeerConnection::connect`] does.
    ///
    /// This corresponds to
    /// [`xpc_connection_create_mach_service`](libxpc_sys::xpc_connection_create_mach_service).
    ///
    /// # Errors
    ///
    /// Returns an [`io::ErrorKind::InvalidInput`] error when libxpc can't parse the code-signing
    /// requirement.
    #[doc(alias = "xpc_connection_create_mach_service")]
    #[inline]
    pub fn connect(self) -> io::Result<PeerConnection> {
        let (handler, messages) = forward();
        Ok(PeerConnection {
            connection: self.builder.connect(handler)?,
            messages,
        })
    }
}

/// A builder for a [`Listener`] on a Mach service, from [`Listener::builder`].
///
/// It mirrors [`connection::ListenerBuilder`].
#[derive(Clone, Copy, Debug)]
#[must_use = "a builder does nothing until it listens"]
pub struct ListenerBuilder<'a> {
    builder: connection::ListenerBuilder<'a>,
}

impl<'a> ListenerBuilder<'a> {
    /// Requires every client to satisfy the code-signing `requirement`, as
    /// [`connection::ListenerBuilder::peer_requirement`] does. The listener never yields a client
    /// that fails it.
    ///
    /// This corresponds to
    /// [`xpc_connection_set_peer_code_signing_requirement`](libxpc_sys::xpc_connection_set_peer_code_signing_requirement).
    #[doc(alias = "xpc_connection_set_peer_code_signing_requirement")]
    #[inline]
    pub fn peer_requirement<T>(self, requirement: &'a T) -> Self
    where
        T: AsRef<CStr> + ?Sized,
    {
        Self {
            builder: self.builder.peer_requirement(requirement),
        }
    }

    /// Listens, as [`Listener::listen`] does.
    ///
    /// This corresponds to
    /// [`xpc_connection_create_mach_service`](libxpc_sys::xpc_connection_create_mach_service) with
    /// [`XPC_CONNECTION_MACH_SERVICE_LISTENER`](libxpc_sys::XPC_CONNECTION_MACH_SERVICE_LISTENER).
    ///
    /// # Errors
    ///
    /// Returns an [`io::ErrorKind::InvalidInput`] error when libxpc can't parse the code-signing
    /// requirement.
    #[doc(alias = "xpc_connection_create_mach_service")]
    #[inline]
    pub fn listen(self) -> io::Result<Listener> {
        let (handler, connections) = accept();
        Ok(Listener {
            inner: self.builder.listen(handler)?,
            connections,
        })
    }
}

fn accept() -> (
    impl Fn(Result<IncomingConnection, Error>) + Send + Sync + 'static,
    UnboundedReceiver<Incoming>,
) {
    let (tx, connections) = unbounded();
    let handler = move |incoming: Result<IncomingConnection, Error>| {
        // Fails only once the listener is gone, and then the connection is dropped and cancelled
        let _ = tx.unbounded_send(incoming.map(PeerConnection::from_incoming));
    };
    (handler, connections)
}

fn reply() -> (
    impl FnOnce(Result<&Dictionary, Error>) + Send + 'static,
    Reply,
) {
    let (tx, reply) = oneshot::channel();
    let handler = move |message: Result<&Dictionary, Error>| {
        // Fails only once the `Reply` is gone, and then nobody wants the answer
        let _ = tx.send(message.map(Dictionary::to_owned));
    };
    (handler, Reply { reply })
}

fn barrier() -> (impl FnOnce() + Send + 'static, Barrier) {
    let (tx, done) = oneshot::channel();
    // Fails only once the `Barrier` is gone, and then nobody is waiting
    let handler = move || _ = tx.send(());
    (handler, Barrier { done })
}

fn forward() -> (
    impl Fn(&connection::PeerConnection, Result<&Dictionary, Error>) + Send + Sync + 'static,
    UnboundedReceiver<Item>,
) {
    let (tx, messages) = unbounded();
    let handler = move |_: &connection::PeerConnection, message: Result<&Dictionary, Error>| {
        // Fails only once the receiver is gone, and then there is nobody to deliver to
        let _ = tx.unbounded_send(message.map(Dictionary::to_owned));
    };
    (handler, messages)
}

impl Future for Reply {
    type Output = Item;

    #[inline]
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        Pin::new(&mut self.reply)
            .poll(cx)
            .map(|reply| reply.unwrap_or_else(|_| Err(Error::connection_invalid())))
    }
}

impl Future for Barrier {
    type Output = ();

    #[inline]
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        // A cancelled channel means libxpc dropped the barrier, and nothing is left to wait for
        Pin::new(&mut self.done).poll(cx).map(|_| ())
    }
}

impl Stream for PeerConnection {
    type Item = Item;

    #[inline]
    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        Pin::new(&mut self.messages).poll_next(cx)
    }
}

impl Stream for Listener {
    type Item = Result<PeerConnection, Error>;

    #[inline]
    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        Pin::new(&mut self.connections).poll_next(cx)
    }
}

#[cfg(test)]
mod tests;
