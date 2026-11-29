use libxpc_sys::{xpc_data_create, xpc_data_get_bytes_ptr, xpc_data_get_length};

use crate::rc::{Retained, xpc_object};

xpc_object! {
    /// XPC data.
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
        unsafe { Retained::from_raw(obj_ptr) }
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
