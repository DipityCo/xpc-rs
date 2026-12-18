//! Safe bindings to Apple's [XPC](https://developer.apple.com/documentation/xpc), the
//! macOS library for messages between processes.
//!
//! A service registers a Mach service name with launchd, which starts the service when a
//! client first connects. Client and service exchange messages over the connection. Each
//! message is a [`Dictionary`](message::Dictionary) of typed values, and a request can carry
//! a reply back to the client that sent it.
//!
//! XPC objects are reference counted. A borrowed object is a plain reference, such as
//! `&Dictionary`, and a [`Retained`](rc::Retained) owns one reference. A handler borrows
//! each message for the length of its call, and [`to_owned`](ToOwned::to_owned) keeps one
//! longer.
//!
//! Handlers run on XPC's threads. A connection delivers its events one at a time, so its
//! handler is `FnMut` and can keep state in its captures without a lock. Handlers of different
//! connections run in parallel, so state they share still needs one. A panic in any handler
//! aborts the process.
//!
//! ## XPC features
//!
//! - Connections to launchd Mach services, with callback and async forms: [`connection`]
//! - Anonymous listeners, which clients reach through an [`Endpoint`](message::Endpoint) that a
//!   message carries: [`Listener::anonymous`](connection::Listener::anonymous)
//! - Messages of typed XPC values: [`message`]
//! - Peer validation by code signature, team, entitlement and credentials, through a
//!   [`Requirement`](connection::Requirement) on the builders in both forms, behind the `macos-12`
//!   and `macos-14-4` features. Under `macos-14-4`, a
//!   [`LightweightRequirement`](connection::LightweightRequirement) combines code-signing facts
//!   and entitlement checks into one requirement.
//! - Transactions that keep a service from counting as idle while it works: [`service`]
//! - Launch events, such as a USB device appearing, for the launchd job that lists them:
//!   [`event_stream`]
//!
//! ## Callbacks or streams
//!
//! Each connection type comes in two forms with the same name. The [`connection`] types call a
//! handler on XPC's queue for each event. The [`connection::stream`] types, behind the default
//! `stream` feature, yield the same events as async streams that run on any executor. Code that
//! uses both forms imports the module and writes `stream::PeerConnection`.
//!
//! | Type | Callbacks | Streams |
//! |---|---|---|
//! | Client connection | [`connection::PeerConnection`] | [`connection::stream::PeerConnection`] |
//! | Listener | [`connection::Listener`] | [`connection::stream::Listener`] |
//! | Sender | [`connection::Sender`] | [`connection::stream::Sender`] |
//! | Connection builder | [`connection::PeerConnectionBuilder`] | [`connection::stream::PeerConnectionBuilder`] |
//! | Endpoint connection builder | [`connection::EndpointConnectionBuilder`] | [`connection::stream::EndpointConnectionBuilder`] |
//! | Listener builder | [`connection::ListenerBuilder`] | [`connection::stream::ListenerBuilder`] |
//!
//! ## Raw bindings
//!
//! [`sys`] re-exports the raw bindings for calls this crate doesn't wrap. An object's
//! `as_ptr`, [`Object::from_ptr`](object::Object::from_ptr), and
//! [`Retained::from_raw`](rc::Retained::from_raw) and [`into_raw`](rc::Retained::into_raw) move
//! objects between the two.
//!
//! ## Examples
//!
//! A client that sends a request and waits for its reply:
//!
//! ```no_run
//! use xpc::{connection::PeerConnection, message::Dictionary};
//!
//! # fn main() -> Result<(), xpc::error::Error> {
//! let connection = PeerConnection::connect(c"com.example.echo", |_connection, message| {
//!     println!("the service sent {message:?}");
//! });
//! let request = Dictionary::builder().insert(c"hello", c"hi").build();
//! let reply = connection.send_message_with_reply_sync(&request)?;
//! println!("{reply:?}");
//! # Ok(())
//! # }
//! ```
//!
//! A service that echoes each request back:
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
//!
//! The service's launchd plist must list `com.example.echo` under `MachServices`.
//!
//! ## Crate features
//!
//! - `stream`, on by default, enables [`connection::stream`] and [`event_stream::stream`].
//! - `serde` enables [`message::serde`], which converts serde types to and from dictionaries.
//! - The `macos-*` features enable the wrappers for libxpc APIs that their macOS release
//!   introduced, as [Supported macOS versions](#supported-macos-versions) describes.
//!
//! ## Supported macOS versions
//!
//! The crate supports macOS 11.0 and later, the oldest release Rust supports on Apple Silicon. A
//! libxpc API that a later release introduced sits behind a feature named for that release, such
//! as `macos-12` or `macos-14-4`. Each feature enables the ones before it, and the docs mark each
//! gated item with the feature it needs.
//!
//! A feature sets the oldest macOS the build targets, and the crate may use that release's libxpc
//! APIs anywhere, in ungated items too. Under `macos-12`, for example,
//! [`Error::kind`](error::Error::kind) recognises
//! [`ErrorKind::PeerCodeSigningRequirement`](error::ErrorKind::PeerCodeSigningRequirement).
//! libxpc's symbols are linked strongly, so a binary built with a feature can fail to load on an
//! older macOS. The features don't change the deployment target that rustc links with. Cargo
//! unifies features across the build, so a dependency that enables one raises the floor of the
//! whole binary, and a library should forward these features rather than enable them.
//!
//! A test lists the libxpc symbols its own binary imports and fails if the SDK headers date one
//! later than the newest enabled feature's release, or later than macOS 11.0 when no feature is on.

#![cfg_attr(docsrs, feature(doc_cfg))]
#![cfg_attr(
    not(all(feature = "stream", feature = "serde", feature = "macos-14-4")),
    allow(
        rustdoc::broken_intra_doc_links,
        reason = "the docs link to items that need the `stream`, `serde` and `macos-*` features"
    )
)]

#[expect(unsafe_code, reason = "implements the Apple block ABI")]
mod block;
pub mod connection;
#[expect(unsafe_code, reason = "reads libxpc's error objects")]
pub mod error;
#[expect(unsafe_code, reason = "sets libxpc's event stream handlers")]
pub mod event_stream;
#[expect(unsafe_code, reason = "calls libxpc's connection functions")]
mod low_level;
#[expect(unsafe_code, reason = "calls libxpc's value functions")]
pub mod message;
#[expect(
    unsafe_code,
    reason = "calls libxpc's functions for objects of any type"
)]
pub mod object;
#[expect(unsafe_code, reason = "retains and releases libxpc objects")]
pub mod rc;
#[expect(unsafe_code, reason = "calls libxpc's transaction functions")]
pub mod service;

/// Raw bindings to libxpc, for calls this crate doesn't wrap.
pub use libxpc_sys as sys;
#[cfg(test)]
mod tests;

/// Compiles the README's examples as doctests.
#[cfg(all(doctest, feature = "stream"))]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;
