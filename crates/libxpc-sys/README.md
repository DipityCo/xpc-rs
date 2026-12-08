# libxpc-sys

Raw Rust bindings to libxpc, generated from the macOS 26.5 SDK headers. Every function is `unsafe`, and the caller manages reference counts, null pointers and threads.

Item docs come from the SDK headers. Generated notes may add an item's macOS availability, whether a returned object is new or borrowed, which pointers may be null, a block type's C signature and a link to Apple's documentation.

For a safe API, use [`xpc`](https://crates.io/crates/xpc).

## Versioning

The bindings follow the SDK they're generated from. While the crate is 0.x, a regeneration that only adds items is a patch release, such as 0.1.0 to 0.1.1, and one that changes or removes any item is a minor release, such as 0.1 to 0.2. After 1.0, additions are minor releases, and changes or removals are major ones.

## Minimum supported Rust version

The crate builds with Rust 1.90 and later. Raising the minimum needs a release that bumps the minor version, such as 0.1 to 0.2, and never happens in a patch release.

Licensed under MPL-2.0.
