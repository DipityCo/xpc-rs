use std::{
    ffi::{CStr, c_char},
    fmt, slice,
    str::{self, Utf8Error},
};

use libxpc_sys::{xpc_string_create, xpc_string_get_length, xpc_string_get_string_ptr};

use crate::rc::{Retained, xpc_object};

xpc_object! {
    /// An XPC string.
    #[doc(alias = "XPC_TYPE_STRING")]
    pub String: String
}

impl String {
    /// Creates an XPC string from `string`. Runtime text needs a [`CString`](std::ffi::CString)
    /// first, but a builder takes Rust strings directly, as the
    /// [module docs](crate::message#strings-and-keys) show.
    ///
    /// This corresponds to [`xpc_string_create`](libxpc_sys::xpc_string_create).
    #[doc(alias = "xpc_string_create")]
    #[must_use]
    #[inline]
    pub fn new(string: &CStr) -> Retained<Self> {
        // SAFETY: `string` is a C string, which libxpc copies
        let raw_obj = unsafe { xpc_string_create(string.as_ptr()) };
        // SAFETY: `xpc_string_create` returns a new string object with one retain
        unsafe { Retained::from_raw(raw_obj) }
    }

    /// Returns the bytes, without the trailing nul.
    ///
    /// This corresponds to [`xpc_string_get_string_ptr`](libxpc_sys::xpc_string_get_string_ptr) and
    /// [`xpc_string_get_length`](libxpc_sys::xpc_string_get_length).
    #[doc(alias = "xpc_string_get_string_ptr")]
    #[must_use]
    #[inline]
    pub fn as_bytes(&self) -> &[u8] {
        // SAFETY: `self` is a live string object
        let (ptr, len) = unsafe {
            (
                xpc_string_get_string_ptr(self.as_ptr()),
                xpc_string_get_length(self.as_ptr()),
            )
        };

        // SAFETY: The string object owns `len` bytes at `ptr` for as long as `self` is borrowed
        unsafe { slice::from_raw_parts(ptr.cast(), len) }
    }

    /// Returns the string as UTF-8, after checking every byte.
    ///
    /// # Errors
    ///
    /// Returns an error if the string isn't valid UTF-8.
    #[inline]
    pub fn to_str(&self) -> Result<&str, Utf8Error> {
        str::from_utf8(self.as_bytes())
    }

    /// Returns the string as a C string, which ends at its first nul.
    ///
    /// [`String::new`] can't make a string with a nul inside it, but libxpc allows one, for example
    /// from `xpc_string_create_with_format`. Such a string is cut short here, while
    /// [`as_bytes`](Self::as_bytes) returns all of it.
    ///
    /// This corresponds to [`xpc_string_get_string_ptr`](libxpc_sys::xpc_string_get_string_ptr).
    #[doc(alias = "xpc_string_get_string_ptr")]
    #[must_use]
    #[inline]
    pub fn to_c_str(&self) -> &CStr {
        // SAFETY: The string object owns a nul-terminated buffer for as long as `self` is borrowed
        unsafe { Self::ptr_to_c_str(xpc_string_get_string_ptr(self.as_ptr())) }
    }

    /// # Safety
    ///
    /// A non-null `ptr` must be a C string that stays valid for `'a`.
    #[inline]
    pub(crate) unsafe fn ptr_to_c_str<'a>(ptr: *const c_char) -> &'a CStr {
        if ptr.is_null() {
            c""
        } else {
            // SAFETY: The caller guarantees `ptr` is a valid C string
            unsafe { CStr::from_ptr(ptr) }
        }
    }
}

/// Writes the string as UTF-8, replacing each invalid sequence with U+FFFD, as
/// [`String::from_utf8_lossy`](std::string::String::from_utf8_lossy) does. It allocates only for
/// invalid UTF-8.
impl fmt::Display for String {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(&std::string::String::from_utf8_lossy(self.as_bytes()))
    }
}

#[cfg(test)]
mod tests;
