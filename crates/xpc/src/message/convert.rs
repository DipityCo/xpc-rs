use std::{
    convert::Infallible,
    error::Error,
    ffi::{CStr, CString},
    fmt, ptr,
    str::Utf8Error,
};

use libxpc_sys::{
    XPC_ARRAY_APPEND, xpc_array_append_value, xpc_array_set_bool, xpc_array_set_data,
    xpc_array_set_double, xpc_array_set_int64, xpc_array_set_string, xpc_array_set_uint64,
    xpc_dictionary_set_bool, xpc_dictionary_set_data, xpc_dictionary_set_double,
    xpc_dictionary_set_int64, xpc_dictionary_set_string, xpc_dictionary_set_uint64,
    xpc_dictionary_set_value,
};

use crate::{
    message::{
        Array, AsValue, Bool, Data, Dictionary, Double, Int64, Null, String, Uint64,
        debug_assert_not_connection,
    },
    object::Object,
    rc::{Retained, XpcObject},
};

/// A dictionary key: a [`CStr`], [`CString`], [`str`] or [`String`](std::string::String),
/// always passed by reference.
///
/// A C string can't fail. A Rust string fails with [`NulInKey`] if it holds a nul, so it needs
/// [`try_insert`](crate::message::DictionaryBuilder::try_insert) or
/// [`try_get_as`](crate::message::Dictionary::try_get_as). `insert` and
/// [`get_as`](crate::message::Dictionary::get_as) reject a Rust string key at compile time:
///
/// ```compile_fail,E0271
/// use xpc::message::Dictionary;
///
/// let message = Dictionary::builder().insert("count", 1).build();
/// ```
///
/// ```compile_fail,E0271
/// use xpc::message::Dictionary;
///
/// let message = Dictionary::builder().insert(c"count", 1).build();
/// let count: Option<i64> = message.get_as("count");
/// ```
///
/// It's sealed, so only this crate implements it.
#[diagnostic::on_unimplemented(
    message = "`{Self}` can't be an XPC dictionary key",
    label = "not a key",
    note = "a key is a `CStr`, `CString`, `str` or `String`, passed by reference"
)]
pub trait Key: private::SealedKey {
    /// The error is [`Infallible`] for a C string and [`NulInKey`] for a Rust string.
    type Error: Into<NulInKey>;

    #[doc(hidden)]
    fn with_key<R>(&self, f: impl FnOnce(&CStr) -> R) -> Result<R, Self::Error>;
}

/// A Rust value that a dictionary or array can store, as the XPC type below.
///
/// | Rust type | XPC type | Can fail |
/// |---|---|---|
/// | `bool` | [`Bool`](super::Bool) | No |
/// | `i8` to `i64`, `isize` | [`Int64`](super::Int64) | No |
/// | `u8` to `u64`, `usize` | [`Uint64`](super::Uint64) | No |
/// | `f32`, `f64` | [`Double`](super::Double) | No |
/// | `&CStr`, `CString`, `&CString` | [`String`](super::String) | No |
/// | `&str`, `String`, `&String` | [`String`](super::String) | Yes, on a nul |
/// | `&[u8]`, `Vec<u8>`, `&Vec<u8>`, `[u8; N]`, `&[u8; N]` | [`Data`](super::Data) | No |
/// | XPC values and their [`Retained`] forms | their own type | No |
/// | `Option<T>` | as `T`, and for `None` no dictionary entry or an array [`Null`] | As `T` |
///
/// A `None` removes the dictionary key, including a value inserted for it earlier.
///
/// A value that can't fail goes through [`insert`](super::DictionaryBuilder::insert) or
/// [`push`](super::ArrayBuilder::push). One that can fail goes through
/// [`try_insert`](super::DictionaryBuilder::try_insert) or
/// [`try_push`](super::ArrayBuilder::try_push).
///
/// An integer literal is an `i32`, so `insert(c"n", 5)` stores an [`Int64`](super::Int64). A peer
/// that reads it with `xpc_dictionary_get_uint64` gets 0, so an unsigned value needs `5_u64` or a
/// typed variable.
///
/// Each Rust type maps to one XPC type, so another representation needs its XPC value built first.
/// An `i64` stores an [`Int64`](super::Int64), not a [`Date`](super::Date), and bytes store
/// [`Data`](super::Data), not a [`Uuid`](super::Uuid):
///
/// ```
/// use xpc::message::{Date, Dictionary, Uuid};
///
/// let message = Dictionary::builder()
///     .insert(c"created", Date::from_unix_nanos(1_700_000_000_000_000_000))
///     .insert(c"id", Uuid::new([7; 16]))
///     .build();
///
/// let created = message.get_as::<&Date>(c"created").map(Date::unix_nanos);
/// assert_eq!(created, Some(1_700_000_000_000_000_000));
/// assert_eq!(message.get_as::<&Uuid>(c"id").map(Uuid::as_bytes), Some(&[7; 16]));
/// ```
///
/// `insert` rejects a Rust string value at compile time, because it can fail:
///
/// ```compile_fail,E0271
/// use xpc::message::Dictionary;
///
/// let message = Dictionary::builder().insert(c"name", "worker").build();
/// ```
///
/// It's sealed, so only this crate implements it.
#[diagnostic::on_unimplemented(
    message = "`{Self}` can't be stored in an XPC message",
    label = "not an XPC value",
    note = "`xpc::message::ToValue` lists the types a message can store"
)]
pub trait ToValue: private::SealedValue {
    /// The error is [`Infallible`] for most types and [`NulInValue`] for a Rust string.
    type Error: Into<InsertError>;

