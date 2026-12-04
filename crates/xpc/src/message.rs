//! XPC messages and the values they hold.
//!
//! ```
//! use xpc::message::{Dictionary, MessageRef};
//!
//! let message = Dictionary::builder()
//!     .insert_string(c"command", c"resize")
//!     .insert_int64(c"width", 800)
//!     .build();
//!
//! assert_eq!(message.get_string(c"command"), Some(c"resize"));
//! assert_eq!(message.get_int64(c"width"), Some(800));
//! assert_eq!(message.get_int64(c"height"), None);
//! assert!(matches!(message.get(c"width"), Some(MessageRef::Int64(w)) if w.value() == 800));
//! ```
//!
//! # Strings and keys
//!
//! Keys and string values are C strings, because libxpc takes nothing else. Fixed text is a
//! `c"…"` literal. Runtime text goes through [`CString::new`](std::ffi::CString::new), which fails
//! if the text holds a nul. libxpc copies every string it's given, so the `CString` can drop as
//! soon as the call returns.
//!
//! ```
//! use std::ffi::CString;
//!
//! use xpc::message::Dictionary;
//!
//! # fn main() -> Result<(), std::ffi::NulError> {
//! let worker = 7;
//! let message = Dictionary::builder()
//!     .insert_string(c"name", &CString::new(format!("worker-{worker}"))?)
//!     .insert_bool(&CString::new(format!("worker-{worker}-ready"))?, true)
//!     .build();
//!
//! assert_eq!(message.get_string(c"name"), Some(c"worker-7"));
//! assert_eq!(message.get_bool(c"worker-7-ready"), Some(true));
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
//! one. So [`Double`], [`Dictionary`], [`Array`], [`Object`] and [`Message`] implement only
//! [`PartialEq`], like `f64`. The other value types also implement [`Eq`] and [`Hash`], so they
//! can key a [`HashMap`](std::collections::HashMap).
//!
//! ```
//! use std::collections::HashSet;
//!
//! use xpc::message::{Dictionary, String};
//!
//! let a = Dictionary::builder().insert_int64(c"id", 7).build();
//! let b = Dictionary::builder().insert_int64(c"id", 7).build();
//! assert_eq!(a, b);
//!
//! let names: HashSet<_> = [String::new(c"a"), String::new(c"b"), String::new(c"a")].into();
//! assert_eq!(names.len(), 2);
//! ```

mod array;
mod data;
mod date;
mod dictionary;
mod endpoint;
mod fd;
mod scalar;
mod string;
mod uuid;

pub use array::{Array, ArrayBuilder, ArrayIter};
pub use data::Data;
pub use date::Date;
pub use dictionary::{Dictionary, DictionaryBuilder, DictionaryIter, ReplyBuilder};
pub use endpoint::Endpoint;
pub use fd::Fd;
pub use scalar::{Bool, Double, Int64, Null, Uint64};
pub use string::String;
pub use uuid::Uuid;

use std::hash::{Hash, Hasher};

use crate::{
    object::{self, Object, Ty},
    rc::{Retained, XpcObject},
};

/// A value that a dictionary or array can hold.
///
/// It's sealed, so only this crate's types implement it.
pub trait Value: value::Sealed {
    /// Returns the value as an [`Object`].
    fn as_object(&self) -> &Object;
}

mod value {
    pub trait Sealed {}
}

/// Panics in debug builds if `obj` is a connection. A connection can arrive here only as an
/// [`Object`], because a connection isn't a [`Value`]. libxpc rejects a message that holds a
/// connection without undefined behavior, so release builds skip the check.
#[inline]
fn debug_assert_not_connection(obj: &Object) {
    debug_assert!(
        !obj.is_ty(&Ty::Connection),
        "a connection can't travel in a message"
    );
}

macro_rules! message_types {
    ($($ty:ident),*) => {
        /// An owned XPC value of any type.
        #[derive(Clone)]
        #[non_exhaustive]
        pub enum Message {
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
        pub enum MessageRef<'a> {
            $(
                #[doc = concat!("Borrows a value of type [`", stringify!($ty), "`].")]
                $ty(&'a $ty),
            )*
            /// Borrows a value of a type without its own variant.
            Other(&'a Object),
        }

        impl Message {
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

        impl<'a> MessageRef<'a> {
            /// Returns the value as an [`Object`].
            #[inline]
            #[must_use]
            pub fn as_object(&self) -> &'a Object {
                match *self {
                    $(Self::$ty(v) => v.as_object(),)*
                    Self::Other(v) => v,
                }
            }

            /// Converts to an owned [`Message`].
            #[inline]
            #[must_use]
            pub fn to_message(self) -> Message {
                match self {
                    $(Self::$ty(v) => Message::$ty(v.to_owned()),)*
                    Self::Other(v) => Message::Other(v.to_owned()),
                }
            }
        }

        impl From<Retained<Object>> for Message {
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

        impl<'a> From<&'a Object> for MessageRef<'a> {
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

        impl std::fmt::Debug for Message {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                std::fmt::Debug::fmt(&MessageRef::from(self), f)
            }
        }

        /// Prints the inner value's `Debug` output.
        impl std::fmt::Debug for MessageRef<'_> {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                match *self {
                    $(Self::$ty(v) => std::fmt::Debug::fmt(v, f),)*
                    Self::Other(v) => std::fmt::Debug::fmt(v, f),
                }
            }
        }

        impl<'a> From<&'a Message> for MessageRef<'a> {
            #[inline]
            fn from(message: &'a Message) -> Self {
                match message {
                    $(Message::$ty(v) => Self::$ty(v),)*
                    Message::Other(v) => Self::Other(v),
                }
            }
        }

        $(
            impl From<Retained<$ty>> for Message {
                #[inline]
                fn from(value: Retained<$ty>) -> Self {
                    Self::$ty(value)
                }
            }

            impl<'a> From<&'a $ty> for MessageRef<'a> {
                #[inline]
                fn from(value: &'a $ty) -> Self {
                    Self::$ty(value)
                }
            }

            impl value::Sealed for $ty {}

            impl Value for $ty {
                #[inline]
                fn as_object(&self) -> &Object {
                    $ty::as_object(self)
                }
            }
        )*
    };
}

message_types!(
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
impl PartialEq for Message {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        object::equal(self.as_object(), other.as_object())
    }
}

/// Compares with `xpc_equal`, like the value types.
impl PartialEq for MessageRef<'_> {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        object::equal(self.as_object(), other.as_object())
    }
}

impl From<Message> for Retained<Object> {
    #[inline]
    fn from(message: Message) -> Self {
        message.into_object()
    }
}

impl value::Sealed for Object {}

impl Value for Object {
    #[inline]
    fn as_object(&self) -> &Object {
        self
    }
}

impl value::Sealed for MessageRef<'_> {}

impl Value for MessageRef<'_> {
    #[inline]
    fn as_object(&self) -> &Object {
        MessageRef::as_object(self)
    }
}

impl value::Sealed for Message {}

impl Value for Message {
    #[inline]
    fn as_object(&self) -> &Object {
        Message::as_object(self)
    }
}

impl<T: Value + ?Sized> value::Sealed for &T {}

impl<T: Value + ?Sized> Value for &T {
    #[inline]
    fn as_object(&self) -> &Object {
        T::as_object(self)
    }
}

impl<T: XpcObject + Value> value::Sealed for Retained<T> {}

impl<T: XpcObject + Value> Value for Retained<T> {
    #[inline]
    fn as_object(&self) -> &Object {
        Value::as_object(&**self)
    }
}

#[cfg(test)]
mod tests;
