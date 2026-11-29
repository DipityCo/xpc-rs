# Roadmap

`xpc` aims to be a safe, zero-cost Rust wrapper for all of libxpc's public API.

## Scope

- Cover every exported function in libxpc's public headers. The macOS 26.5 SDK declares 167, and `libxpc-sys` binds all but two. `xpc_string_create_with_format_and_arguments` takes a `va_list`, which Rust can't build on stable, and libxpc doesn't export `xpc_debugger_api_misuse_info`.
- Leave out private APIs such as Mach port objects and `xpc_pipe_routine`. Apple can change them without notice, and App Store review rejects apps that use them.
- Ship complete raw bindings first, then grow safe coverage one type at a time.

## Crate layout

| Crate | Contents | `unsafe` |
|---|---|---|
| `libxpc-sys` | Pre-generated bindings for every exported function, type and constant | Every function is `unsafe` to call |
| `xpc` | Safe API built on `libxpc-sys` | Allowed only in internal FFI modules |

- Regenerate bindings with `cargo run --manifest-path crates/libxpc-sys/generate/Cargo.toml` and commit the output. Users then need no libclang, and docs.rs can build the docs.
- Deny `unsafe_code` at the `xpc` crate root and allow it only in the internal modules that call `libxpc-sys`.
- Keep `unsafe fn` out of the public API.

## Design principles

- Per-message paths do no work a C caller wouldn't, except where safe code needs it to stay free of undefined behavior. The exceptions are:
  - array bounds checks;
  - one `xpc_dictionary_get_remote_connection` call per send, copy or reply, to learn whether a message was received;
  - a lock around sending or replying to a received message;
  - a copy of a received message before a blocking send;
  - an `Option` check that keeps a reply handler from running twice.
- Non-generic wrappers are `#[inline]`, so calls compile straight to libxpc in the caller's crate.
- A borrowed `&Data` points at the `xpc_object_t` itself, with no wrapper in between.
- `Retained<T>` owns one retain and gives every type `Clone`, `Deref` and `Drop`.
- Reads borrow XPC's buffers instead of copying them.
- Input from a peer never causes a panic.
- In `connection` and `connection::stream`, dropping the owning handle cancels the connection, and handlers borrow their `PeerConnection`. Both forbid `unsafe`.
- The shared modules, `message`, `object`, `rc` and `error`, hold data and the operations libxpc ties to it, such as sending a reply on its request's connection.
- The callback API in `connection` is the zero-cost core. Its handlers run on XPC's queue and borrow each event.
- Each callback API has an async form in a `stream` submodule beside it, with the same type names, such as `connection::stream::PeerConnection`. The default `stream` feature enables every such submodule. The async form costs one retain and one queue node per message.
- Async APIs use `futures` traits and work with any runtime.
- `xpc` supports macOS 12 and later. APIs that need a newer macOS sit behind per-version cargo features.
- Tests cover every line, region and function of library code, as `cargo llvm-cov` measures it. Each module keeps its tests in its own `tests.rs`, which the coverage report leaves out.

## 0.1: first public release

### Foundations

Changing these after release breaks users, so they come first.

- [x] Adopt the `Retained<T>` / `&T` object model
- [x] Mark `Message` and `MessageRef` as `#[non_exhaustive]`
- [x] Make `Error` a pointer to libxpc's global error object, with a `#[non_exhaustive]` `ErrorKind`
- [x] Make `Object` public with a checked `downcast`
- [x] Build dictionaries through an unshared builder
- [x] Build arrays through an unshared builder
- [x] Treat built or received objects as immutable
- [x] Set the minimum macOS version to 12
- [ ] Add per-version cargo features for APIs newer than macOS 12, such as `macos-14`
- [x] Split out `libxpc-sys` with pre-generated bindings for the full public SDK
- [x] Build handler blocks in the crate instead of depending on `block2`, which links Foundation into every binary
- [x] Deny `unsafe_code` outside the modules that wrap libxpc, and require a `SAFETY` comment on every unsafe block

### Robustness

- [x] Return `Object` instead of panicking on types the crate doesn't wrap
- [x] Stop blocking on XPC queues
- [ ] Add backpressure to the stream layer by suspending a connection while its consumer falls behind

### Features

- [x] Add the value types peers commonly send: null, bool, int64, uint64, double, date, uuid and fd
- [x] Add typed getters, which never allocate, and typed inserts, which cost what libxpc's set functions do
- [ ] Add iteration for dictionaries and arrays, reading an array's count once rather than per element
- [ ] Add typed accessors for nested values and file descriptors on dictionaries and arrays, with `xpc_*_get_dictionary`, `xpc_*_get_array`, `xpc_*_dup_fd` and `xpc_*_set_fd`
- [ ] Implement `PartialEq`, `Eq` and `Hash` for XPC objects with `xpc_equal` and `xpc_hash`
- [ ] Implement `FromIterator` and `Extend` for the builders
- [x] Support request and reply with `xpc_dictionary_create_reply` and an async `send_message_with_reply`
- [x] Send a reply on its request's connection through `ReplyBuilder::send`, so any task can answer
- [ ] Add peer validation
  - Set code-signing requirements with `xpc_connection_set_peer_code_signing_requirement` (macOS 12)
  - Name the code-signing failure in `ErrorKind`
  - Expose the peer's pid, effective user and group IDs, and audit session ID
  - Support `XPC_CONNECTION_MACH_SERVICE_PRIVILEGED` so clients only connect to services in the system domain
- [ ] Support anonymous listeners and endpoints, the only way to pass a connection in a message
  - Add an `Endpoint` type
  - Carry connections in messages with `xpc_*_set_connection` and `xpc_*_create_connection`
- [ ] Expose a connection's service name and invalidation reason with `xpc_connection_get_name` and `xpc_connection_copy_invalidation_reason`
- [ ] Add `send_barrier`, which runs a closure once every message sent before it has gone out
- [ ] Add `connection::stream::PeerConnection::split`, so one task can read while others send
- [ ] Optionally support app-bundled XPC services with `xpc_connection_create` and `xpc_main`

### Release housekeeping

- [x] Add integration tests that pair an anonymous listener with an endpoint in one process
- [ ] Run the tests on GitHub's macOS runners, for both arm64 and x86_64
- [ ] Regenerate `libxpc-sys` in CI and fail if the result differs from the committed bindings
- [x] Add `README.md`, which the manifest's `readme` key names
- [ ] Push to github.com/jakedipity/xpc-rs
- [x] Write crate-level docs, document every public item, and give each layer an example

## After 0.1

Each area ships in its own minor release.

| Area | API | Minimum macOS |
|---|---|---|
| Shared memory | `xpc_shmem_*` | Any supported |
| Background activities | `xpc_activity_*` | Any supported |
| Launch event streams | `xpc_set_event_stream_handler` | Any supported |
| Transactions | `xpc_transaction_begin`, `xpc_transaction_end` | Any supported |
| Target queues | `xpc_connection_set_target_queue`, which needs a dispatch queue type | Any supported |
| serde | Serialize and deserialize XPC objects | Any supported |
| `Debug` output | `xpc_copy_description` | Any supported |
| Sessions | `xpc_session_*` | 13 |
| Rich errors | `xpc_rich_error_*` | 13, with sessions |
| Listeners | `xpc_listener_*` | 14 |
| Entitlement, team and platform checks | `xpc_connection_set_peer_*_requirement` | 14.4 |
| IncomingConnection requirement objects | `xpc_peer_requirement_*`, `xpc_*_set_peer_requirement` | 26 |