    #[doc(hidden)]
    fn write(&self, slot: Slot<'_>) -> Result<(), Self::Error>;
}

/// A Rust string key holds a nul, so it can't be a key. It comes from
/// [`try_insert`](super::DictionaryBuilder::try_insert) and
/// [`try_get_as`](super::Dictionary::try_get_as), which a Rust string key needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NulInKey {
    position: usize,
}

impl NulInKey {
    /// Returns the byte index of the first nul in the key.
    #[must_use]
    #[inline]
    pub fn nul_position(&self) -> usize {
        self.position
    }
}

impl fmt::Display for NulInKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "a key holds a nul at byte {}", self.position)
    }
}

impl Error for NulInKey {}

impl From<Infallible> for NulInKey {
    #[inline]
    fn from(never: Infallible) -> Self {
        match never {}
    }
}

/// A Rust string value holds a nul, so it can't be an XPC string. It comes from
/// [`try_insert`](super::DictionaryBuilder::try_insert) and
/// [`try_push`](super::ArrayBuilder::try_push), which a Rust string value needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NulInValue {
    position: usize,
}

impl NulInValue {
    /// Returns the byte index of the first nul in the value.
    #[must_use]
    #[inline]
    pub fn nul_position(&self) -> usize {
        self.position
    }
}

impl fmt::Display for NulInValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "a value holds a nul at byte {}", self.position)
    }
}

impl Error for NulInValue {}

/// The error from [`try_insert`](super::DictionaryBuilder::try_insert) and
/// [`try_push`](super::ArrayBuilder::try_push). It says where the nul was, and never includes the
/// text, because values are often secrets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum InsertError {
    /// The key holds a nul.
    Key(NulInKey),
    /// The value holds a nul.
    Value(NulInValue),
}

impl fmt::Display for InsertError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Key(e) => e.fmt(f),
            Self::Value(e) => e.fmt(f),
        }
    }
}

impl Error for InsertError {}

impl From<NulInKey> for InsertError {
    #[inline]
    fn from(e: NulInKey) -> Self {
        Self::Key(e)
    }
}

impl From<NulInValue> for InsertError {
    #[inline]
    fn from(e: NulInValue) -> Self {
        Self::Value(e)
    }
}

impl From<Infallible> for InsertError {
    #[inline]
    fn from(never: Infallible) -> Self {
        match never {}
    }
}

