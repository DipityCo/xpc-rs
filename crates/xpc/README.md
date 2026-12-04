# xpc

Safe Rust bindings to libxpc, the macOS library for messages between processes. It requires macOS 12 or later.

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

Licensed under MPL-2.0.
