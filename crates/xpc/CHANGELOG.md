# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.2.1](https://github.com/DipityCo/xpc-rs/compare/xpc-v0.2.0...xpc-v0.2.1) - 2026-12-22

### Added

- add launch event streams

## [0.2.0](https://github.com/DipityCo/xpc-rs/compare/xpc-v0.1.0...xpc-v0.2.0) - 2026-12-16

### Added

- add send_message_with_reply_timeout
- add typed lightweight code requirements
- read messages as Rust values with generic get_as and try_get_as
- [**breaking**] gate libxpc APIs newer than macOS 11 behind macos-* features
- build messages from Rust values with generic insert and push
- add a transaction guard that keeps a service from counting as idle
- serialize untyped values and give XPC types serde forms
- convert serde types to and from XPC dictionaries

### Fixed

- cache data bytes where data is created so Data stays Sync

### Other

- read requirement facts with get_as
- make entitlement existence checks explicit
- run the entitlement tests only when named
- check entitlement enforcement against a signed peer in CI
- use the xpc README as the repository README
- relicense under MIT OR Apache-2.0
- test, cover and lint every combination of xpc's features
- read serde scalars without deserialize_any
- read the peer's PID once in pid()
- return xpc_retain's result from Retained::retain
- drop futures' macros from the test dependencies
- show how to amend a built dictionary

## [0.1.0](https://github.com/DipityCo/xpc-rs/releases/tag/xpc-v0.1.0) - 2026-12-06

### Added

- [**breaking**] require a peer's team, platform identity, entitlement or lightweight code requirement
- require a peer's code signature on anonymous listeners and endpoint connections
- add get_endpoint to Dictionary and Array
- add name and invalidation_reason to listeners
- take FnMut + Send connection handlers
- add backpressure to the stream layer
- add connection details and send_barrier
- add anonymous listeners and endpoints
- add peer validation
- expose raw pointers for calls the crate doesn't wrap
- make XPC object types Sync
- add iteration, equality and builder traits
- [**breaking**] return None from typed getters for missing values
- [**breaking**] rename String::as_str to to_str, and add to_c_str and Display
- [**breaking**] rename Error::description to message
- add owned connection senders
- add xpc and libxpc-sys

### Fixed

- mark the stream PeerConnection and Listener must_use
- settle a stream's pending count when its Reply or Barrier drops
- lock received messages nested in a described container
- settle a stream's pending count before its reply or barrier resolves
- keep a panic in activate_with's make_handler from crashing

### Other

- release when any commit in a push merged the release PR
- read a stream's suspended flag under its lock
- check the oldest macOS's symbols, run ThreadSanitizer and build docs as docs.rs does
- support the oldest macOS that GitHub's runners offer, now macOS 15
- correct listener and barrier docs, and list anonymous listeners
- pin the void block's encoding and check that Endpoint is Sync
- [**breaking**] rename Message and MessageRef to Value and ValueRef
- fix review findings on the Sender, ReplyBuilder and listen docs
- say the sealed traits are sealed, and that the panic is for a connection itself
- add examples to Dictionary, Array, create_reply, ReplyBuilder and listen
- explain Retained's ownership and threading, with a thread example
- compile the README example, and name the stream feature and MachServices
- handle the reply's Result in the front-page client example
- explain that the callback and stream APIs share type names
- drop the tokio comparison from the Sender doc
- say how each Sender send fails after close, and add Aborts sections
- warn that dropping an accepted PeerConnection cancels the client
- say that connect and listen never fail, and where a bad name shows up
- say what a stream's error items mean and when it ends
- serve stream clients concurrently in the server example
- show how runtime text becomes a key or string value
- run CI on GitHub's macOS runners
