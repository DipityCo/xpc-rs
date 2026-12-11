# libxpc-sys

Raw Rust bindings to libxpc, generated from the macOS 26.5 SDK headers. Every function is `unsafe`, and the caller manages reference counts, null pointers and threads.

Item docs come from the SDK headers. Generated notes may add an item's macOS availability, whether a returned object is new or borrowed, which pointers may be null, a block type's C signature and a link to Apple's documentation.

For a safe API, use [`xpc`](https://crates.io/crates/xpc).

Licensed under either of Apache License, Version 2.0 or MIT license at your option. The item docs taken from the SDK headers are Apple's copyright and come under the Xcode license.