/// A Rust value that a dictionary, array or [`ValueRef`](super::ValueRef) reads with `get_as` and
/// `try_get_as`, from the XPC type below.
///
/// | Rust type | XPC type read | Can fail |
/// |---|---|---|
/// | `bool` | [`Bool`](super::Bool) | No |
/// | `i64` | [`Int64`](super::Int64) | No |
/// | `u64` | [`Uint64`](super::Uint64) | No |
/// | `f64` | [`Double`](super::Double) | No |
/// | `&CStr`, `CString` | [`String`](super::String) | No |
/// | `&str`, `String` | [`String`](super::String) | Yes, if it isn't UTF-8 |
/// | `&[u8]`, `Vec<u8>` | [`Data`](super::Data) | No |
/// | `&T` for an XPC value `T`, such as `&Dictionary` or `&Null` | `T` | No |
/// | [`Retained<T>`] for an XPC value `T` | `T`, retained | No |
///
/// A value of another XPC type reads as `None`, so `get_as::<u64>` on an [`Int64`](super::Int64)
/// returns `None`. A getter checks the type and never converts. `i32`, `f32` and the other narrow
/// types aren't readable, so a caller reads the wide type and decides with [`TryFrom`] or a cast
/// what an out-of-range value does. `&Object` reads a value of any type.
///
/// ```compile_fail,E0277
/// use xpc::message::Dictionary;
///
/// let message = Dictionary::builder().insert(c"count", 5).build();
/// let count = message.get_as::<i32>(c"count");
/// ```
///
/// libxpc allows a string with a nul inside it. `&CStr`, `CString`, `&str` and `String` read it up
/// to the first nul, as [`String::to_c_str`](super::String::to_c_str) does, and `&String` with
/// [`as_bytes`](super::String::as_bytes) reads all of it.
///
/// An array [`Null`](super::Null), which [`push`](super::ArrayBuilder::push) writes for `None`,
/// reads as `&Null`. A date or UUID reads as its XPC object, [`Date`](super::Date) or
/// [`Uuid`](super::Uuid). Borrowed reads, such as `&str` and `&Dictionary`, borrow from the
/// message, and owned reads, such as `String`, copy.
///
/// A value that can't fail goes through `get_as`. One that can fail goes through `try_get_as`, and
/// `get_as` rejects it at compile time:
///
/// ```compile_fail,E0271
/// use xpc::message::Dictionary;
///
/// let message = Dictionary::builder().insert(c"name", c"worker").build();
/// let name: Option<&str> = message.get_as(c"name");
/// ```
///
/// It's sealed, so only this crate implements it.
#[diagnostic::on_unimplemented(
    message = "`{Self}` can't be read from an XPC message",
    label = "not readable from an XPC value",
    note = "`xpc::message::FromValue` lists the types a message can be read as"
)]
pub trait FromValue<'a>: private::SealedFromValue + Sized {
    /// The error is [`Infallible`] for most types and [`Utf8Error`] for a Rust string.
    type Error: Into<GetError>;

    /// Returns `None` when `value` has another XPC type.
    #[doc(hidden)]
    fn read(value: &'a Object) -> Option<Result<Self, Self::Error>>;
}

/// The error from [`Dictionary::try_get_as`](super::Dictionary::try_get_as),
/// [`Array::try_get_as`](super::Array::try_get_as) and
/// [`ValueRef::try_get_as`](super::ValueRef::try_get_as). It says whether the key or the value was
/// bad and where, and never includes the value, because values are often secrets. Only a dictionary
/// lookup has a key to fail.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum GetError {
    /// The key holds a nul.
    Key(NulInKey),
    /// The value was read as a Rust string, and it isn't UTF-8.
    Value(Utf8Error),
}

impl fmt::Display for GetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Key(e) => e.fmt(f),
            Self::Value(e) => write!(f, "a value isn't UTF-8 from byte {}", e.valid_up_to()),
        }
    }
}

impl Error for GetError {}

impl From<NulInKey> for GetError {
    #[inline]
    fn from(e: NulInKey) -> Self {
        Self::Key(e)
    }
}

impl From<Utf8Error> for GetError {
    #[inline]
    fn from(e: Utf8Error) -> Self {
        Self::Value(e)
    }
}

impl From<Infallible> for GetError {
    #[inline]
    fn from(never: Infallible) -> Self {
        match never {}
    }
}

