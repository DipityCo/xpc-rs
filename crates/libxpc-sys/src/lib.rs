//! Raw bindings to Apple's [XPC](https://developer.apple.com/documentation/xpc), generated from the
//! macOS SDK headers.
//!
//! Every function is `unsafe`, and callers manage reference counts, null pointers and threads
//! themselves. The [`xpc`](https://docs.rs/xpc) crate is a safe wrapper.
//!
//! ## Item docs
//!
//! Item docs come from the HeaderDoc comments in the SDK headers. Generated notes may add:
//!
//! - an item's macOS availability, when that is newer than every macOS Rust supports;
//! - that the headers give no availability, for the few items without it;
//! - for a function that returns an XPC object, whether the caller must release it with
//!   [`xpc_release`];
//! - whether a returned pointer may be null;
//! - which pointer parameters may be null;
//! - the C type of a block type;
//! - a link to Apple's documentation.
//!
//! A rich error written to an `error_out` parameter is a new reference, which the caller releases.
//! Every symbol is linked strongly, so a binary that uses an item newer than the macOS it runs on
//! fails to launch.
//!
//! ## Blocks
//!
//! Block parameters are `*mut c_void` pointers to blocks built to the
//! [Apple block ABI](https://clang.llvm.org/docs/Block-ABI-Apple.html). [`_NSConcreteStackBlock`] is
//! the `isa` of a block on the stack.
//!
//! ## Macros
//!
//! C macros that name a global, such as `XPC_TYPE_DICTIONARY`, have no binding, and
//! `&raw const _xpc_type_dictionary` takes the global's address instead. [`XPC_ARRAY_APPEND`]
//! replaces the C macro of the same name.
//!
//! ## Versioning
//!
//! The bindings follow the SDK they're generated from. While the crate is 0.x, a regeneration that
//! only adds items is a patch release, such as 0.1.0 to 0.1.1, and one that changes or removes any
//! item is a minor release, such as 0.1 to 0.2. After 1.0, additions are minor releases, and
//! changes or removals are major ones.
//!
//! ## Minimum supported Rust version
//!
//! The crate builds with Rust 1.90 and later. Raising the minimum needs a release that bumps the
//! minor version, such as 0.1 to 0.2, and never happens in a patch release.

#![no_std]
#![allow(non_camel_case_types, non_snake_case, non_upper_case_globals)]
#![allow(clippy::all, clippy::pedantic)]

include!("bindings.rs");

// libxpc lives in libSystem, which std links on its own but `no_std` builds don't
#[link(name = "System", kind = "dylib")]
unsafe extern "C" {
    /// The `isa` of a block literal on the stack. A function that keeps a block copies it, so a
    /// stack block only needs to outlive the call that takes it.
    pub static _NSConcreteStackBlock: [*const ::core::ffi::c_void; 32];
}

/// `xpc_array_set_*` appends instead of replacing when given this index.
pub const XPC_ARRAY_APPEND: usize = usize::MAX;
