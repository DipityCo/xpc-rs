# xpc-rs

Rust bindings to libxpc, the macOS library for messages between processes, for macOS 12 and later.

| Crate | Contents |
|---|---|
| [`xpc`](crates/xpc) | Safe API, with callback and async forms of each connection type |
| [`libxpc-sys`](crates/libxpc-sys) | Raw bindings generated from the macOS SDK headers |

- [`examples/`](examples) has a launchd service and its client.

Licensed under MPL-2.0.
