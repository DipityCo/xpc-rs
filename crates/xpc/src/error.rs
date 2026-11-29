//! Connection errors.

use std::{ffi::CStr, fmt, ptr};

use libxpc_sys::{
    _xpc_dictionary_s, _xpc_error_connection_interrupted, _xpc_error_connection_invalid,
    _xpc_error_key_description, _xpc_error_termination_imminent, xpc_dictionary_get_string,
};

use crate::{
    message::String,
    object::{Object, Ty},
};

/// An error on an XPC connection.
#[derive(Clone, Copy)]
pub struct Error {
    obj: &'static Object,
}

/// The kind of an [`Error`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ErrorKind {
    /// The other side went away, or a reply will never arrive. The connection can still be used.
    #[doc(alias = "XPC_ERROR_CONNECTION_INTERRUPTED")]
    ConnectionInterrupted,
    /// The connection was cancelled or couldn't be established, and it can't be used again.
    #[doc(alias = "XPC_ERROR_CONNECTION_INVALID")]
    ConnectionInvalid,
    /// The process is about to be terminated.
    #[doc(alias = "XPC_ERROR_TERMINATION_IMMINENT")]
    TerminationImminent,
    /// An error without its own variant.
    Other,
}

impl Error {
    /// # Safety
    ///
    /// `obj` must be one of libxpc's global error objects.
    #[inline]
    pub(crate) unsafe fn from_global(obj: &Object) -> Self {
        debug_assert!(obj.is_ty(&Ty::Error), "not an XPC error object");
        Self {
            // SAFETY: The caller guarantees `obj` is a global, so it lives forever
            obj: unsafe { &*ptr::from_ref(obj) },
        }
    }

    /// Returns the error a [`Reply`](crate::connection::stream::Reply) resolves to when libxpc drops the reply
    /// handler without calling it.
    #[cfg(feature = "stream")]
    #[inline]
    pub(crate) fn connection_invalid() -> Self {
        // SAFETY: `_xpc_error_connection_invalid` is one of libxpc's global error objects
        unsafe {
            Self::from_global(Object::from_ptr(
                (&raw const _xpc_error_connection_invalid).cast_mut().cast(),
            ))
        }
    }

    /// Returns the kind of error, or [`ErrorKind::Other`] for an error without its own variant.
    #[inline]
    #[must_use]
    pub fn kind(&self) -> ErrorKind {
        if self.is(&raw const _xpc_error_connection_invalid) {
            ErrorKind::ConnectionInvalid
        } else if self.is(&raw const _xpc_error_connection_interrupted) {
            ErrorKind::ConnectionInterrupted
        } else if self.is(&raw const _xpc_error_termination_imminent) {
            ErrorKind::TerminationImminent
        } else {
            ErrorKind::Other
        }
    }

    /// Returns the description of the error, which [`Display`](fmt::Display) also prints.
    ///
    /// This corresponds to the
    /// [`XPC_ERROR_KEY_DESCRIPTION`](libxpc_sys::_xpc_error_key_description) key.
    #[doc(alias = "XPC_ERROR_KEY_DESCRIPTION")]
    #[inline]
    #[must_use]
    pub fn description(&self) -> &'static CStr {
        // SAFETY: Error objects are dictionaries, and a global one keeps its description forever
        unsafe {
            let ptr = xpc_dictionary_get_string(self.obj.as_ptr(), _xpc_error_key_description);
            String::ptr_to_c_str(ptr)
        }
    }

    #[inline]
    fn is(&self, global: *const _xpc_dictionary_s) -> bool {
        ptr::eq(self.obj.as_ptr().cast_const().cast(), global)
    }
}

impl fmt::Debug for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Error")
            .field("kind", &self.kind())
            .field("description", &self.description())
            .finish()
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.description().to_string_lossy())
    }
}

impl std::error::Error for Error {}

// SAFETY: `obj` points at an immutable libxpc global
unsafe impl Send for Error {}

// SAFETY: `obj` points at an immutable libxpc global
unsafe impl Sync for Error {}

#[cfg(test)]
#[expect(
    clippy::undocumented_unsafe_blocks,
    reason = "tests call unsafe internals on inputs they build"
)]
mod tests;
