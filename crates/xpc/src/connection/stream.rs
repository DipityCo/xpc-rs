//! Connections as async streams, with the same names as the callback types in
//! [`connection`](super).
//!
//! ```no_run
//! # async fn run() -> Result<(), xpc::error::Error> {
//! use xpc::{connection::stream::PeerConnection, message::Dictionary};
//!
//! let connection = PeerConnection::connect(c"com.example.echo");
//! let request = Dictionary::builder().insert(c"hello", c"hi").build();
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
//!
//! ## Backpressure
//!
//! A stream that falls behind holds back its connection. Once 128 items wait unread, the
//! connection stops delivering events until the stream is read down to 64. Messages a peer sends
//! meanwhile wait on the peer's side, and a peer that cancels before they go out discards them.
//!
//! Sends go through while the connection is held, but libxpc holds a failed reply's error and every
//! barrier with the other events. So the connection isn't held while a [`Reply`] or [`Barrier`] is
//! pending, and a stream can grow past 128 until they resolve or drop.

#![forbid(unsafe_code)]

#[cfg(feature = "macos-12")]
use std::ffi::CString;
use std::{
    ffi::CStr,
    future::Future,
    hash::{Hash, Hasher},
    io,
    pin::Pin,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst},
    },
    task::{Context, Poll, ready},
};

use futures_channel::{
    mpsc::{UnboundedReceiver, unbounded},
    oneshot,
};
use futures_core::Stream;

use crate::{
    connection::{self, IncomingConnection},
    error::Error,
    low_level::{Connection, InactiveConnection, InactiveListener},
    message::{Dictionary, Endpoint},
    rc::Retained,
};

type Item = Result<Retained<Dictionary>, Error>;
type Incoming = Result<PeerConnection, Error>;

const SUSPEND_AT: usize = 128;
const RESUME_AT: usize = 64;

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
///
/// Once 128 messages wait unread it holds back the connection, as the [module
/// docs](self#backpressure) describe.
#[derive(Debug)]
#[must_use = "dropping a `PeerConnection` cancels its connection"]
pub struct PeerConnection {
    connection: connection::PeerConnection,
    messages: UnboundedReceiver<Item>,
    flow: Arc<Flow>,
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
/// let request = Dictionary::builder().insert(c"op", c"watch").build();
/// let _ = sender.send_message_with_reply(request).await;
/// reader.await;
/// # }
/// ```
#[derive(Clone, Debug)]
pub struct Sender {
    sender: connection::Sender,
    flow: Arc<Flow>,
}

/// A future for the reply to a message.
///
/// It resolves to the reply, or to the error that kept it from arriving.
#[derive(Debug)]
#[must_use = "dropping a `Reply` discards the reply"]
pub struct Reply {
    reply: oneshot::Receiver<Item>,
    _pending: Pending,
}

/// A future that resolves once no message sent before its barrier is still waiting to go out.
///
/// Await it before exiting, or before work that must follow the messages, since sending returns
/// before a message leaves the process.
///
/// ```no_run
/// # async fn timeout<F: Future>(_: std::time::Duration, f: F) -> Result<F::Output, ()> {
/// #     Ok(f.await)
/// # }
/// # async fn run() {
/// use std::time::Duration;
///
/// use xpc::{connection::stream::PeerConnection, message::Dictionary};
///
/// let connection = PeerConnection::connect(c"com.example.log");
/// connection.send_message(Dictionary::builder().insert(c"event", c"exiting").build());
/// // `timeout` is the runtime's, such as `tokio::time::timeout`
/// if timeout(Duration::from_secs(5), connection.send_barrier()).await.is_ok() {
///     // The message has left the process, so exiting now doesn't lose it
/// }
/// # }
/// ```
///
/// The messages went out, or the connection was cancelled or became invalid and libxpc discarded
/// them, so resolving doesn't mean they were sent. It also resolves if libxpc drops the barrier
/// without running it.
///
/// Messages go out only as fast as the receiver takes them, so a barrier also waits while the
/// receiver holds back the connection, as a stream that falls behind does. A process that awaits
/// one before exiting should bound the wait with a timeout.
#[derive(Debug)]
#[must_use = "dropping a `Barrier` discards the barrier's completion"]
pub struct Barrier {
    done: oneshot::Receiver<()>,
    _pending: Pending,
}

/// A listener on a Mach service, or an anonymous one, as an async stream of peer connections.
///
/// It yields each client that connects, or an error from the listener itself. An
/// [`ErrorKind::ConnectionInvalid`](crate::error::ErrorKind::ConnectionInvalid) is always the last
/// item, for example when the process's launchd plist doesn't list the name, and the stream ends
/// after it. Dropping it stops listening. Once 128 connections wait unread it holds back new
/// clients, as the [module docs](self#backpressure) describe.
#[derive(Debug)]
#[must_use = "dropping a `Listener` cancels it"]
pub struct Listener {
    inner: connection::Listener,
    connections: UnboundedReceiver<Incoming>,
    flow: Arc<Flow>,
}

/// Bounds the items a stream holds by suspending its connection.
#[derive(Debug, Default)]
struct Flow {
    queued: AtomicUsize,
    /// Replies and barriers not yet resolved.
    pending: AtomicUsize,
    /// Changes only under `closed`, and is read without it so the common path takes no lock. A read
    /// without the lock can see `true` while `queued` decides, so it only tells the reader to take
    /// the lock and check again.
    suspended: AtomicBool,
    /// Whether the stream is gone. libxpc traps on releasing a suspended connection, so a closed
    /// stream never suspends.
    closed: Mutex<bool>,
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
    /// service to run in the system domain or to meet a [`connection::Requirement`], as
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
    #[inline]
    pub fn connect_endpoint(endpoint: &Endpoint) -> Self {
        Self::start(InactiveConnection::from_endpoint(endpoint))
    }

