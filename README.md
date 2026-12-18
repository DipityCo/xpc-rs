# xpc

[![CI](https://github.com/DipityCo/xpc-rs/actions/workflows/ci.yml/badge.svg?branch=master)](https://github.com/DipityCo/xpc-rs/actions/workflows/ci.yml)
[![crates.io](https://img.shields.io/crates/v/xpc.svg)](https://crates.io/crates/xpc)
[![docs.rs](https://img.shields.io/docsrs/xpc)](https://docs.rs/xpc)
[![MSRV](https://img.shields.io/crates/msrv/xpc.svg)](https://crates.io/crates/xpc)

Safe Rust bindings to libxpc, the macOS library for messages between processes. It supports macOS 11.0 and later, and APIs from later releases sit behind `macos-*` features.

```rust
use xpc::{connection::stream::PeerConnection, message::Dictionary};

async fn ask() -> Result<(), xpc::error::Error> {
    let client = PeerConnection::connect(c"com.example.echo");
    let request = Dictionary::builder().insert(c"hello", c"hi").build();
    let reply = client.send_message_with_reply(request).await?;
    println!("{reply:?}");
    Ok(())
}
```

The example uses the async API in `xpc::connection::stream`, which the `stream` feature enables. The feature is on by default. The callback API in `xpc::connection` needs no feature, and uses the same type names.

The `serde` feature, off by default, adds `xpc::message::serde`, which converts serde types to and from dictionaries.

The `macos-*` features, off by default, enable the wrappers for libxpc APIs that releases after macOS 11.0 introduced, such as peer requirements, as [Supported macOS versions](#supported-macos-versions) describes. Under `macos-14-4`, `connection::LightweightRequirement` builds a lightweight code requirement from typed facts, such as the peer's team, signing identifier and entitlements, and combines requirements with `any` and `all`.

A launchd job that lists `LaunchEvents` in its plist, such as a USB device appearing or a notification posting, receives each event through `xpc::event_stream`.

A service's launchd plist must list its name under `MachServices`, or listening on it fails with `ConnectionInvalid`. The repository's `examples/` directory has a launchd service and its client. [`libxpc-sys`](https://crates.io/crates/libxpc-sys) has the raw bindings.

## Supported macOS versions

The crate supports macOS 11.0 and later, the oldest release Rust supports on Apple Silicon. A libxpc API that a later release introduced sits behind a feature named for that release, such as `macos-12` or `macos-14-4`. Each feature enables the ones before it, and the docs mark each gated item with the feature it needs.

A feature sets the oldest macOS the build targets, and the crate may use that release's libxpc APIs anywhere, in ungated items too. Under `macos-12`, for example, `Error::kind` recognises `ErrorKind::PeerCodeSigningRequirement`. libxpc's symbols are linked strongly, so a binary built with a feature can fail to load on an older macOS. The features don't change the deployment target that rustc links with. Cargo unifies features across the build, so a dependency that enables one raises the floor of the whole binary, and a library should forward these features rather than enable them.

A test lists the libxpc symbols its own binary imports and fails if the SDK headers date one later than the newest enabled feature's release, or later than macOS 11.0 when no feature is on.

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in this project by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