/// Reads `value` as a `T`, for the getters that can fail.
#[inline]
pub(super) fn try_read<'a, T: FromValue<'a>>(
    value: Option<&'a Object>,
) -> Result<Option<T>, GetError> {
    value.and_then(T::read).transpose().map_err(Into::into)
}

/// Reads `value` as a `T`, for the getters that can't fail.
#[inline]
pub(super) fn read<'a, T: FromValue<'a, Error = Infallible>>(
    value: Option<&'a Object>,
) -> Option<T> {
    let Ok(value) = T::read(value?)?;
    Some(value)
}

pub(super) use private::Slot;

mod private {
    use std::ffi::CStr;

    use super::{Array, Dictionary, Retained};

    pub trait SealedKey {}

    pub trait SealedValue {}

    pub trait SealedFromValue {}

    /// Where a [`ToValue`](super::ToValue) writes: an entry in a dictionary under construction, or
    /// the end of an array under construction. It borrows the builder's object mutably, and a
    /// builder never shares its object before it's built, so a write has the object to itself.
    pub enum Slot<'a> {
        Entry {
            dict: &'a mut Retained<Dictionary>,
            key: &'a CStr,
        },
        Append {
            array: &'a mut Retained<Array>,
        },
    }
}

macro_rules! slot_writes {
    ($($name:ident($value:ty) = $dict:ident, $array:ident;)*) => {
        $(
            #[inline]
            fn $name(self, value: $value) {
                match self {
                    // SAFETY: The slot has the live dictionary to itself, and `key` is a C string
                    Self::Entry { dict, key } => unsafe { $dict(dict.as_ptr(), key.as_ptr(), value) },
                    // SAFETY: The slot has the live array to itself
                    Self::Append { array } => unsafe { $array(array.as_ptr(), XPC_ARRAY_APPEND, value) },
                }
            }
        )*
    };
}

impl Slot<'_> {
    slot_writes! {
        bool(bool) = xpc_dictionary_set_bool, xpc_array_set_bool;
        int64(i64) = xpc_dictionary_set_int64, xpc_array_set_int64;
        uint64(u64) = xpc_dictionary_set_uint64, xpc_array_set_uint64;
        double(f64) = xpc_dictionary_set_double, xpc_array_set_double;
    }

    #[inline]
    fn string(self, value: &CStr) {
        match self {
            // SAFETY: The slot has the live dictionary to itself, and libxpc copies both C strings
            Self::Entry { dict, key } => unsafe {
                xpc_dictionary_set_string(dict.as_ptr(), key.as_ptr(), value.as_ptr());
            },
            // SAFETY: The slot has the live array to itself, and libxpc copies the C string
            Self::Append { array } => unsafe {
                xpc_array_set_string(array.as_ptr(), XPC_ARRAY_APPEND, value.as_ptr());
            },
        }
    }

    #[inline]
    fn data(self, value: &[u8]) {
        let (bytes, len) = (value.as_ptr().cast(), value.len());
        match self {
            // SAFETY: The slot has the live dictionary to itself, and libxpc copies `len` bytes
            Self::Entry { dict, key } => unsafe {
                xpc_dictionary_set_data(dict.as_ptr(), key.as_ptr(), bytes, len);
            },
            // SAFETY: The slot has the live array to itself, and libxpc copies `len` bytes
            Self::Append { array } => unsafe {
                xpc_array_set_data(array.as_ptr(), XPC_ARRAY_APPEND, bytes, len);
            },
        }
    }

    #[inline]
    fn object(self, value: &Object) {
        debug_assert_not_connection(value);
        match self {
            // SAFETY: The slot has the live dictionary to itself, and it takes its own retain on
            // `value`
            Self::Entry { dict, key } => unsafe {
                xpc_dictionary_set_value(dict.as_ptr(), key.as_ptr(), value.as_ptr());
            },
            // SAFETY: The slot has the live array to itself, and it takes its own retain on `value`
            Self::Append { array } => unsafe {
                xpc_array_append_value(array.as_ptr(), value.as_ptr());
            },
        }
    }

    /// Removes the key from a dictionary, and appends [`Null`] to an array, so later indices don't
    /// shift.
    #[inline]
    fn none(self) {
        match self {
            // SAFETY: The slot has the live dictionary to itself, and libxpc removes the key for a
            // null value
            Self::Entry { dict, key } => unsafe {
                xpc_dictionary_set_value(dict.as_ptr(), key.as_ptr(), ptr::null_mut());
            },
            append @ Self::Append { .. } => append.object(Null::new().as_object()),
        }
    }
}

