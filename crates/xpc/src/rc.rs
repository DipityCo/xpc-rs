//! Reference counting for XPC objects.

use std::{
    borrow::Borrow,
    fmt,
    hash::{Hash, Hasher},
    mem::ManuallyDrop,
    ops::Deref,
    ptr::NonNull,
};

use libxpc_sys::{xpc_object_t, xpc_release, xpc_retain};

use crate::object::Object;

/// An XPC object type.
///
/// It's sealed, so only this crate's object types implement it. Every object type is `Sync`, so a
/// borrowed object can cross threads.
pub trait XpcObject: sealed::Sealed + Sized + Sync {
    /// Returns the object as an [`Object`].
    #[inline]
    fn as_object(&self) -> &Object {
        // SAFETY: Every XPC type is a view of an XPC object, and `Object` is a view of any of them
        unsafe { &*std::ptr::from_ref(self).cast() }
    }
}

pub(crate) mod sealed {
    use crate::object::Ty;

    pub trait Sealed {
        /// Holds the object's XPC type, or `None` for `Object`, which can hold any type.
        #[doc(hidden)]
        const TY: Option<Ty>;
    }
}

pub(crate) fn debug_assert_is<T: XpcObject>(obj: &Object) {
    debug_assert!(
        T::TY.as_ref().is_none_or(|ty| obj.is_ty(ty)),
        "XPC object is not a {}",
        std::any::type_name::<T>(),
    );
}

/// An owned reference to an XPC object.
///
/// It owns one of libxpc's references to the object, and dropping it releases that reference.
/// [`Clone`] and [`Retained::retain`] take another reference to the same object, so they're cheap
/// and every handle sees the same value. [`Dictionary::copy`](crate::message::Dictionary::copy)
/// makes an independent copy instead.
///
/// It derefs to `&T`, so every method of the object type works through it. Calling
/// [`to_owned`](ToOwned::to_owned) on a `&T` makes a `Retained<T>` that outlives the borrow, such
/// as a message kept after its handler returns.
///
/// It's [`Send`] and [`Sync`], so it can move to another thread or be shared with one. A built
/// object doesn't change, because only a builder inserts, and the builder owns its object until
/// `build` returns it. [`Data`](crate::message::Data#sharing-between-threads) covers the one
/// libxpc quirk this guarantee works around.
///
/// # Examples
///
/// ```
/// use std::thread;
///
/// use xpc::message::Dictionary;
///
/// let message = Dictionary::builder().insert(c"width", 800).build();
/// let shared = message.clone();
/// let width = thread::spawn(move || shared.get_as::<i64>(c"width")).join().unwrap();
/// assert_eq!(width, Some(800));
/// assert_eq!(message.get_as::<i64>(c"width"), Some(800));
/// ```
#[doc(alias = "xpc_release")]
pub struct Retained<T: XpcObject> {
    ptr: NonNull<T>,
}

impl<T: XpcObject> Retained<T> {
    /// Returns a new owned reference to `obj`.
    ///
    /// This corresponds to [`xpc_retain`](libxpc_sys::xpc_retain).
    #[doc(alias = "xpc_retain")]
    #[must_use]
    pub fn retain(obj: &T) -> Self {
        // SAFETY: `obj` borrows a live XPC object
        let ptr = unsafe { xpc_retain(NonNull::from(obj).as_ptr().cast()) };
        Self {
            // SAFETY: `xpc_retain` returns the object it was given, which isn't null
            ptr: unsafe { NonNull::new_unchecked(ptr.cast()) },
        }
    }

    /// Takes ownership of one retain on the object at `ptr`, as [`into_raw`](Self::into_raw)
    /// gave up.
    ///
    /// `Retained::<Object>::from_raw` followed by [`downcast`](Retained::downcast) checks the
    /// type instead of trusting it.
    ///
    /// # Safety
    ///
    /// - `ptr` is a live XPC object of type `T`.
    /// - The caller gives up one retain on it.
    /// - Every data object in it, nested ones included, gets its bytes read before another
    ///   thread can reach it, and whatever hands the object to another thread synchronizes with
    ///   that read. [`Data`](crate::message::Data#sharing-between-threads) explains why.
    /// - While this crate holds a reference to the object, calls through other pointers to it
    ///   follow the rules [`as_ptr`](crate::object::Object::as_ptr) describes.
    ///
    /// # Panics
    ///
    /// Panics in debug builds if `ptr` is null or not a `T`.
    #[must_use]
    #[inline]
    pub unsafe fn from_raw(ptr: xpc_object_t) -> Self {
        // SAFETY: The caller guarantees `ptr` is a live XPC object
        debug_assert_is::<T>(unsafe { Object::from_ptr(ptr) });
        Self {
            // SAFETY: The caller guarantees `ptr` is non-null
            ptr: unsafe { NonNull::new_unchecked(ptr.cast()) },
        }
    }

