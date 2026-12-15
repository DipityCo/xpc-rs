//! XPC messages and the values they hold.
//!
//! ```
//! use xpc::message::{Dictionary, ValueRef};
//!
//! let message = Dictionary::builder()
//!     .insert(c"command", c"resize")
//!     .insert(c"width", 800)
//!     .build();
//!
//! assert_eq!(message.get_as(c"command"), Some(c"resize"));
//! assert_eq!(message.get_as::<i64>(c"width"), Some(800));
//! assert_eq!(message.get_as::<i64>(c"height"), None);
//! assert!(matches!(message.get(c"width"), Some(ValueRef::Int64(w)) if w.value() == 800));
//! ```
//!
//! # Building messages
//!
//! [`insert`](DictionaryBuilder::insert) and [`push`](ArrayBuilder::push) take Rust values, and
//! each value's type picks its XPC type, as [`ToValue`] lists. An integer literal is an `i32`, so
//! it stores an [`Int64`]. An unsigned value needs `5_u64` or a typed variable.
//!
//! # Reading messages
//!
//! [`get_as`](Dictionary::get_as) reads an entry as the Rust type the caller asks for, as
//! [`FromValue`] lists. It returns `None` when the entry is missing or holds another XPC type. It
//! never converts, so an [`Int64`] doesn't read as a `u64`. A comparison or an annotation usually
//! decides the type, and otherwise a turbofish such as `get_as::<u64>` names it.
//! [`Array::get_as`] and [`ValueRef::get_as`] read an element the same way.
//!
//! # Strings and keys
//!
//! libxpc takes keys and strings only as C strings. A `c"…"` literal or another
//! [`CStr`](std::ffi::CStr) can't fail. A Rust string can hold a nul, so a Rust string key or value
//! goes through [`try_insert`](DictionaryBuilder::try_insert) or
//! [`try_push`](ArrayBuilder::try_push), which fail with an [`InsertError`] rather than truncate.
//! libxpc copies every string it's given, so the text can drop as soon as the call returns.
//!
//! A Rust string key can hold a nul, and a value read as a Rust string might not be UTF-8, so both
//! go through [`try_get_as`](Dictionary::try_get_as), which fails with a [`GetError`].
//!
//! ```
//! use xpc::message::Dictionary;
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let worker = 7;
//! let tool: Option<&str> = None;
//! let message = Dictionary::builder()
//!     .try_insert(c"name", format!("worker-{worker}"))?
//!     .try_insert(&format!("worker-{worker}-ready"), true)?
//!     .try_insert(c"tool", tool)?
//!     .build();
//!
//! let name: Option<&str> = message.try_get_as(c"name")?;
//! assert_eq!(name, Some("worker-7"));
//! assert_eq!(message.try_get_as("worker-7-ready")?, Some(true));
//! assert!(!message.contains_key(c"tool"));
//! # Ok(())
//! # }
//! ```
//!
//! # Equality
//!
//! Values compare by content, so two dictionaries with the same keys and values are equal. An
//! [`Fd`] is the exception, because it compares by identity. Two `Fd`s made from the same file
//! descriptor are unequal, and so are a dictionary or array that holds one and its copy. A
//! [`Double`] holding NaN doesn't equal itself, and neither does a dictionary or array that holds
//! one. So [`Double`], [`Dictionary`], [`Array`], [`Object`] and [`Value`] implement only
//! [`PartialEq`], like `f64`. The other value types also implement [`Eq`] and [`Hash`], so they
//! can key a [`HashMap`](std::collections::HashMap).
//!
//! ```
//! use std::collections::HashSet;
//!
//! use xpc::message::{Dictionary, String};
//!
//! let a = Dictionary::builder().insert(c"id", 7).build();
//! let b = Dictionary::builder().insert(c"id", 7).build();
//! assert_eq!(a, b);
//!
//! let names: HashSet<_> = [String::new(c"a"), String::new(c"b"), String::new(c"a")].into();
//! assert_eq!(names.len(), 2);
//! ```

mod array;
mod convert;
mod data;
mod date;
mod dictionary;
mod endpoint;
mod fd;
mod scalar;
#[cfg(feature = "serde")]
#[cfg_attr(docsrs, doc(cfg(feature = "serde")))]
pub mod serde;
mod string;
mod uuid;

pub use array::{Array, ArrayBuilder, ArrayIter};
pub use convert::{FromValue, GetError, InsertError, Key, NulInKey, NulInValue, ToValue};
pub use data::Data;
pub(crate) use data::cache_bytes;
pub use date::Date;
pub(crate) use dictionary::lock_received;
pub use dictionary::{Dictionary, DictionaryBuilder, DictionaryIter, ReplyBuilder};
pub use endpoint::Endpoint;
pub use fd::Fd;
pub use scalar::{Bool, Double, Int64, Null, Uint64};
pub use string::String;
pub use uuid::Uuid;

