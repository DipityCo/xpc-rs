//! The protocol between `counter-service` and the `counter` client.
//!
//! Each request carries an [`OP`] and gets a reply:
//!
//! | `OP` | Request keys | Reply keys |
//! |---|---|---|
//! | `incr` | [`NAME`], and [`BY`] or 1 | [`VALUE`], the new value |
//! | `get` | [`NAME`] | [`VALUE`], or [`ERROR`] for an unknown counter |
//! | `watch` | none | none |
//!
//! After `watch`, the service sends the connection a one-way message with [`NAME`] and
//! [`VALUE`] each time a counter changes.

use std::ffi::CStr;

pub const SERVICE: &CStr = c"com.example.counter";

pub const OP: &CStr = c"op";
pub const NAME: &CStr = c"name";
pub const BY: &CStr = c"by";
pub const VALUE: &CStr = c"value";
pub const ERROR: &CStr = c"error";
