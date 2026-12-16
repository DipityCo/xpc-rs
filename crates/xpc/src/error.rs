//! Connection errors.

use std::{ffi::CStr, fmt, ptr};

#[cfg(feature = "macos-12")]
use libxpc_sys::_xpc_error_peer_code_signing_requirement;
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
    /// The peer doesn't meet the connection's [peer requirement](crate::connection::Requirement),
    /// of any kind. It arrives in place of the peer's message or reply.
    ///
    /// It arrives only on a connection with a peer requirement, which needs the `macos-12`
    /// feature, so the variant needs it too.
    #[cfg(feature = "macos-12")]
    #[doc(alias = "XPC_ERROR_PEER_CODE_SIGNING_REQUIREMENT")]
    PeerCodeSigningRequirement,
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

    /// Returns libxpc's connection-invalid error, for a send the crate refuses on a closed
    /// connection, or a reply handler that libxpc drops without calling.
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
            #[cfg(feature = "macos-12")]
            if self.is(&raw const _xpc_error_peer_code_signing_requirement) {
                return ErrorKind::PeerCodeSigningRequirement;
            }
            ErrorKind::Other
        }
    }

    /// Returns libxpc's message for the error, which [`Display`](fmt::Display) also prints.
    ///
    /// This corresponds to the
    /// [`XPC_ERROR_KEY_DESCRIPTION`](libxpc_sys::_xpc_error_key_description) key.
    #[doc(alias = "XPC_ERROR_KEY_DESCRIPTION", alias = "description")]
    #[inline]
    #[must_use]
    pub fn message(&self) -> &'static CStr {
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
            .field("message", &self.message())
            .finish()
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message().to_string_lossy())
    }
}

impl std::error::Error for Error {}

/// Why [`send_message_with_reply_timeout`](crate::connection::PeerConnection::send_message_with_reply_timeout)
/// returned no reply.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub enum ReplyError {
    /// The error that kept the reply from arriving, as
    /// [`send_message_with_reply_sync`](crate::connection::PeerConnection::send_message_with_reply_sync)
    /// returns it.
    Connection(Error),
    /// The timeout passed before the reply arrived.
    TimedOut,
}

impl From<Error> for ReplyError {
    #[inline]
    fn from(error: Error) -> Self {
        Self::Connection(error)
    }
}

impl fmt::Display for ReplyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Connection(_) => f.write_str("failed to receive the reply"),
            Self::TimedOut => f.write_str("timed out waiting for the reply"),
        }
    }
}

impl std::error::Error for ReplyError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Connection(error) => Some(error),
            Self::TimedOut => None,
        }
    }
}

#[cfg(test)]
#[expect(
    clippy::undocumented_unsafe_blocks,
    reason = "tests call unsafe internals on inputs they build"
)]
mod tests;