use std::{
    convert::Infallible,
    hash::{Hash, Hasher},
};

use crate::{
    object::{self, Object, Ty},
    rc::{Retained, XpcObject},
};

/// A value that a dictionary or array can hold.
///
/// It's sealed, so only this crate's types implement it.
pub trait AsValue: value::Sealed {
    /// Returns the value as an [`Object`].
    fn as_object(&self) -> &Object;
}

mod value {
    pub trait Sealed {}
}

/// Panics in debug builds if `obj` is a connection. A connection can arrive here only as an
/// [`Object`], because a connection doesn't implement [`AsValue`]. libxpc rejects a message that
/// holds a connection without undefined behavior, so release builds skip the check.
#[inline]
fn debug_assert_not_connection(obj: &Object) {
    debug_assert!(
        !obj.is_ty(&Ty::Connection),
        "a connection can't travel in a message"
    );
}

macro_rules! value_types {
    ($($ty:ident),*) => {
        /// An owned XPC value of any type.
        #[derive(Clone)]
        #[non_exhaustive]
        pub enum Value {
            $(
                #[doc = concat!("Holds a value of type [`", stringify!($ty), "`].")]
                $ty(Retained<$ty>),
            )*
            /// Holds a value of a type without its own variant.
            Other(Retained<Object>),
        }

        /// A borrowed XPC value of any type.
        #[derive(Clone, Copy)]
        #[non_exhaustive]
        pub enum ValueRef<'a> {
            $(
                #[doc = concat!("Borrows a value of type [`", stringify!($ty), "`].")]
                $ty(&'a $ty),
            )*
            /// Borrows a value of a type without its own variant.
            Other(&'a Object),
        }

        impl Value {
            /// Returns the value as an [`Object`].
            #[inline]
            #[must_use]
            pub fn as_object(&self) -> &Object {
                match self {
                    $(Self::$ty(v) => v.as_object(),)*
                    Self::Other(v) => v,
                }
            }

            /// Converts to a `Retained<Object>`.
            #[inline]
            #[must_use]
            pub fn into_object(self) -> Retained<Object> {
                match self {
                    $(Self::$ty(v) => v.into(),)*
                    Self::Other(v) => v,
                }
            }
        }

        impl<'a> ValueRef<'a> {
            /// Returns the value as an [`Object`].
            #[inline]
            #[must_use]
            pub fn as_object(&self) -> &'a Object {
                match *self {
                    $(Self::$ty(v) => v.as_object(),)*
                    Self::Other(v) => v,
                }
            }

            /// Converts to an owned [`Value`].
            #[inline]
            #[must_use]
            pub fn to_value(self) -> Value {
                match self {
                    $(Self::$ty(v) => Value::$ty(v.to_owned()),)*
                    Self::Other(v) => Value::Other(v.to_owned()),
                }
            }
        }

        impl From<Retained<Object>> for Value {
            #[inline]
            fn from(obj: Retained<Object>) -> Self {
                let ty = obj.xpc_type();
                $(
                    if ty == Ty::$ty.value() {
                        // SAFETY: The object's type was just checked
                        return Self::$ty(unsafe { Retained::cast_unchecked(obj) });
                    }
                )*
                Self::Other(obj)
            }
        }

        impl<'a> From<&'a Object> for ValueRef<'a> {
            #[inline]
            fn from(obj: &'a Object) -> Self {
                let ty = obj.xpc_type();
                $(
                    if ty == Ty::$ty.value() {
                        // SAFETY: The object's type was just checked
                        return Self::$ty(unsafe { obj.cast_unchecked() });
                    }
                )*
                Self::Other(obj)
            }
        }

        impl std::fmt::Debug for Value {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                std::fmt::Debug::fmt(&ValueRef::from(self), f)
            }
        }

        /// Prints the inner value's `Debug` output.
        impl std::fmt::Debug for ValueRef<'_> {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                match *self {
                    $(Self::$ty(v) => std::fmt::Debug::fmt(v, f),)*
                    Self::Other(v) => std::fmt::Debug::fmt(v, f),
                }
            }
        }

        impl<'a> From<&'a Value> for ValueRef<'a> {
            #[inline]
            fn from(value: &'a Value) -> Self {
                match value {
                    $(Value::$ty(v) => Self::$ty(v),)*
                    Value::Other(v) => Self::Other(v),
                }
            }
        }

        $(
            impl From<Retained<$ty>> for Value {
                #[inline]
                fn from(value: Retained<$ty>) -> Self {
                    Self::$ty(value)
                }
            }

            impl<'a> From<&'a $ty> for ValueRef<'a> {
                #[inline]
                fn from(value: &'a $ty) -> Self {
                    Self::$ty(value)
                }
            }

            impl value::Sealed for $ty {}

            impl AsValue for $ty {
                #[inline]
                fn as_object(&self) -> &Object {
                    $ty::as_object(self)
                }
            }
        )*
    };
}