    /// Returns a builder for a connection to the listener behind `endpoint`, which can require the
    /// listener's process to meet a [`connection::Requirement`], as
    /// [`connection::PeerConnection::endpoint_builder`] does.
    #[inline]
    pub fn endpoint_builder(endpoint: &Endpoint) -> EndpointConnectionBuilder<'_> {
        EndpointConnectionBuilder {
            builder: connection::PeerConnection::endpoint_builder(endpoint),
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
        let (handler, reply) = reply(&self.flow, &self.connection.conn);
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
        let (handler, done) = barrier(&self.flow, &self.connection.conn);
        self.connection.send_barrier(handler);
        done
    }

    /// Returns the name of the Mach service the connection was created for, or `None` for a
    /// connection that a [`Listener`] yielded or that was made through an endpoint. It identifies
    /// the connection in logs.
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
    #[cfg(feature = "macos-12")]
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
            flow: Arc::clone(&self.flow),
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
        let flow = Arc::default();
        let (handler, messages) = forward(Arc::clone(&flow));
        Self {
            connection: connection::PeerConnection::start(inactive, handler),
            messages,
            flow,
        }
    }

    fn from_incoming(incoming: IncomingConnection) -> Self {
        let flow = Arc::default();
        let (handler, messages) = forward(Arc::clone(&flow));
        Self {
            connection: incoming.activate(handler),
            messages,
            flow,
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
        let (handler, reply) = reply(&self.flow, &self.sender.conn);
        self.sender.send_message_with_reply(dict, handler);
        reply
    }

    /// Issues a barrier and returns a future for it, as [`PeerConnection::send_barrier`] does.
    #[doc(alias = "xpc_connection_send_barrier")]
    pub fn send_barrier(&self) -> Barrier {
        let (handler, done) = barrier(&self.flow, &self.sender.conn);
        self.sender.send_barrier(handler);
        done
    }
}

impl PartialEq for Sender {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.sender == other.sender
    }
}

impl Eq for Sender {}

impl Hash for Sender {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.sender.hash(state);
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
    /// to meet a [`connection::Requirement`], as [`connection::Listener::builder`] does.
    #[inline]
    pub fn builder<T>(name: &T) -> ListenerBuilder<'_>
    where
        T: AsRef<CStr> + ?Sized,
    {
        ListenerBuilder {
            builder: connection::Listener::builder(name),
        }
    }

