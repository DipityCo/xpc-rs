use std::{
    io,
    os::fd::{AsRawFd, BorrowedFd, FromRawFd, OwnedFd},
};

use libxpc_sys::{xpc_fd_create, xpc_fd_dup};

use crate::rc::{Retained, xpc_object};

xpc_object! {
    /// An XPC file descriptor.
    #[doc(alias = "XPC_TYPE_FD")]
    pub Fd: Fd
}

impl Fd {
    /// Creates an XPC file descriptor holding a duplicate of `fd`.
    ///
    /// This corresponds to [`xpc_fd_create`](libxpc_sys::xpc_fd_create).
    ///
    /// # Errors
    ///
    /// Returns the OS error if libxpc can't duplicate `fd`.
    #[doc(alias = "xpc_fd_create")]
    #[inline]
    pub fn new(fd: BorrowedFd<'_>) -> io::Result<Retained<Self>> {
        // SAFETY: `fd` is open for the duration of the call, and libxpc duplicates it
        let raw = unsafe { xpc_fd_create(fd.as_raw_fd()) };
        if raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: A non-null result is a new file descriptor object with one retain
        Ok(unsafe { Retained::from_raw(raw) })
    }

    /// Returns a new duplicate of the file descriptor.
    ///
    /// This corresponds to [`xpc_fd_dup`](libxpc_sys::xpc_fd_dup).
    ///
    /// # Errors
    ///
    /// Returns the OS error if the duplicate fails.
    #[doc(alias = "xpc_fd_dup")]
    #[inline]
    pub fn dup(&self) -> io::Result<OwnedFd> {
        // SAFETY: `self` is a live file descriptor object
        let fd = unsafe { xpc_fd_dup(self.as_ptr()) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: A non-negative result is a new descriptor that the caller owns
        Ok(unsafe { OwnedFd::from_raw_fd(fd) })
    }
}

#[cfg(test)]
mod tests;