    /// Gives up the retain and returns the object's pointer, which
    /// [`from_raw`](Self::from_raw) takes back.
    ///
    /// # Examples
    ///
    /// ```
    /// use xpc::{message::Dictionary, rc::Retained, sys};
    ///
    /// let dict = Dictionary::builder().insert(c"n", 1).build();
    /// let ptr = Retained::into_raw(dict);
    /// // SAFETY: `ptr` is a live dictionary
    /// assert_eq!(unsafe { sys::xpc_dictionary_get_count(ptr) }, 1);
    /// // SAFETY: `ptr` is a dictionary, and `into_raw` gave up the retain this takes back
    /// let dict = unsafe { Retained::<Dictionary>::from_raw(ptr) };
    /// ```
    #[must_use = "the pointer holds a retain, which leaks unless `from_raw` takes it back"]
    #[inline]
    pub fn into_raw(this: Self) -> xpc_object_t {
        ManuallyDrop::new(this).ptr.as_ptr().cast()
    }

    /// Converts to a `Retained<Object>`.
    #[must_use]
    #[inline]
    pub fn into_object(this: Self) -> Retained<Object> {
        // SAFETY: Every XPC object is an `Object`
        unsafe { Self::cast_unchecked(this) }
    }

    /// # Safety
    ///
    /// The object must be a `U`.
    pub(crate) unsafe fn cast_unchecked<U: XpcObject>(this: Self) -> Retained<U> {
        // SAFETY: `this` holds a retain, so the object is alive
        debug_assert_is::<U>(unsafe { Object::from_ptr(this.ptr.as_ptr().cast()) });
        let this = ManuallyDrop::new(this);
        Retained {
            ptr: this.ptr.cast(),
        }
    }
}

impl<T: XpcObject> Deref for Retained<T> {
    type Target = T;

    fn deref(&self) -> &T {
        // SAFETY: The retain this handle holds keeps the object alive for as long as `self`
        unsafe { self.ptr.as_ref() }
    }
}

impl<T: XpcObject> AsRef<T> for Retained<T> {
    fn as_ref(&self) -> &T {
        self
    }
}

impl<T: XpcObject> Borrow<T> for Retained<T> {
    fn borrow(&self) -> &T {
        self
    }
}

impl<T: XpcObject> Clone for Retained<T> {
    fn clone(&self) -> Self {
        Self::retain(self)
    }
}

impl<T: XpcObject> Drop for Retained<T> {
    fn drop(&mut self) {
        // SAFETY: This handle owns one retain on the object
        unsafe { xpc_release(self.ptr.as_ptr().cast()) }
    }
}

impl<T: XpcObject + PartialEq> PartialEq for Retained<T> {
    fn eq(&self, other: &Self) -> bool {
        **self == **other
    }
}

impl<T: XpcObject + Eq> Eq for Retained<T> {}

impl<T: XpcObject + Hash> Hash for Retained<T> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        (**self).hash(state);
    }
}

impl<T: XpcObject + fmt::Debug> fmt::Debug for Retained<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        (**self).fmt(f)
    }
}

impl<T: XpcObject + fmt::Display> fmt::Display for Retained<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&**self, f)
    }
}

// SAFETY: libxpc retains and releases objects atomically, and `XpcObject: Sync` covers clones on
// different threads sharing one object.
unsafe impl<T: XpcObject> Send for Retained<T> {}

// SAFETY: A `&Retained<T>` hands out only `&T`, which `XpcObject: Sync` lets threads share.
unsafe impl<T: XpcObject> Sync for Retained<T> {}