    /// Returns a builder for an anonymous listener, which can require each client to meet a
    /// [`connection::Requirement`], as [`connection::Listener::anonymous_builder`] does.
    #[inline]
    pub fn anonymous_builder() -> ListenerBuilder<'static> {
        ListenerBuilder {
            builder: connection::Listener::anonymous_builder(),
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

    /// Returns the name of the Mach service the listener listens on, or `None` for an anonymous
    /// listener.
    ///
    /// This corresponds to [`xpc_connection_get_name`](libxpc_sys::xpc_connection_get_name).
    #[doc(alias = "xpc_connection_get_name")]
    #[must_use]
    #[inline]
    pub fn name(&self) -> Option<&CStr> {
        self.inner.name()
    }

    /// Returns a description of why the listener was invalidated, or `None` while it is valid, as
    /// [`connection::Listener::invalidation_reason`] does. Read it once the stream yields
    /// [`ErrorKind::ConnectionInvalid`](crate::error::ErrorKind::ConnectionInvalid).
    ///
    /// This corresponds to
    /// [`xpc_connection_copy_invalidation_reason`](libxpc_sys::xpc_connection_copy_invalidation_reason).
    #[cfg(feature = "macos-12")]
    #[doc(alias = "xpc_connection_copy_invalidation_reason")]
    #[must_use]
    #[inline]
    pub fn invalidation_reason(&self) -> Option<CString> {
        self.inner.invalidation_reason()
    }

    fn start(inactive: InactiveListener) -> Self {
        let flow = Arc::<Flow>::default();
        let handler_flow = Arc::clone(&flow);
        let (tx, connections) = unbounded();
        let conn = inactive.activate(move |conn, event| {
            connection::on_incoming(event, |incoming| {
                handler_flow.queued(conn);
                // Fails only once the listener is gone, and then the connection is dropped and
                // cancelled
                let _ = tx.unbounded_send(incoming.map(PeerConnection::from_incoming));
            });
        });
        Self {
            inner: connection::Listener { conn },
            connections,
            flow,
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

#[cfg(feature = "macos-12")]
impl<'a> PeerConnectionBuilder<'a> {
    /// Requires the service to meet `requirement`, as
    /// [`connection::PeerConnectionBuilder::peer_requirement`] does. A message or reply that fails
    /// it arrives as an
    /// [`ErrorKind::PeerCodeSigningRequirement`](crate::error::ErrorKind::PeerCodeSigningRequirement)
    /// error.
    #[doc(alias = "xpc_connection_set_peer_code_signing_requirement")]
    #[inline]
    pub fn peer_requirement<R>(self, requirement: R) -> Self
    where
        R: Into<connection::Requirement<'a>>,
    {
        Self {
            builder: self.builder.peer_requirement(requirement),
        }
    }
}

impl PeerConnectionBuilder<'_> {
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
    /// Returns an [`io::ErrorKind::InvalidInput`] error when libxpc rejects the requirement, such as
    /// a code-signing requirement it can't parse, or a [`connection::Requirement`] that needs a code
    /// signature in an unsigned process.
    #[doc(alias = "xpc_connection_create_mach_service")]
    #[inline]
    pub fn connect(self) -> io::Result<PeerConnection> {
        let flow = Arc::default();
        let (handler, messages) = forward(Arc::clone(&flow));
        Ok(PeerConnection {
            connection: self.builder.connect(handler)?,
            messages,
            flow,
        })
    }
}

/// A builder for a [`PeerConnection`] through an endpoint, from
/// [`PeerConnection::endpoint_builder`].
///
/// It mirrors [`connection::EndpointConnectionBuilder`].
#[derive(Clone, Copy, Debug)]
#[must_use = "a builder does nothing until it connects"]
pub struct EndpointConnectionBuilder<'a> {
    builder: connection::EndpointConnectionBuilder<'a>,
}

#[cfg(feature = "macos-12")]
impl<'a> EndpointConnectionBuilder<'a> {
    /// Requires the listener's process to meet `requirement`, as
    /// [`connection::EndpointConnectionBuilder::peer_requirement`] does. A message or reply that
    /// fails it arrives as an
    /// [`ErrorKind::PeerCodeSigningRequirement`](crate::error::ErrorKind::PeerCodeSigningRequirement)
    /// error.
    #[doc(alias = "xpc_connection_set_peer_code_signing_requirement")]
    #[inline]
    pub fn peer_requirement<R>(self, requirement: R) -> Self
    where
        R: Into<connection::Requirement<'a>>,
    {
        Self {
            builder: self.builder.peer_requirement(requirement),
        }
    }
}

impl EndpointConnectionBuilder<'_> {
    /// Connects, as [`PeerConnection::connect_endpoint`] does.
    ///
    /// This corresponds to
    /// [`xpc_connection_create_from_endpoint`](libxpc_sys::xpc_connection_create_from_endpoint).
    ///
    /// # Errors
    ///
    /// Returns an [`io::ErrorKind::InvalidInput`] error when libxpc rejects the requirement, such as
    /// a code-signing requirement it can't parse, or a [`connection::Requirement`] that needs a code
    /// signature in an unsigned process.
    #[doc(alias = "xpc_connection_create_from_endpoint")]
    #[inline]
    pub fn connect(self) -> io::Result<PeerConnection> {
        let flow = Arc::default();
        let (handler, messages) = forward(Arc::clone(&flow));
        Ok(PeerConnection {
            connection: self.builder.connect(handler)?,
            messages,
            flow,
        })
    }
}

/// A builder for a [`Listener`], from [`Listener::builder`] for a Mach service or
/// [`Listener::anonymous_builder`].
///
/// It mirrors [`connection::ListenerBuilder`].
#[derive(Clone, Copy, Debug)]
#[must_use = "a builder does nothing until it listens"]
pub struct ListenerBuilder<'a> {
    builder: connection::ListenerBuilder<'a>,
}