/// The longest text, nul included, that [`with_c_str`] copies on the stack.
const STACK_TEXT: usize = 64;

/// Calls `f` with `text` as a C string, or returns the byte index of its first nul.
pub(super) fn with_c_str<R>(text: &str, f: impl FnOnce(&CStr) -> R) -> Result<R, usize> {
    let bytes = text.as_bytes();
    let first_nul = || bytes.iter().position(|&b| b == 0).unwrap_or_default();
    let mut buf = [0; STACK_TEXT];
    let Some(stack) = buf.get_mut(..=bytes.len()) else {
        let c_string = CString::new(bytes).map_err(|e| e.nul_position())?;
        return Ok(f(&c_string));
    };
    stack[..bytes.len()].copy_from_slice(bytes);
    let c_str = CStr::from_bytes_with_nul(stack).map_err(|_| first_nul())?;
    Ok(f(c_str))
}

impl private::SealedKey for CStr {}

impl Key for CStr {
    type Error = Infallible;

    #[inline]
    fn with_key<R>(&self, f: impl FnOnce(&CStr) -> R) -> Result<R, Infallible> {
        Ok(f(self))
    }
}

impl private::SealedKey for CString {}

impl Key for CString {
    type Error = Infallible;

    #[inline]
    fn with_key<R>(&self, f: impl FnOnce(&CStr) -> R) -> Result<R, Infallible> {
        Ok(f(self))
    }
}

impl private::SealedKey for str {}

impl Key for str {
    type Error = NulInKey;

    #[inline]
    fn with_key<R>(&self, f: impl FnOnce(&CStr) -> R) -> Result<R, NulInKey> {
        with_c_str(self, f).map_err(|position| NulInKey { position })
    }
}

impl private::SealedKey for std::string::String {}

impl Key for std::string::String {
    type Error = NulInKey;

    #[inline]
    fn with_key<R>(&self, f: impl FnOnce(&CStr) -> R) -> Result<R, NulInKey> {
        self.as_str().with_key(f)
    }
}

macro_rules! infallible_values {
    ($($ty:ty => |$value:ident, $slot:ident| $write:expr;)*) => {
        $(
            impl private::SealedValue for $ty {}

            impl ToValue for $ty {
                type Error = Infallible;

                #[inline]
                fn write(&self, $slot: Slot<'_>) -> Result<(), Infallible> {
                    let $value = self;
                    $write;
                    Ok(())
                }
            }
        )*
    };
}

infallible_values! {
    bool => |v, slot| slot.bool(*v);
    i8 => |v, slot| slot.int64((*v).into());
    i16 => |v, slot| slot.int64((*v).into());
    i32 => |v, slot| slot.int64((*v).into());
    i64 => |v, slot| slot.int64(*v);
    isize => |v, slot| slot.int64(*v as i64);
    u8 => |v, slot| slot.uint64((*v).into());
    u16 => |v, slot| slot.uint64((*v).into());
    u32 => |v, slot| slot.uint64((*v).into());
    u64 => |v, slot| slot.uint64(*v);
    usize => |v, slot| slot.uint64(*v as u64);
    f32 => |v, slot| slot.double((*v).into());
    f64 => |v, slot| slot.double(*v);
    &CStr => |v, slot| slot.string(v);
    CString => |v, slot| slot.string(v);
    &CString => |v, slot| slot.string(v);
    &[u8] => |v, slot| slot.data(v);
    Vec<u8> => |v, slot| slot.data(v);
    &Vec<u8> => |v, slot| slot.data(v);
}

impl<const N: usize> private::SealedValue for [u8; N] {}

impl<const N: usize> ToValue for [u8; N] {
    type Error = Infallible;

