//! XPC objects of any type.

pub(crate) mod ty;

pub(crate) use ty::Ty;

use std::ffi::CStr;

use libxpc_sys::{xpc_object_t, xpc_type_get_name};

use crate::rc::{Retained, XpcObject, debug_assert_is, xpc_object};

xpc_object! {
    /// An XPC object of any type.
    ///
    /// Types without their own wrapper, such as endpoints, appear as `Object`.
    ///
    /// See also [Apple's
    /// documentation](https://developer.apple.com/documentation/xpc/xpc_object_t?language=objc).
    #[doc(alias = "xpc_object_t")]
    pub Object
}

impl Object {
    /// Returns true if the object is a `T`.
    ///
    /// This corresponds to [`xpc_get_type`](libxpc_sys::xpc_get_type).
    #[doc(alias = "xpc_get_type")]
    #[inline]
    #[must_use]
    pub fn is<T: XpcObject>(&self) -> bool {
        T::TY.as_ref().is_none_or(|ty| self.is_ty(ty))
    }

    /// Returns the object as a `T`, or `None` if it is another type.
    #[inline]
    #[must_use]
    pub fn downcast_ref<T: XpcObject>(&self) -> Option<&T> {
        if self.is::<T>() {
            // SAFETY: The object's type was just checked
            Some(unsafe { self.cast_unchecked() })
        } else {
            None
        }
    }

    /// Returns the name of the object's type, such as `int64`.
    ///
    /// This corresponds to [`xpc_type_get_name`](libxpc_sys::xpc_type_get_name).
    #[doc(alias = "xpc_type_get_name")]
    #[inline]
    #[must_use]
    pub fn type_name(&self) -> &CStr {
        // SAFETY: libxpc returns a C string it owns for every type, and types are never freed
        unsafe { CStr::from_ptr(xpc_type_get_name(self.xpc_type())) }
    }

    /// # Safety
    ///
    /// `ptr` must be an XPC object that stays alive for `'a`.
    #[inline]
    pub(crate) unsafe fn from_ptr<'a>(ptr: xpc_object_t) -> &'a Self {
        debug_assert!(!ptr.is_null(), "null XPC object");
        // SAFETY: The caller guarantees `ptr` is a live XPC object, and `Object` is a view of one
        unsafe { &*ptr.cast_const().cast() }
    }

    /// # Safety
    ///
    /// The object must be a `T`.
    pub(crate) unsafe fn cast_unchecked<T: XpcObject>(&self) -> &T {
        debug_assert_is::<T>(self);
        // SAFETY: The caller guarantees the object is a `T`, and `T` is a view of one
        unsafe { &*std::ptr::from_ref(self).cast() }
    }
}

impl Retained<Object> {
    /// Converts to a `Retained<T>`.
    ///
    /// # Errors
    ///
    /// Returns the object unchanged if it isn't a `T`.
    #[inline]
    pub fn downcast<T: XpcObject>(self) -> Result<Retained<T>, Self> {
        if self.downcast_ref::<T>().is_some() {
            // SAFETY: The object's type was just checked
            Ok(unsafe { Retained::cast_unchecked(self) })
        } else {
            Err(self)
        }
    }
}

#[cfg(test)]
#[expect(
    clippy::undocumented_unsafe_blocks,
    reason = "tests call unsafe internals on inputs they build"
)]
mod tests;