#[cfg(feature = "macos-12")]
impl<'a> ListenerBuilder<'a> {
    /// Requires every client to meet `requirement`, as
    /// [`connection::ListenerBuilder::peer_requirement`] does. The listener never yields a client
    /// that fails it.
    #[doc(alias = "xpc_connection_set_peer_code_signing_requirement")]
    #[inline]
    pub fn peer_requirement<R>(self, requirement: R) -> Self
    where
        R: Into<connection::Requirement<'a>>,
    {
        Self {
            builder: self.builder.peer_requirement(requirement),
        }
    }
}

impl ListenerBuilder<'_> {
    /// Listens, as [`Listener::listen`] or [`Listener::anonymous`] does.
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
    /// a code-signing requirement it can't parse, or a [`connection::Requirement`] that needs a code
    /// signature in an unsigned process.
    #[doc(alias = "xpc_connection_create_mach_service")]
    #[inline]
    pub fn listen(self) -> io::Result<Listener> {
        Ok(Listener::start(self.builder.inactive()?))
    }
}

/// Returns a reply handler and its future, counting the reply as pending on `flow` until the
/// handler runs or either one drops.
fn reply(
    flow: &Arc<Flow>,
    conn: &Connection,
) -> (
    impl FnOnce(Result<&Dictionary, Error>) + Send + 'static,
    Reply,
) {
    let pending = Pending::new(flow, conn);
    let (tx, reply) = oneshot::channel();
    let handler = {
        let pending = pending.clone();
        move |message: Result<&Dictionary, Error>| {
            // Settles the count before the `Reply` resolves, so its owner never sees it pending
            drop(pending);
            // Fails only once the `Reply` is gone, and then nobody wants the answer
            let _ = tx.send(message.map(Dictionary::to_owned));
        }
    };
    let reply = Reply {
        reply,
        _pending: pending,
    };
    (handler, reply)
}

/// A reply or barrier counted on its stream's [`Flow`]. Its handler and its future each hold a
/// clone, and the first clone to drop settles the count. By then the answer has arrived, libxpc has
/// dropped the handler, or nobody is waiting for the answer.
#[derive(Clone, Debug)]
struct Pending(Arc<PendingCount>);

#[derive(Debug)]
struct PendingCount {
    flow: Arc<Flow>,
    settled: AtomicBool,
}

impl Pending {
    fn new(flow: &Arc<Flow>, conn: &Connection) -> Self {
        // Raising the count before reading the flag pairs with `Flow::queued`, which sets the flag
        // before reading the count. Either this sees the flag and resumes, or `queued` sees the
        // pending item and doesn't suspend.
        flow.pending.fetch_add(1, SeqCst);
        if flow.suspended.load(SeqCst) {
            flow.resume(conn);
        }
        Self(Arc::new(PendingCount {
            flow: Arc::clone(flow),
            settled: AtomicBool::new(false),
        }))
    }
}

impl Drop for Pending {
    #[inline]
    fn drop(&mut self) {
        if !self.0.settled.swap(true, SeqCst) {
            self.0.flow.pending.fetch_sub(1, SeqCst);
        }
    }
}