value_types!(
    Array, Bool, Data, Date, Dictionary, Double, Endpoint, Fd, Int64, Null, String, Uint64, Uuid
);

macro_rules! eq_hash {
    ($($ty:ident),*) => {
        $(
            impl Eq for $ty {}

            /// Hashes with `xpc_hash`, so equal values hash the same.
            impl Hash for $ty {
                #[inline]
                fn hash<H: Hasher>(&self, state: &mut H) {
                    object::hash(self.as_object(), state);
                }
            }
        )*
    };
}

eq_hash!(
    Bool, Data, Date, Endpoint, Fd, Int64, Null, String, Uint64, Uuid
);

/// Compares with `xpc_equal`, like the value types.
impl PartialEq for Value {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        object::equal(self.as_object(), other.as_object())
    }
}

/// Compares with `xpc_equal`, like the value types.
impl PartialEq for ValueRef<'_> {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        object::equal(self.as_object(), other.as_object())
    }
}

impl<'a> ValueRef<'a> {
    /// Returns the value as a `T`, or `None` if it's another XPC type. It reads a value already in
    /// hand, such as an element during iteration, as [`Dictionary::get_as`] reads an entry.
    ///
    /// [`FromValue`] lists the types `T` can be and the XPC type each reads. A Rust string can
    /// fail, so it needs [`try_get_as`](Self::try_get_as) instead.
    ///
    /// ```
    /// use xpc::message::{Array, ValueRef};
    ///
    /// let array = Array::builder().push(8_u64).push(-1).push(9_u64).build();
    ///
    /// let all: Option<Vec<u64>> = array.iter().map(ValueRef::get_as).collect();
    /// assert_eq!(all, None);
    /// let unsigned: Vec<u64> = array.iter().filter_map(ValueRef::get_as).collect();
    /// assert_eq!(unsigned, [8, 9]);
    /// ```
    #[must_use]
    #[inline]
    pub fn get_as<T: FromValue<'a, Error = Infallible>>(self) -> Option<T> {
        convert::read(Some(self.as_object()))
    }

    /// Returns the value as a `T` like [`get_as`](Self::get_as), or fails if a value read as a
    /// Rust string isn't UTF-8.
    ///
    /// ```
    /// use xpc::message::{Array, GetError, ValueRef};
    ///
    /// # fn main() -> Result<(), GetError> {
    /// let names = Array::builder().push(c"ada").push(c"grace").build();
    ///
    /// let names = names
    ///     .iter()
    ///     .map(ValueRef::try_get_as::<&str>)
    ///     .collect::<Result<Vec<_>, _>>()?;
    /// assert_eq!(names, [Some("ada"), Some("grace")]);
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// Returns [`GetError::Value`] if a value read as a Rust string isn't UTF-8.
    #[inline]
    pub fn try_get_as<T: FromValue<'a>>(self) -> Result<Option<T>, GetError> {
        convert::try_read(Some(self.as_object()))
    }
}

impl From<Value> for Retained<Object> {
    #[inline]
    fn from(value: Value) -> Self {
        value.into_object()
    }
}

impl value::Sealed for Object {}

impl AsValue for Object {
    #[inline]
    fn as_object(&self) -> &Object {
        self
    }
}

impl value::Sealed for ValueRef<'_> {}

impl AsValue for ValueRef<'_> {
    #[inline]
    fn as_object(&self) -> &Object {
        ValueRef::as_object(self)
    }
}

impl value::Sealed for Value {}

impl AsValue for Value {
    #[inline]
    fn as_object(&self) -> &Object {
        Value::as_object(self)
    }
}

impl<T: AsValue + ?Sized> value::Sealed for &T {}

impl<T: AsValue + ?Sized> AsValue for &T {
    #[inline]
    fn as_object(&self) -> &Object {
        T::as_object(self)
    }
}

impl<T: XpcObject + AsValue> value::Sealed for Retained<T> {}

impl<T: XpcObject + AsValue> AsValue for Retained<T> {
    #[inline]
    fn as_object(&self) -> &Object {
        AsValue::as_object(&**self)
    }
}

#[cfg(test)]
mod tests;