    #[inline]
    fn write(&self, slot: Slot<'_>) -> Result<(), Infallible> {
        slot.data(self);
        Ok(())
    }
}

impl<const N: usize> private::SealedValue for &[u8; N] {}

impl<const N: usize> ToValue for &[u8; N] {
    type Error = Infallible;

    #[inline]
    fn write(&self, slot: Slot<'_>) -> Result<(), Infallible> {
        slot.data(*self);
        Ok(())
    }
}

macro_rules! text_values {
    ($($ty:ty),*) => {
        $(
            impl private::SealedValue for $ty {}

            impl ToValue for $ty {
                type Error = NulInValue;

                #[inline]
                fn write(&self, slot: Slot<'_>) -> Result<(), NulInValue> {
                    with_c_str(self, |text| slot.string(text))
                        .map_err(|position| NulInValue { position })
                }
            }
        )*
    };
}

text_values!(&str, std::string::String, &std::string::String);

impl<V: ToValue> private::SealedValue for Option<V> {}

impl<V: ToValue> ToValue for Option<V> {
    type Error = V::Error;

    #[inline]
    fn write(&self, slot: Slot<'_>) -> Result<(), V::Error> {
        let Some(value) = self else {
            slot.none();
            return Ok(());
        };
        value.write(slot)
    }
}

impl<T: AsValue + ?Sized> private::SealedValue for T {}

impl<T: AsValue + ?Sized> ToValue for T {
    type Error = Infallible;

    #[inline]
    fn write(&self, slot: Slot<'_>) -> Result<(), Infallible> {
        slot.object(self.as_object());
        Ok(())
    }
}

macro_rules! infallible_reads {
    ($($ty:ty => |$value:ident| $read:expr;)*) => {
        $(
            impl<'a> private::SealedFromValue for $ty {}

            impl<'a> FromValue<'a> for $ty {
                type Error = Infallible;

                #[inline]
                fn read($value: &'a Object) -> Option<Result<Self, Infallible>> {
                    $read.map(Ok)
                }
            }
        )*
    };
}

infallible_reads! {
    bool => |v| v.downcast_ref().map(Bool::value);
    i64 => |v| v.downcast_ref().map(Int64::value);
    u64 => |v| v.downcast_ref().map(Uint64::value);
    f64 => |v| v.downcast_ref().map(Double::value);
    &'a CStr => |v| v.downcast_ref().map(String::to_c_str);
    CString => |v| v.downcast_ref().map(|s: &String| s.to_c_str().to_owned());
    &'a [u8] => |v| v.downcast_ref().map(Data::as_slice);
    Vec<u8> => |v| v.downcast_ref().map(|d: &Data| d.as_slice().to_vec());
}

impl private::SealedFromValue for &str {}

impl<'a> FromValue<'a> for &'a str {
    type Error = Utf8Error;

    #[inline]
    fn read(value: &'a Object) -> Option<Result<Self, Utf8Error>> {
        value.downcast_ref().map(|s: &String| s.to_c_str().to_str())
    }
}

impl private::SealedFromValue for std::string::String {}

impl<'a> FromValue<'a> for std::string::String {
    type Error = Utf8Error;

    #[inline]
    fn read(value: &'a Object) -> Option<Result<Self, Utf8Error>> {
        <&str>::read(value).map(|text| text.map(ToOwned::to_owned))
    }
}

impl<T: XpcObject + AsValue> private::SealedFromValue for &T {}

impl<'a, T: XpcObject + AsValue> FromValue<'a> for &'a T {
    type Error = Infallible;

    #[inline]
    fn read(value: &'a Object) -> Option<Result<Self, Infallible>> {
        value.downcast_ref().map(Ok)
    }
}

impl<T: XpcObject + AsValue> private::SealedFromValue for Retained<T> {}

impl<'a, T: XpcObject + AsValue> FromValue<'a> for Retained<T> {
    type Error = Infallible;

    #[inline]
    fn read(value: &'a Object) -> Option<Result<Self, Infallible>> {
        value.downcast_ref().map(|v| Ok(Retained::retain(v)))
    }
}

#[cfg(test)]
mod tests;
