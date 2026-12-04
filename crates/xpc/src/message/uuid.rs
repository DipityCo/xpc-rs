use libxpc_sys::{xpc_uuid_create, xpc_uuid_get_bytes};

use crate::rc::{Retained, xpc_object};

xpc_object! {
    /// An XPC UUID.
    #[doc(alias = "XPC_TYPE_UUID")]
    pub Uuid: Uuid, custom_debug
}

/// Prints the hyphenated lowercase hex form, such as `01234567-89ab-cdef-0123-456789abcdef`, and
/// honours width, fill and alignment.
impl std::fmt::Display for Uuid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        const HEX: &[u8; 16] = b"0123456789abcdef";

        let mut text = [0; 36];
        let mut at = 0;
        for (i, byte) in self.as_bytes().iter().enumerate() {
            if matches!(i, 4 | 6 | 8 | 10) {
                text[at] = b'-';
                at += 1;
            }
            text[at] = HEX[usize::from(byte >> 4)];
            text[at + 1] = HEX[usize::from(byte & 0xf)];
            at += 2;
        }
        f.pad(str::from_utf8(&text).expect("hex digits and hyphens are ASCII"))
    }
}

/// Prints the [`Display`](std::fmt::Display) form inside `Uuid(…)`.
impl std::fmt::Debug for Uuid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Uuid({self})")
    }
}

impl Uuid {
    /// Creates an XPC UUID from `bytes`.
    ///
    /// This corresponds to [`xpc_uuid_create`](libxpc_sys::xpc_uuid_create).
    #[doc(alias = "xpc_uuid_create")]
    #[must_use]
    #[inline]
    pub fn new(bytes: [u8; 16]) -> Retained<Self> {
        // SAFETY: `bytes` holds the 16 bytes libxpc copies
        let raw = unsafe { xpc_uuid_create(bytes.as_ptr()) };
        // SAFETY: `xpc_uuid_create` returns a new UUID with one retain
        unsafe { Retained::from_raw(raw) }
    }

    /// Returns the 16 bytes.
    ///
    /// This corresponds to [`xpc_uuid_get_bytes`](libxpc_sys::xpc_uuid_get_bytes).
    #[doc(alias = "xpc_uuid_get_bytes")]
    #[must_use]
    #[inline]
    pub fn as_bytes(&self) -> &[u8; 16] {
        // SAFETY: A UUID object owns its 16 bytes for as long as `self` is borrowed
        unsafe { &*xpc_uuid_get_bytes(self.as_ptr()).cast() }
    }
}

#[cfg(test)]
mod tests;
