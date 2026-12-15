//! XPC objects of any type.

pub(crate) mod ty;

pub(crate) use ty::Ty;

use std::{
    ffi::{CStr, c_void},
    fmt,
    hash::Hasher,
};

use libxpc_sys::{xpc_copy_description, xpc_equal, xpc_hash, xpc_object_t, xpc_type_get_name};

use crate::{
    message::{ValueRef, lock_received},
    rc::{Retained, XpcObject, debug_assert_is, xpc_object},
};

xpc_object! {
    /// An XPC object of any type.
    ///
    /// Types without their own wrapper, such as shared memory, appear as `Object`.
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

    /// Borrows the object at `ptr` for `'a`. [`downcast_ref`](Self::downcast_ref) then views it
    /// as its own type.
    ///
    /// # Safety
    ///
    /// - `ptr` is a live XPC object that stays alive for `'a`.
    /// - Every data object in it, nested ones included, gets its bytes read before another
    ///   thread can reach it, and whatever hands the object to another thread synchronizes with
    ///   that read. [`Data`](crate::message::Data#sharing-between-threads) explains why.
    /// - During `'a`, and while a [`Retained`] taken from the borrow exists, calls through other
    ///   pointers to the object follow the rules [`as_ptr`](Self::as_ptr) describes.
    ///
    /// # Panics
    ///
    /// Panics in debug builds if `ptr` is null.
    #[must_use]
    #[inline]
    pub unsafe fn from_ptr<'a>(ptr: xpc_object_t) -> &'a Self {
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

/// Compares two objects with `xpc_equal`, which compares dictionaries and arrays by content.
#[inline]
pub(crate) fn equal(a: &Object, b: &Object) -> bool {
    // SAFETY: Both are live XPC objects
    unsafe { xpc_equal(a.as_ptr(), b.as_ptr()) }
}

/// Feeds `xpc_hash` of `obj` to `state`. Objects that `equal` matches hash the same.
pub(crate) fn hash(obj: &Object, state: &mut impl Hasher) {
    // SAFETY: `obj` is a live XPC object
    state.write_usize(unsafe { xpc_hash(obj.as_ptr()) });
}

/// Writes libxpc's description of `obj`, which spans several lines for a dictionary or array. A
/// received message's description includes its reply state, so describing `obj` takes the lock of
/// each received message in it.
pub(crate) fn describe(obj: &Object, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    let _locks = lock_received(ValueRef::from(obj));
    // SAFETY: `obj` is a live XPC object
    let description = non_null_or_abort(unsafe { xpc_copy_description(obj.as_ptr()) }.cast());
    // SAFETY: The description is a C string that the caller owns
    let result = f.write_str(&unsafe { CStr::from_ptr(description.cast()) }.to_string_lossy());
    // SAFETY: The description came from `malloc`, and nothing reads it after this
    unsafe { free(description) };
    result
}

/// Aborts if `ptr` is null, for libxpc calls that return null only when memory runs out.
#[inline]
pub(crate) fn non_null_or_abort(ptr: *mut c_void) -> *mut c_void {
    if ptr.is_null() {
        crate::block::abort();
    }
    ptr
}

unsafe extern "C" {
    fn free(ptr: *mut c_void);
}

#[cfg(test)]
#[expect(
    clippy::undocumented_unsafe_blocks,
    reason = "tests call unsafe internals on inputs they build"
)]
mod tests;
