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
//!   [`Requirement`](connection::Requirement) on the builders in both forms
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
//! [`sys`] is part of this crate's API. The crate moves to a `libxpc-sys` release that changes or
//! removes items only in a breaking release of its own, so code that calls through [`sys`] breaks
//! no sooner than other code that uses this crate.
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
//! let request = Dictionary::builder().insert_string(c"hello", c"hi").build();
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
//! - `stream`, on by default, enables [`connection::stream`].
//!
//! ## Supported macOS versions
//!
//! The crate supports the oldest macOS release that GitHub's hosted runners offer, and every later
//! release. That is macOS 15 today. CI runs the tests on the oldest and the newest runner, and the
//! supported floor rises when GitHub retires its oldest macOS runner.
//!
//! The crate doesn't check the macOS version, so it builds and runs on older releases that have
//! every libxpc function it calls. Those releases aren't tested regularly.
//!
//! ## Minimum supported Rust version
//!
//! The crate builds with Rust 1.90 and later. Raising the minimum needs a release that bumps the
//! minor version, such as 0.1 to 0.2, and never happens in a patch release.

#![cfg_attr(docsrs, feature(doc_cfg))]
#![cfg_attr(
    not(feature = "stream"),
    allow(
        rustdoc::broken_intra_doc_links,
        reason = "the docs link to `connection::stream`, which needs the `stream` feature"
    )
)]

#[expect(unsafe_code, reason = "implements the Apple block ABI")]
mod block;
pub mod connection;
#[expect(unsafe_code, reason = "reads libxpc's error objects")]
pub mod error;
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

/// Raw bindings to libxpc, for calls this crate doesn't wrap.
pub use libxpc_sys as sys;
#[cfg(test)]
mod tests;

/// Compiles the README's examples as doctests.
#[cfg(all(doctest, feature = "stream"))]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;
