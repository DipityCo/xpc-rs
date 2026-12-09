# xpc-rs

Rust bindings to libxpc, the macOS library for messages between processes, for macOS 11.0 and later. APIs newer than macOS 11.0 sit behind `macos-*` features, as the [`xpc` README](crates/xpc/README.md#supported-macos-versions) describes.

| Crate | Contents |
|---|---|
| [`xpc`](crates/xpc) | Safe API, with callback and async forms of each connection type |
| [`libxpc-sys`](crates/libxpc-sys) | Raw bindings generated from the macOS SDK headers |

- [`examples/`](examples) has a launchd service and its client.

Licensed under MPL-2.0.
