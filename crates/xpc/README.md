# xpc

Safe Rust bindings to libxpc, the macOS library for messages between processes. It supports macOS 15 and later.

```rust
use xpc::{connection::stream::PeerConnection, message::Dictionary};

async fn ask() -> Result<(), xpc::error::Error> {
    let client = PeerConnection::connect(c"com.example.echo");
    let request = Dictionary::builder().insert_string(c"hello", c"hi").build();
    let reply = client.send_message_with_reply(request).await?;
    println!("{reply:?}");
    Ok(())
}
```

The example uses the async API in `xpc::connection::stream`, which the `stream` feature enables. The feature is on by default. The callback API in `xpc::connection` needs no feature, and uses the same type names.

A service's launchd plist must list its name under `MachServices`, or listening on it fails with `ConnectionInvalid`. The repository's `examples/` directory has a launchd service and its client. [`libxpc-sys`](https://crates.io/crates/libxpc-sys) has the raw bindings.

## Supported macOS versions

The crate supports the oldest macOS release that GitHub's hosted runners offer, and every later release. That is macOS 15 today. CI runs the tests on the oldest and the newest runner, and the supported floor rises when GitHub retires its oldest macOS runner.

The crate doesn't check the macOS version, so it builds and runs on older releases that have every libxpc function it calls. Those releases aren't tested regularly.

## Minimum supported Rust version

The crate builds with Rust 1.90 and later. Raising the minimum needs a release that bumps the minor version, such as 0.1 to 0.2, and never happens in a patch release.

Licensed under MPL-2.0.
