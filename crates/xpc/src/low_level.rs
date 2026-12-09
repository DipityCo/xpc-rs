//! Connections with libxpc's own lifecycle.
//!
//! A connection starts as an [`InactiveConnection`], which [`InactiveConnection::activate`] turns
//! into a [`Connection`]. The connection stays open until [`Connection::cancel`], or until it
//! becomes invalid.

use std::{
    cell::UnsafeCell,
    ffi::{CStr, c_void},
    mem::ManuallyDrop,
    ops::Deref,
    ptr::{self, NonNull},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
#[cfg(feature = "macos-12")]
use std::{ffi::CString, io};

use libxpc_sys::{
    XPC_CONNECTION_MACH_SERVICE_LISTENER, XPC_CONNECTION_MACH_SERVICE_PRIVILEGED, au_asid_t, gid_t,
    pid_t, uid_t, xpc_connection_activate, xpc_connection_cancel, xpc_connection_create,
    xpc_connection_create_from_endpoint, xpc_connection_create_mach_service,
    xpc_connection_get_asid, xpc_connection_get_egid, xpc_connection_get_euid,
    xpc_connection_get_name, xpc_connection_get_pid, xpc_connection_resume,
    xpc_connection_send_barrier, xpc_connection_send_message,
    xpc_connection_send_message_with_reply, xpc_connection_send_message_with_reply_sync,
    xpc_connection_set_event_handler, xpc_connection_suspend, xpc_connection_t,
    xpc_endpoint_create,
};
#[cfg(feature = "macos-12")]
use libxpc_sys::{
    xpc_connection_copy_invalidation_reason, xpc_connection_set_peer_code_signing_requirement,
};
#[cfg(feature = "macos-14-4")]
use libxpc_sys::{
    xpc_connection_set_peer_entitlement_exists_requirement,
    xpc_connection_set_peer_entitlement_matches_value_requirement,
    xpc_connection_set_peer_lightweight_code_requirement,
    xpc_connection_set_peer_platform_identity_requirement,
    xpc_connection_set_peer_team_identity_requirement,
};

use crate::{
    block::{with_stack_block, with_stack_void_block},
    error::Error,
    message::{Dictionary, Endpoint},
    object::{Object, Ty},
    rc::{Retained, xpc_object},
};

#[cfg(feature = "macos-12")]
unsafe extern "C" {
    fn free(ptr: *mut c_void);
}

/// One of the requirements libxpc can check a peer against. A connection takes at most one.
#[cfg(feature = "macos-12")]
#[derive(Clone, Copy, Debug)]
pub(crate) enum PeerRequirement<'a> {
    CodeSigning(&'a CStr),
    #[cfg(feature = "macos-14-4")]
    TeamIdentity(Option<&'a CStr>),
    #[cfg(feature = "macos-14-4")]
    PlatformIdentity(Option<&'a CStr>),
    #[cfg(feature = "macos-14-4")]
    Entitlement(&'a CStr),
    /// The value is a `Bool`, `String` or `Int64`, the only types libxpc accepts.
    #[cfg(feature = "macos-14-4")]
    EntitlementValue(&'a CStr, &'a Object),
    #[cfg(feature = "macos-14-4")]
    Lightweight(&'a Dictionary),
}

/// Returns `identifier`'s pointer, or null for `None`, which libxpc reads as "any identifier".
#[cfg(feature = "macos-14-4")]
#[inline]
fn nullable(identifier: Option<&CStr>) -> *const std::ffi::c_char {
    identifier.map_or(ptr::null(), CStr::as_ptr)
}

xpc_object! {
    /// An XPC connection.
    ///
    /// Dropping a `Retained<Connection>` doesn't cancel the connection.
    ///
    /// See also [Apple's
    /// documentation](https://developer.apple.com/documentation/xpc/xpc_connection_t?language=objc).
    #[doc(alias = "xpc_connection_t")]
    pub(crate) Connection: Connection, internal
}

/// An XPC connection that delivers no events until it is activated.
///
/// Dropping it cancels the connection.
#[derive(Debug)]
#[must_use = "dropping an `InactiveConnection` cancels it"]
pub(crate) struct InactiveConnection {
    conn: Retained<Connection>,
}

/// A listener that delivers no events until it is activated.
///
/// Only an `xpc_connection_create*` function makes one, which libxpc requires of a connection that
/// makes endpoints. A peer that a listener accepts is an [`InactiveConnection`] instead.
#[derive(Debug)]
#[must_use = "dropping an `InactiveListener` cancels it"]
pub(crate) struct InactiveListener(InactiveConnection);

/// An active listener, which can make endpoints.
#[derive(Clone, Debug)]
pub(crate) struct ListenerConnection(Retained<Connection>);

/// An event delivered to a connection's handler.
#[derive(Debug)]
#[non_exhaustive]
pub(crate) enum Event<'a> {
    /// A message from the other side.
    Message(&'a Dictionary),
    /// A client connecting to a listener. Dropping it rejects the client.
    Peer(InactiveConnection),
    /// An error on the connection.
    Error(Error),
}

impl Connection {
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
    pub(crate) fn send_message<T>(&self, dict: T)
    where
        T: AsRef<Dictionary>,
    {
        self.send(dict.as_ref());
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
    pub(crate) fn send_message_with_reply<T, F>(&self, dict: T, handler: F)
    where
        T: AsRef<Dictionary>,
        F: FnOnce(Result<&Dictionary, Error>) + Send + 'static,
    {
        // A panic in `as_ref` would skip dropping a handler already in the stack block
        let dict = dict.as_ref();
        let handler = TakeOnce(UnsafeCell::new(Some(handler)));
        with_stack_block(
            // SAFETY: libxpc calls a reply handler at most once
            move |event: &Object| unsafe { handler.deliver(event) },
            |block| self.send_with_reply(dict, block),
        );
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
    pub(crate) fn send_message_with_reply_sync<T>(
        &self,
        dict: T,
    ) -> Result<Retained<Dictionary>, Error>
    where
        T: AsRef<Dictionary>,
    {
        self.send_with_reply_sync(dict.as_ref())
    }

    /// Calls `barrier` on XPC's queue once every message sent before it has gone out.
    ///
    /// This corresponds to
    /// [`xpc_connection_send_barrier`](libxpc_sys::xpc_connection_send_barrier).
    ///
    /// # Aborts
    ///
    /// Aborts the process if `barrier` panics.
    #[doc(alias = "xpc_connection_send_barrier")]
    #[inline]
    pub(crate) fn send_barrier<F>(&self, barrier: F)
    where
        F: FnOnce() + Send + 'static,
    {
        let barrier = TakeOnce(UnsafeCell::new(Some(barrier)));
        with_stack_void_block(
            // SAFETY: libxpc calls a barrier block at most once
            move || unsafe { barrier.run() },
            |block| {
                // SAFETY: `self` is a live connection, and libxpc copies the block
                unsafe { xpc_connection_send_barrier(self.as_conn_ptr(), block) }
            },
        );
    }

    /// Returns the name of the service the connection was created for, or `None` for a
    /// connection that a listener received or that has no name.
    ///
    /// This corresponds to [`xpc_connection_get_name`](libxpc_sys::xpc_connection_get_name).
    #[doc(alias = "xpc_connection_get_name")]
    #[inline]
    pub(crate) fn name(&self) -> Option<&CStr> {
        // SAFETY: `self` is a live connection
        let name = unsafe { xpc_connection_get_name(self.as_conn_ptr()) };
        // SAFETY: The connection owns its name and never changes it, and the borrow of `self`
        // keeps the connection alive
        NonNull::new(name.cast_mut()).map(|name| unsafe { CStr::from_ptr(name.as_ptr()) })
    }

    /// Returns why the connection was invalidated, or `None` while it is valid.
    ///
    /// This corresponds to
    /// [`xpc_connection_copy_invalidation_reason`](libxpc_sys::xpc_connection_copy_invalidation_reason).
    #[cfg(feature = "macos-12")]
    #[doc(alias = "xpc_connection_copy_invalidation_reason")]
    #[inline]
    pub(crate) fn invalidation_reason(&self) -> Option<CString> {
        // SAFETY: `self` is a live connection
        let reason = unsafe { xpc_connection_copy_invalidation_reason(self.as_conn_ptr()) };
        NonNull::new(reason).map(|reason| {
            // SAFETY: libxpc returns a C string from `malloc` that the caller owns, and it is
            // freed only after the copy
            unsafe {
                let owned = CStr::from_ptr(reason.as_ptr()).to_owned();
                free(reason.as_ptr().cast());
                owned
            }
        })
    }

    /// Cancels the connection. Its handler then receives a final
    /// [`ErrorKind::ConnectionInvalid`](crate::error::ErrorKind::ConnectionInvalid).
    ///
    /// This corresponds to [`xpc_connection_cancel`](libxpc_sys::xpc_connection_cancel).
    #[doc(alias = "xpc_connection_cancel")]
    #[inline]
    pub(crate) fn cancel(&self) {
        // SAFETY: `self` is a live connection
        unsafe { xpc_connection_cancel(self.as_conn_ptr()) }
    }

    /// Returns the PID of the remote peer.
    ///
    /// This corresponds to [`xpc_connection_get_pid`](libxpc_sys::xpc_connection_get_pid).
    #[doc(alias = "xpc_connection_get_pid")]
    #[inline]
    pub(crate) fn pid(&self) -> pid_t {
        // SAFETY: `self` is a live connection
        unsafe { xpc_connection_get_pid(self.as_conn_ptr()) }
    }

    /// Returns the effective user ID of the remote peer.
    ///
    /// This corresponds to [`xpc_connection_get_euid`](libxpc_sys::xpc_connection_get_euid).
    #[doc(alias = "xpc_connection_get_euid")]
    #[inline]
    pub(crate) fn euid(&self) -> uid_t {
        // SAFETY: `self` is a live connection
        unsafe { xpc_connection_get_euid(self.as_conn_ptr()) }
    }

    /// Returns the effective group ID of the remote peer.
    ///
    /// This corresponds to [`xpc_connection_get_egid`](libxpc_sys::xpc_connection_get_egid).
    #[doc(alias = "xpc_connection_get_egid")]
    #[inline]
    pub(crate) fn egid(&self) -> gid_t {
        // SAFETY: `self` is a live connection
        unsafe { xpc_connection_get_egid(self.as_conn_ptr()) }
    }

    /// Returns the audit session ID of the remote peer.
    ///
    /// This corresponds to [`xpc_connection_get_asid`](libxpc_sys::xpc_connection_get_asid).
    #[doc(alias = "xpc_connection_get_asid")]
    #[inline]
    pub(crate) fn asid(&self) -> au_asid_t {
        // SAFETY: `self` is a live connection
        unsafe { xpc_connection_get_asid(self.as_conn_ptr()) }
    }

    /// Holds the connection's events until [`resume`](Self::resume). Sends and replies still go
    /// through.
    ///
    /// libxpc traps if the last reference to a suspended connection is released, and if `resume`
    /// is called more often than `suspend`.
    ///
    /// This corresponds to [`xpc_connection_suspend`](libxpc_sys::xpc_connection_suspend).
    #[doc(alias = "xpc_connection_suspend")]
    #[cfg_attr(
        not(any(feature = "stream", test)),
        expect(dead_code, reason = "only the stream layer suspends connections")
    )]
    #[inline]
    pub(crate) fn suspend(&self) {
        // SAFETY: `self` is a live connection
        unsafe { xpc_connection_suspend(self.as_conn_ptr()) }
    }

    /// Delivers the events [`suspend`](Self::suspend) held.
    ///
    /// This corresponds to [`xpc_connection_resume`](libxpc_sys::xpc_connection_resume).
    #[doc(alias = "xpc_connection_resume")]
    #[cfg_attr(
        not(any(feature = "stream", test)),
        expect(dead_code, reason = "only the stream layer suspends connections")
    )]
    #[inline]
    pub(crate) fn resume(&self) {
        // SAFETY: `self` is a live connection
        unsafe { xpc_connection_resume(self.as_conn_ptr()) }
    }

    #[inline]
    fn as_conn_ptr(&self) -> xpc_connection_t {
        self.as_ptr().cast()
    }

    #[inline]
    fn send(&self, dict: &Dictionary) {
        if dict.is_received() {
            return self.send_received(dict);
        }
        // SAFETY: Both pointers are live XPC objects of the expected types
        unsafe { xpc_connection_send_message(self.as_conn_ptr(), dict.as_ptr()) }
    }

    #[cold]
    #[inline(never)]
    fn send_received(&self, dict: &Dictionary) {
        let _lock = dict.lock();
        // SAFETY: Both pointers are live XPC objects of the expected types
        unsafe { xpc_connection_send_message(self.as_conn_ptr(), dict.as_ptr()) }
    }

    #[inline]
    fn send_with_reply(&self, dict: &Dictionary, block: *mut c_void) {
        if dict.is_received() {
            return self.send_received_with_reply(dict, block);
        }
        // SAFETY: Both objects are live, a null queue selects libxpc's default, and libxpc copies
        // the block
        unsafe {
            xpc_connection_send_message_with_reply(
                self.as_conn_ptr(),
                dict.as_ptr(),
                ptr::null_mut(),
                block,
            );
        }
    }

    #[cold]
    #[inline(never)]
    fn send_received_with_reply(&self, dict: &Dictionary, block: *mut c_void) {
        let _lock = dict.lock();
        // SAFETY: As in `send_with_reply`
        unsafe {
            xpc_connection_send_message_with_reply(
                self.as_conn_ptr(),
                dict.as_ptr(),
                ptr::null_mut(),
                block,
            );
        }
    }

    #[inline]
    fn send_with_reply_sync(&self, dict: &Dictionary) -> Result<Retained<Dictionary>, Error> {
        if dict.is_received() {
            // The copy carries no reply context, so the blocking send needs no lock
            return self.send_unreceived_with_reply_sync(&dict.copy());
        }
        self.send_unreceived_with_reply_sync(dict)
    }

    #[inline]
    fn send_unreceived_with_reply_sync(
        &self,
        dict: &Dictionary,
    ) -> Result<Retained<Dictionary>, Error> {
        debug_assert!(
            !dict.is_received(),
            "a blocking send takes a copy of a received message"
        );
        // SAFETY: Both pointers are live XPC objects of the expected types, and nothing else
        // mutates a message that wasn't received
        let reply = unsafe {
            xpc_connection_send_message_with_reply_sync(self.as_conn_ptr(), dict.as_ptr())
        };
        // SAFETY: libxpc returns the reply or an error object with one retain
        let reply: Retained<Object> = unsafe { Retained::from_raw(reply) };
        reply.downcast::<Dictionary>().map_err(|reply| {
            // SAFETY: Anything but a reply is one of libxpc's global error objects
            unsafe { Error::from_global(&reply) }
        })
    }

    fn set_event_handler<F>(&self, handler: F)
    where
        F: FnMut(&Object) + Send + 'static,
    {
        let handler = Serial::new(handler);
        // SAFETY: libxpc never runs a connection's event handler concurrently with itself, even on
        // a concurrent target queue, and dispatch orders each run after the one before
        let call = move |event: &Object| unsafe { handler.call(event) };
        with_stack_block(call, |block| {
            // SAFETY: `self` is a live connection, and libxpc copies the block
            unsafe { xpc_connection_set_event_handler(self.as_conn_ptr(), block) }
        });
    }

    #[inline]
    fn activate(&self) {
        // SAFETY: `self` is a live connection
        unsafe { xpc_connection_activate(self.as_conn_ptr()) }
    }
}

impl InactiveConnection {
    /// Creates a connection to the listener behind `endpoint`.
    ///
    /// This corresponds to
    /// [`xpc_connection_create_from_endpoint`](libxpc_sys::xpc_connection_create_from_endpoint).
    #[doc(alias = "xpc_connection_create_from_endpoint")]
    #[inline]
    pub(crate) fn from_endpoint(endpoint: &Endpoint) -> Self {
        // SAFETY: `endpoint` is a live endpoint
        let ptr = unsafe { xpc_connection_create_from_endpoint(endpoint.as_ptr().cast()) };
        Self {
            // SAFETY: `xpc_connection_create_from_endpoint` returns a new connection with one
            // retain
            conn: unsafe { Retained::from_raw(ptr.cast()) },
        }
    }

    /// Creates a connection to the Mach service `name`.
    ///
    /// This corresponds to
    /// [`xpc_connection_create_mach_service`](libxpc_sys::xpc_connection_create_mach_service).
    #[doc(alias = "xpc_connection_create_mach_service")]
    #[inline]
    pub(crate) fn mach_service<T>(name: T) -> Self
    where
        T: AsRef<CStr>,
    {
        Self::create_mach_service(name.as_ref(), 0)
    }

    /// Creates a connection to the Mach service `name` in the system domain.
    ///
    /// This corresponds to
    /// [`xpc_connection_create_mach_service`](libxpc_sys::xpc_connection_create_mach_service) with
    /// [`XPC_CONNECTION_MACH_SERVICE_PRIVILEGED`](libxpc_sys::XPC_CONNECTION_MACH_SERVICE_PRIVILEGED).
    #[doc(alias = "xpc_connection_create_mach_service")]
    #[inline]
    pub(crate) fn privileged_mach_service(name: &CStr) -> Self {
        Self::create_mach_service(name, u64::from(XPC_CONNECTION_MACH_SERVICE_PRIVILEGED))
    }

    #[inline]
    pub(crate) fn connection(&self) -> &Connection {
        &self.conn
    }

    /// Requires the peer to satisfy the code-signing `requirement`. On a listener, it applies to
    /// every peer the listener accepts. libxpc treats a second call on one connection as a
    /// programming error.
    ///
    /// This corresponds to
    /// [`xpc_connection_set_peer_code_signing_requirement`](libxpc_sys::xpc_connection_set_peer_code_signing_requirement).
    ///
    /// # Errors
    ///
    /// Returns an [`io::ErrorKind::InvalidInput`] error for a `requirement` libxpc rejects. The
    /// message carries libxpc's code. For a code-signing requirement it can't parse, that is
    /// `EINVAL` on macOS 26 and a Security framework status such as `errSecCSReqInvalid` (-67052)
    /// on macOS 15.
    #[cfg(feature = "macos-12")]
    #[doc(alias = "xpc_connection_set_peer_code_signing_requirement")]
    pub(crate) fn set_peer_requirement(&self, requirement: PeerRequirement<'_>) -> io::Result<()> {
        let conn = self.conn.as_conn_ptr();
        // SAFETY: `conn` is a live connection that isn't active yet, as libxpc requires. Every
        // string is a C string and every object a live XPC object, and libxpc copies both.
        let code = unsafe {
            match requirement {
                PeerRequirement::CodeSigning(requirement) => {
                    xpc_connection_set_peer_code_signing_requirement(conn, requirement.as_ptr())
                }
                #[cfg(feature = "macos-14-4")]
                PeerRequirement::TeamIdentity(identifier) => {
                    xpc_connection_set_peer_team_identity_requirement(conn, nullable(identifier))
                }
                #[cfg(feature = "macos-14-4")]
                PeerRequirement::PlatformIdentity(identifier) => {
                    xpc_connection_set_peer_platform_identity_requirement(
                        conn,
                        nullable(identifier),
                    )
                }
                #[cfg(feature = "macos-14-4")]
                PeerRequirement::Entitlement(entitlement) => {
                    xpc_connection_set_peer_entitlement_exists_requirement(
                        conn,
                        entitlement.as_ptr(),
                    )
                }
                #[cfg(feature = "macos-14-4")]
                PeerRequirement::EntitlementValue(entitlement, value) => {
                    xpc_connection_set_peer_entitlement_matches_value_requirement(
                        conn,
                        entitlement.as_ptr(),
                        value.as_ptr(),
                    )
                }
                #[cfg(feature = "macos-14-4")]
                PeerRequirement::Lightweight(lwcr) => {
                    xpc_connection_set_peer_lightweight_code_requirement(conn, lwcr.as_ptr())
                }
            }
        };
        let hint = match requirement {
            PeerRequirement::CodeSigning(_) => "",
            #[cfg(feature = "macos-14-4")]
            _ => ", or this process has no code signature",
        };
        match code {
            0 => Ok(()),
            code => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("invalid peer requirement{hint} (libxpc returned {code})"),
            )),
        }
    }

    /// Requires the peer to satisfy `requirement`, if there is one, as
    /// [`set_peer_requirement`](Self::set_peer_requirement) does.
    #[cfg(feature = "macos-12")]
    pub(crate) fn require(self, requirement: Option<PeerRequirement<'_>>) -> io::Result<Self> {
        if let Some(requirement) = requirement {
            self.set_peer_requirement(requirement)?;
        }
        Ok(self)
    }

    /// Sets `handler` and activates the connection. `handler` runs on XPC's queue for each event,
    /// one event at a time.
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
    pub(crate) fn activate<F>(self, handler: F) -> Retained<Connection>
    where
        F: FnMut(&Connection, Event<'_>) + Send + 'static,
    {
        self.activate_with(|_| handler)
    }

    /// Calls `make_handler` with an owned reference to the connection, sets the handler it returns,
    /// and activates the connection. The handler runs on XPC's queue for each event.
    ///
    /// This corresponds to
    /// [`xpc_connection_set_event_handler`](libxpc_sys::xpc_connection_set_event_handler) and
    /// [`xpc_connection_activate`](libxpc_sys::xpc_connection_activate).
    ///
    /// # Aborts
    ///
    /// Aborts the process if the handler panics.
    #[doc(alias = "xpc_connection_activate")]
    pub(crate) fn activate_with<M, F>(self, make_handler: M) -> Retained<Connection>
    where
        M: FnOnce(Retained<Connection>) -> F,
        F: FnMut(&Connection, Event<'_>) + Send + 'static,
    {
        // A panic here still drops `self`, which activates the connection before its last release
        let mut handler = make_handler(self.conn.clone());
        let this = ManuallyDrop::new(self);
        // SAFETY: `this` is never dropped, so `conn` moves out exactly once
        let conn = unsafe { ptr::read(&raw const this.conn) };
        let handle = conn.clone();
        conn.set_event_handler(move |event| with_event(event, |event| handler(&handle, event)));
        conn.activate();
        conn
    }

    #[inline]
    fn create_mach_service(name: &CStr, flags: u64) -> Self {
        // SAFETY: `name` is a C string, and a null queue selects libxpc's default
        let ptr =
            unsafe { xpc_connection_create_mach_service(name.as_ptr(), ptr::null_mut(), flags) };
        Self {
            // SAFETY: `xpc_connection_create_mach_service` returns a new connection with one
            // retain
            conn: unsafe { Retained::from_raw(ptr.cast()) },
        }
    }
}

impl InactiveListener {
    /// Creates a listener without a name, which clients reach through its
    /// [`endpoint`](ListenerConnection::endpoint).
    ///
    /// This corresponds to [`xpc_connection_create`](libxpc_sys::xpc_connection_create).
    #[doc(alias = "xpc_connection_create")]
    #[inline]
    pub(crate) fn anonymous() -> Self {
        // SAFETY: A null name and queue create an anonymous listener on libxpc's default queue
        let ptr = unsafe { xpc_connection_create(ptr::null(), ptr::null_mut()) };
        Self(InactiveConnection {
            // SAFETY: `xpc_connection_create` returns a new connection with one retain
            conn: unsafe { Retained::from_raw(ptr.cast()) },
        })
    }

    /// Creates a listener on the Mach service `name`. The process's launchd plist must list `name`
    /// under `MachServices`.
    ///
    /// This corresponds to
    /// [`xpc_connection_create_mach_service`](libxpc_sys::xpc_connection_create_mach_service) with
    /// [`XPC_CONNECTION_MACH_SERVICE_LISTENER`](libxpc_sys::XPC_CONNECTION_MACH_SERVICE_LISTENER).
    #[doc(alias = "xpc_connection_create_mach_service")]
    #[inline]
    pub(crate) fn mach_service<T>(name: T) -> Self
    where
        T: AsRef<CStr>,
    {
        Self(InactiveConnection::create_mach_service(
            name.as_ref(),
            u64::from(XPC_CONNECTION_MACH_SERVICE_LISTENER),
        ))
    }

    /// Requires every peer the listener accepts to satisfy `requirement`, if there is one, as
    /// [`InactiveConnection::require`] does.
    #[cfg(feature = "macos-12")]
    pub(crate) fn require(self, requirement: Option<PeerRequirement<'_>>) -> io::Result<Self> {
        self.0.require(requirement).map(Self)
    }

    /// Sets `handler` and activates the listener, as [`InactiveConnection::activate`] does.
    ///
    /// # Aborts
    ///
    /// Aborts the process if `handler` panics.
    #[inline]
    pub(crate) fn activate<F>(self, handler: F) -> ListenerConnection
    where
        F: FnMut(&Connection, Event<'_>) + Send + 'static,
    {
        ListenerConnection(self.0.activate(handler))
    }
}

impl ListenerConnection {
    /// Returns an endpoint that clients connect to this listener through.
    ///
    /// This corresponds to [`xpc_endpoint_create`](libxpc_sys::xpc_endpoint_create).
    #[doc(alias = "xpc_endpoint_create")]
    #[inline]
    pub(crate) fn endpoint(&self) -> Retained<Endpoint> {
        // SAFETY: Only `InactiveListener`'s constructors make a listener, and both call an
        // `xpc_connection_create*` function, as libxpc requires. The endpoint comes with one
        // retain.
        unsafe { Retained::from_raw(xpc_endpoint_create(self.0.as_conn_ptr()).cast()) }
    }
}

impl Deref for ListenerConnection {
    type Target = Connection;

    #[inline]
    fn deref(&self) -> &Connection {
        &self.0
    }
}

impl Drop for InactiveConnection {
    #[inline]
    fn drop(&mut self) {
        // libxpc crashes when the last reference to a connection that was never activated goes,
        // and it tears down a cancelled peer only once the peer is activated
        self.conn.cancel();
        self.conn.set_event_handler(|_| {});
        self.conn.activate();
    }
}

impl Event<'_> {
    /// Converts an event handler's object to an [`Event`], or returns `None` for anything but a
    /// dictionary, a connection or one of libxpc's global errors.
    #[inline]
    fn from_object(event: &Object) -> Option<Event<'_>> {
        let ty = event.xpc_type();
        if ty == Ty::Dictionary.value() {
            // SAFETY: The event is a dictionary
            Some(Event::Message(unsafe { event.cast_unchecked() }))
        } else if ty == Ty::Connection.value() {
            Some(Event::Peer(InactiveConnection {
                // SAFETY: The event is a connection
                conn: Retained::retain(unsafe { event.cast_unchecked() }),
            }))
        } else if ty == Ty::Error.value() {
            // SAFETY: libxpc only delivers its global error objects to event handlers
            Some(Event::Error(unsafe { Error::from_global(event) }))
        } else {
            None
        }
    }
}

/// Calls `f` with the event, unless it is a kind of object no handler receives.
#[inline]
fn with_event(object: &Object, f: impl FnOnce(Event<'_>)) {
    if let Some(event) = Event::from_object(object) {
        f(event);
    }
}

/// Lets an event handler block run a `FnMut`. Debug builds panic if two calls overlap, which
/// aborts the process.
struct Serial<F> {
    handler: UnsafeCell<F>,
    #[cfg(debug_assertions)]
    running: AtomicBool,
}

impl<F: FnMut(&Object)> Serial<F> {
    #[inline]
    fn new(handler: F) -> Self {
        Self {
            handler: UnsafeCell::new(handler),
            #[cfg(debug_assertions)]
            running: AtomicBool::new(false),
        }
    }

    /// # Safety
    ///
    /// No other call may run at the same time.
    #[inline]
    unsafe fn call(&self, event: &Object) {
        #[cfg(debug_assertions)]
        assert!(
            !self.running.swap(true, Ordering::Acquire),
            "an event handler ran while another call to it was running"
        );
        // SAFETY: The caller guarantees this is the only access
        unsafe { (*self.handler.get())(event) };
        #[cfg(debug_assertions)]
        self.running.store(false, Ordering::Release);
    }
}

/// Lets a reply block, which libxpc sees as reusable, run a `FnOnce`.
struct TakeOnce<F>(UnsafeCell<Option<F>>);

impl<F: FnOnce(Result<&Dictionary, Error>)> TakeOnce<F> {
    /// Calls the function with a reply or error, unless an earlier call already took it.
    ///
    /// # Safety
    ///
    /// No other call may run at the same time.
    #[inline]
    unsafe fn deliver(&self, event: &Object) {
        if let Some(reply) = reply_event(event) {
            // SAFETY: The caller guarantees this is the only access
            if let Some(handler) = unsafe { (*self.0.get()).take() } {
                handler(reply);
            }
        }
    }
}

impl<F: FnOnce()> TakeOnce<F> {
    /// Calls the function, unless an earlier call already took it.
    ///
    /// # Safety
    ///
    /// No other call may run at the same time.
    #[inline]
    unsafe fn run(&self) {
        // SAFETY: The caller guarantees this is the only access
        if let Some(barrier) = unsafe { (*self.0.get()).take() } {
            barrier();
        }
    }
}

/// Converts a reply handler's object to the reply or error, or returns `None` for any other object.
#[inline]
fn reply_event(event: &Object) -> Option<Result<&Dictionary, Error>> {
    let ty = event.xpc_type();
    if ty == Ty::Dictionary.value() {
        // SAFETY: The event is a dictionary
        Some(Ok(unsafe { event.cast_unchecked() }))
    } else if ty == Ty::Error.value() {
        // SAFETY: libxpc only delivers its global error objects to reply handlers
        Some(Err(unsafe { Error::from_global(event) }))
    } else {
        None
    }
}

/// Whether a connection is closed, shared by its `PeerConnection` and every `Sender`.
///
/// It holds an `Arc` as a raw pointer because clippy's `mutable_key_type` sees through `Arc` to
/// the atomic and flags every `HashSet<Sender>`, though a sender's hash and equality never read
/// this flag.
pub(crate) struct ClosedFlag(NonNull<AtomicBool>);

// SAFETY: The flag is an `Arc<AtomicBool>`, which is `Send` and `Sync`
unsafe impl Send for ClosedFlag {}
// SAFETY: As above
unsafe impl Sync for ClosedFlag {}

impl ClosedFlag {
    pub(crate) fn new() -> Self {
        let flag = Arc::into_raw(Arc::new(AtomicBool::new(false)));
        // SAFETY: `Arc::into_raw` never returns null
        Self(unsafe { NonNull::new_unchecked(flag.cast_mut()) })
    }

    #[inline]
    pub(crate) fn is_set(&self) -> bool {
        // SAFETY: `self` holds one strong count, so the `AtomicBool` is live
        unsafe { self.0.as_ref() }.load(Ordering::Acquire)
    }

    #[inline]
    pub(crate) fn set(&self) {
        // SAFETY: As in `is_set`
        unsafe { self.0.as_ref() }.store(true, Ordering::Release);
    }
}

impl Clone for ClosedFlag {
    #[inline]
    fn clone(&self) -> Self {
        // SAFETY: The pointer came from `Arc::into_raw`, and `self` holds a strong count
        unsafe { Arc::increment_strong_count(self.0.as_ptr()) };
        Self(self.0)
    }
}

impl Drop for ClosedFlag {
    #[inline]
    fn drop(&mut self) {
        // SAFETY: The pointer came from `Arc::into_raw`, and `self` gives up its strong count
        unsafe { Arc::decrement_strong_count(self.0.as_ptr()) };
    }
}

#[cfg(test)]
pub(crate) fn anonymous_listener() -> InactiveListener {
    InactiveListener::anonymous()
}

/// Connects to a listener through its endpoint.
#[cfg(test)]
pub(crate) fn connect_to(listener: &ListenerConnection) -> InactiveConnection {
    InactiveConnection::from_endpoint(&listener.endpoint())
}

#[cfg(test)]
mod tests;