/// Defines the XPC object type `$name`. The type has no size, so `&$name` is the `xpc_object_t`
/// itself. The type is `Sync`, and its `PhantomData` marker makes it `!Send` and `!Unpin`, since a
/// value never exists outside a reference.
macro_rules! xpc_object {
    (@ty) => { None };
    (@ty $ty:ident) => { Some($crate::object::Ty::$ty) };
    (@upcast $name:ident) => {};
    (@upcast $name:ident $ty:ident) => {
        impl From<$crate::rc::Retained<$name>> for $crate::rc::Retained<$crate::object::Object> {
            #[inline]
            fn from(value: $crate::rc::Retained<$name>) -> Self {
                $crate::rc::Retained::into_object(value)
            }
        }
    };
    (@define $(#[$meta:meta])* $vis:vis $name:ident $(: $ty:ident)?) => {
        $(#[$meta])*
        #[repr(C)]
        $vis struct $name {
            _data: [u8; 0],
            _marker: std::marker::PhantomData<(*mut u8, std::marker::PhantomPinned)>,
        }

        impl $name {
            /// Returns the object's pointer, valid for as long as `&self`. It holds no retain of
            /// its own.
            ///
            /// Calls through it must only read. This crate shares objects between threads on the
            /// basis that they don't change, and it serializes the changes it makes itself, such
            /// as sending a received message or creating its reply. It also manages the
            /// connections it creates, so a call must not change one it reaches through the
            /// pointer, such as a received message's remote connection.
            #[inline]
            #[must_use]
            $vis fn as_ptr(&self) -> libxpc_sys::xpc_object_t {
                std::ptr::from_ref(self).cast_mut().cast()
            }

            /// Returns the object as an [`Object`](crate::object::Object).
            #[inline]
            #[must_use]
            $vis fn as_object(&self) -> &$crate::object::Object {
                $crate::rc::XpcObject::as_object(self)
            }
        }

        impl $crate::rc::sealed::Sealed for $name {
            const TY: Option<$crate::object::Ty> = $crate::rc::xpc_object!(@ty $($ty)?);
        }

        impl $crate::rc::XpcObject for $name {}

        // SAFETY: Apple doesn't document thread safety for XPC objects, so this rests on how libxpc
        // behaves. Its read paths store only atomically or the value already there, with one
        // exception. `_xpc_data_map` caches a data object's bytes' pointer and a flag on the first
        // read, without synchronizing, and the data getters, `xpc_equal` and `xpc_copy_description`
        // reach it. Safe code never makes that first read on a shared object, because the crate
        // reads the bytes wherever data is created. `Data::new` and the builders read them before
        // handing data out. A lookup on a received message unpacks a fresh copy of the value, which
        // `Dictionary::get_object` and `Dictionary::apply` read before returning it, and
        // `Dictionary::copy` reads the copy. A received message holds no data objects until a
        // lookup unpacks one. Launch events arrive as received messages, and `event_stream` reads
        // the bytes of any that don't. `Retained::from_raw` and `Object::from_ptr` require the same
        // read before another thread can reach the object. libxpc's connection calls are safe from
        // several threads. A `&$name` to any other type only reads. The builders are the only code
        // that inserts, and each owns the sole reference until `build` hands it out. A received
        // message's reply state is the one shared state that changes. Sending the message and
        // `Dictionary::create_reply` change it, and both take `Dictionary::lock`.
        unsafe impl Sync for $name {}

        impl AsRef<$name> for $name {
            #[inline]
            fn as_ref(&self) -> &Self {
                self
            }
        }

        /// Compares with `xpc_equal`, which compares dictionaries and arrays by their contents.
        impl PartialEq for $name {
            #[inline]
            fn eq(&self, other: &Self) -> bool {
                $crate::object::equal(self.as_object(), other.as_object())
            }
        }

        impl ToOwned for $name {
            type Owned = $crate::rc::Retained<$name>;

            #[inline]
            fn to_owned(&self) -> Self::Owned {
                $crate::rc::Retained::retain(self)
            }
        }
    };
    // For types whose `Debug` prints their value instead of their address
    ($(#[$meta:meta])* $vis:vis $name:ident $(: $ty:ident)?, custom_debug) => {
        $crate::rc::xpc_object!(@define $(#[$meta])* $vis $name $(: $ty)?);
        $crate::rc::xpc_object!(@upcast $name $($ty)?);
    };
    // For crate-private types, whose upcast would show in `Retained`'s public docs
    ($(#[$meta:meta])* $vis:vis $name:ident $(: $ty:ident)?, internal) => {
        $crate::rc::xpc_object!(@define $(#[$meta])* $vis $name $(: $ty)?);
        $crate::rc::xpc_object!(@debug $name);
    };
    ($(#[$meta:meta])* $vis:vis $name:ident $(: $ty:ident)?) => {
        $crate::rc::xpc_object!(@define $(#[$meta])* $vis $name $(: $ty)?);
        $crate::rc::xpc_object!(@upcast $name $($ty)?);
        $crate::rc::xpc_object!(@debug $name);
    };
    (@debug $name:ident) => {
        impl std::fmt::Debug for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                $crate::object::describe(self.as_object(), f)
            }
        }
    };
}
pub(crate) use xpc_object;

#[cfg(all(test, debug_assertions))]
#[expect(
    clippy::undocumented_unsafe_blocks,
    reason = "tests call unsafe internals on inputs they build"
)]
mod tests;