/// Returns a barrier handler and its future, counting the barrier as pending on `flow` until the
/// handler runs or either one drops.
fn barrier(flow: &Arc<Flow>, conn: &Connection) -> (impl FnOnce() + Send + 'static, Barrier) {
    let pending = Pending::new(flow, conn);
    let (tx, done) = oneshot::channel();
    let handler = {
        let pending = pending.clone();
        move || {
            // Settles the count before the `Barrier` resolves, so its owner never sees it pending
            drop(pending);
            // Fails only once the `Barrier` is gone, and then nobody is waiting
            let _ = tx.send(());
        }
    };
    let done = Barrier {
        done,
        _pending: pending,
    };
    (handler, done)
}

fn forward(
    flow: Arc<Flow>,
) -> (
    impl FnMut(&connection::PeerConnection, Result<&Dictionary, Error>) + Send + 'static,
    UnboundedReceiver<Item>,
) {
    let (tx, messages) = unbounded();
    let handler = move |connection: &connection::PeerConnection,
                        message: Result<&Dictionary, Error>| {
        flow.queued(&connection.conn);
        // Fails only once the receiver is gone, and then there is nobody to deliver to
        let _ = tx.unbounded_send(message.map(Dictionary::to_owned));
    };
    (handler, messages)
}

impl Flow {
    /// Counts an item the handler is about to queue, and suspends `conn` once the stream falls
    /// behind with no reply or barrier pending. Counting first keeps `taken` from seeing an item before its
    /// count.
    ///
    /// libxpc applies a suspend before the handler's next call, so a stream holds at most
    /// `SUSPEND_AT` items while nothing is pending. Once the stream is closed the count no longer
    /// matters.
    fn queued(&self, conn: &Connection) {
        if self.queued.fetch_add(1, SeqCst) + 1 < SUSPEND_AT {
            return;
        }
        let closed = self.lock();
        if *closed || self.suspended.load(SeqCst) {
            return;
        }

        // Setting the flag before reading the counts pairs with `taken` and `Pending::new`,
        // which change a count before reading the flag. Either they see the flag and resume under
        // the lock, or this sees the change and doesn't suspend.
        self.suspended.store(true, SeqCst);
        let behind = self.queued.load(SeqCst) > RESUME_AT && self.pending.load(SeqCst) == 0;
        if behind {
            conn.suspend();
        }
        self.suspended.store(behind, SeqCst);
    }

    /// Counts an item the stream took, and resumes `conn` once the stream catches up.
    #[inline]
    fn taken(&self, conn: &Connection) {
        if self.queued.fetch_sub(1, SeqCst) - 1 <= RESUME_AT && self.suspended.load(SeqCst) {
            self.resume(conn);
        }
    }

    #[cold]
    fn resume(&self, conn: &Connection) {
        let closed = self.lock();
        self.resume_locked(&closed, conn);
    }

    /// Marks the stream gone and resumes `conn`, so its last reference can be released.
    fn close(&self, conn: &Connection) {
        let mut closed = self.lock();
        *closed = true;
        self.resume_locked(&closed, conn);
    }

    /// Resumes `conn` if it is suspended. The guard shows the caller holds the lock.
    #[inline]
    fn resume_locked(&self, _closed: &MutexGuard<'_, bool>, conn: &Connection) {
        if self.suspended.swap(false, SeqCst) {
            conn.resume();
        }
    }

    #[inline]
    fn lock(&self) -> MutexGuard<'_, bool> {
        self.closed.lock().unwrap_or_else(PoisonError::into_inner)
    }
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
        let item = ready!(Pin::new(&mut self.messages).poll_next(cx));
        if item.is_some() {
            self.flow.taken(&self.connection.conn);
        }
        Poll::Ready(item)
    }
}

impl Drop for PeerConnection {
    #[inline]
    fn drop(&mut self) {
        self.flow.close(&self.connection.conn);
    }
}

impl Stream for Listener {
    type Item = Result<PeerConnection, Error>;

    #[inline]
    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let item = ready!(Pin::new(&mut self.connections).poll_next(cx));
        if item.is_some() {
            self.flow.taken(&self.inner.conn);
        }
        Poll::Ready(item)
    }
}

impl Drop for Listener {
    #[inline]
    fn drop(&mut self) {
        self.flow.close(&self.inner.conn);
    }
}

#[cfg(test)]
mod tests;
