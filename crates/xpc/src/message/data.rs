use std::ops::ControlFlow;

use libxpc_sys::{xpc_data_create, xpc_data_get_bytes_ptr, xpc_data_get_length};

use crate::{
    message::ValueRef,
    rc::{Retained, xpc_object},
};

xpc_object! {
    /// XPC data.
    ///
    /// # Sharing between threads
    ///
    /// libxpc finds a data object's bytes on the first read and caches the pointer without
    /// synchronizing, so two threads racing that first read can see a null pointer. This crate
    /// guarantees `Sync` anyway, because it makes the first read wherever data is created, before
    /// another thread can reach it. That's [`Data::new`] and the builders, a lookup on a received
    /// message, which unpacks a fresh copy of the value each time, and
    /// [`Dictionary::copy`](crate::message::Dictionary::copy).
    ///
    /// An object from [`Retained::from_raw`] or
    /// [`Object::from_ptr`](crate::object::Object::from_ptr) needs the same first read while no
    /// other thread can reach it.
    #[doc(alias = "XPC_TYPE_DATA")]
    pub Data: Data
}

impl Data {
    /// Creates XPC data from `data`.
    ///
    /// This corresponds to [`xpc_data_create`](libxpc_sys::xpc_data_create).
    #[doc(alias = "xpc_data_create")]
    #[must_use]
    #[inline]
    pub fn new(data: &[u8]) -> Retained<Self> {
        // SAFETY: `data` is valid for `data.len()` bytes, which libxpc copies
        let obj_ptr = unsafe { xpc_data_create(data.as_ptr().cast(), data.len()) };
        // SAFETY: `xpc_data_create` returns a new data object with one retain
        let data: Retained<Self> = unsafe { Retained::from_raw(obj_ptr) };

        // Caches the bytes' pointer while this thread holds the only reference
        let _ = data.as_slice();
        data
    }

    /// Returns the bytes.
    ///
    /// This corresponds to [`xpc_data_get_bytes_ptr`](libxpc_sys::xpc_data_get_bytes_ptr) and
    /// [`xpc_data_get_length`](libxpc_sys::xpc_data_get_length).
    #[doc(alias = "xpc_data_get_bytes_ptr")]
    #[must_use]
    #[inline]
    pub fn as_slice(&self) -> &[u8] {
        // SAFETY: `self` is a live data object
        let (ptr, len) = unsafe {
            (
                xpc_data_get_bytes_ptr(self.as_ptr()).cast(),
                xpc_data_get_length(self.as_ptr()),
            )
        };

        // SAFETY: The data object owns `len` bytes at `ptr` for as long as `self` is borrowed
        unsafe { Data::ptr_to_slice(ptr, len) }
    }

    /// Returns an empty slice for a null `ptr`, which libxpc returns for empty data.
    ///
    /// # Safety
    ///
    /// A non-null `ptr` must be valid for `len` bytes for `'a`.
    #[inline]
    pub(crate) unsafe fn ptr_to_slice<'a>(ptr: *const u8, len: usize) -> &'a [u8] {
        if ptr.is_null() {
            &[]
        } else {
            // SAFETY: The caller guarantees `ptr` is valid for `len` bytes
            unsafe { std::slice::from_raw_parts(ptr, len) }
        }
    }
}

/// Caches the bytes' pointer of every data value in `value`, nested ones included. Each one must
/// already be cached, or be reachable only from this thread until this returns.
pub(crate) fn cache_bytes(value: ValueRef<'_>) {
    match value {
        ValueRef::Data(data) => {
            let _ = data.as_slice();
        }
        ValueRef::Dictionary(dict) => {
            let _ = dict.try_for_each(|_, value| {
                cache_bytes(value);
                ControlFlow::<()>::Continue(())
            });
        }
        ValueRef::Array(array) => array.iter().for_each(cache_bytes),
        _ => {}
    }
}

#[cfg(test)]
#[expect(
    clippy::undocumented_unsafe_blocks,
    reason = "tests call unsafe internals on inputs they build"
)]
mod tests;
