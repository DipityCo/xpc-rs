# xpc-rs

Rust bindings to libxpc, the macOS library for messages between processes, for macOS 11.0 and later. APIs newer than macOS 11.0 sit behind `macos-*` features, as the [`xpc` README](crates/xpc/README.md#supported-macos-versions) describes.

| Crate | Contents |
|---|---|
| [`xpc`](crates/xpc) | Safe API, with callback and async forms of each connection type |
| [`libxpc-sys`](crates/libxpc-sys) | Raw bindings generated from the macOS SDK headers |

- [`examples/`](examples) has a launchd service and its client.

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in this project by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
