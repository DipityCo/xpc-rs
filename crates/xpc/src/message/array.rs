use std::{convert::Infallible, ffi::CStr, iter::FusedIterator, ops::Range, ptr};

use libxpc_sys::{xpc_array_create, xpc_array_get_count, xpc_array_get_value};

use crate::{
    message::{
        Date, Dictionary, Endpoint, Fd, FromValue, GetError, InsertError, ToValue, Uuid, ValueRef,
        convert::{self, Slot},
    },
    object::Object,
    rc::{Retained, xpc_object},
};

xpc_object! {
    /// An XPC array.
    ///
    /// # Examples
    ///
    /// ```
    /// use xpc::message::Array;
    ///
    /// let names = Array::builder()
    ///     .push(c"first")
    ///     .push(c"second")
    ///     .build();
    ///
    /// assert_eq!(names.len(), 2);
    /// assert_eq!(names.get_as(1), Some(c"second"));
    /// assert!(names.get(2).is_none());
    /// ```
    #[doc(alias = "XPC_TYPE_ARRAY")]
    pub Array: Array
}

/// A builder for an [`Array`].
#[derive(Debug)]
#[must_use = "a builder does nothing until it is built"]
pub struct ArrayBuilder {
    array: Retained<Array>,
}

macro_rules! deprecated_getters {
    ($($name:ident -> $value:ty;)*) => {
        $(
            #[doc = concat!(
                "Returns the `", stringify!($value), "` at `index`, or `None` if `index` is out of range or the value is another type."
            )]
            #[deprecated(note = "use `get_as`")]
            #[must_use]
            #[inline]
            pub fn $name(&self, index: usize) -> Option<$value> {
                self.get_as(index)
            }
        )*
    };
}

impl Array {
    /// Returns a builder for a new array.
    ///
    /// This corresponds to [`xpc_array_create`](libxpc_sys::xpc_array_create).
    #[doc(alias = "xpc_array_create")]
    #[inline]
    pub fn builder() -> ArrayBuilder {
        // SAFETY: An empty array needs no objects
        let raw_array = unsafe { xpc_array_create(ptr::null(), 0) };
        ArrayBuilder {
            // SAFETY: `xpc_array_create` returns a new array with one retain
            array: unsafe { Retained::from_raw(raw_array) },
        }
    }

    /// Returns the value at `index`, or `None` if `index` is out of range.
    ///
    /// This corresponds to [`xpc_array_get_value`](libxpc_sys::xpc_array_get_value).
    #[doc(alias = "xpc_array_get_value")]
    #[must_use]
    #[inline]
    pub fn get(&self, index: usize) -> Option<ValueRef<'_>> {
        self.get_object(index).map(ValueRef::from)
    }

    /// Returns the value at `index` as an [`Object`], or `None` if `index` is out of range.
    ///
    /// This corresponds to [`xpc_array_get_value`](libxpc_sys::xpc_array_get_value).
    #[doc(alias = "xpc_array_get_value")]
    #[must_use]
    #[inline]
    pub fn get_object(&self, index: usize) -> Option<&Object> {
        if index >= self.len() {
            return None;
        }
        // SAFETY: `index` is in range
        Some(unsafe { self.get_unchecked(index) })
    }

    /// # Safety
    ///
    /// `index` must be less than `self.len()`.
    #[inline]
    unsafe fn get_unchecked(&self, index: usize) -> &Object {
        // SAFETY: The caller guarantees `index` is in range, and the array holds a retain on its
        // value for as long as `self` is borrowed
        unsafe { Object::from_ptr(xpc_array_get_value(self.as_ptr(), index)) }
    }

    /// Returns the value at `index` as a `T`, or `None` if `index` is out of range or the value is
    /// another XPC type.
    ///
    /// [`FromValue`] lists the types `T` can be and the XPC type each reads. A value read as a Rust
    /// string can fail, so it needs [`try_get_as`](Self::try_get_as) instead. An array
    /// [`Null`](super::Null) reads as `&Null`, not as the type that was pushed.
    ///
    /// ```
    /// use xpc::message::{Array, Null};
    ///
    /// let offsets = Array::builder().push(None::<u64>).push(4096_u64).build();
    ///
    /// assert_eq!(offsets.get_as::<u64>(0), None);
    /// assert!(offsets.get_as::<&Null>(0).is_some());
    /// assert_eq!(offsets.get_as(1), Some(4096_u64));
    /// assert_eq!(offsets.get_as::<u64>(2), None);
    /// ```
    #[doc(
        alias = "xpc_array_get_bool",
        alias = "xpc_array_get_int64",
        alias = "xpc_array_get_uint64",
        alias = "xpc_array_get_double",
        alias = "xpc_array_get_date",
        alias = "xpc_array_get_string",
        alias = "xpc_array_get_data",
        alias = "xpc_array_get_uuid",
        alias = "xpc_array_get_dictionary",
        alias = "xpc_array_get_array",
        alias = "xpc_array_dup_fd"
    )]
    #[must_use]
    #[inline]
    pub fn get_as<'a, T: FromValue<'a, Error = Infallible>>(&'a self, index: usize) -> Option<T> {
        convert::read(self.get_object(index))
    }

    /// Returns the value at `index` as a `T` like [`get_as`](Self::get_as), or fails if a value
    /// read as a Rust string isn't UTF-8.
    ///
    /// # Errors
    ///
    /// Returns [`GetError::Value`] if a value read as a Rust string isn't UTF-8.
    #[inline]
    pub fn try_get_as<'a, T: FromValue<'a>>(&'a self, index: usize) -> Result<Option<T>, GetError> {
        convert::try_read(self.get_object(index))
    }

    deprecated_getters! {
        get_bool -> bool;
        get_int64 -> i64;
        get_uint64 -> u64;
        get_double -> f64;
        get_data -> &[u8];
        get_dictionary -> &Dictionary;
        get_array -> &Array;
        get_endpoint -> &Endpoint;
    }

    /// Returns the date at `index` in nanoseconds since the Unix epoch, or `None` if `index` is out
    /// of range or the value is another type.
    #[deprecated(note = "use `get_as::<&Date>(index).map(Date::unix_nanos)`")]
    #[must_use]
    #[inline]
    pub fn get_date(&self, index: usize) -> Option<i64> {
        self.get_as(index).map(Date::unix_nanos)
    }

    /// Returns the string at `index`, or `None` if `index` is out of range or the value is another
    /// type.
    #[deprecated(note = "use `get_as::<&CStr>`, or `try_get_as::<&str>` for UTF-8")]
    #[must_use]
    #[inline]
    pub fn get_string(&self, index: usize) -> Option<&CStr> {
        self.get_as(index)
    }

    /// Returns the UUID at `index`, or `None` if `index` is out of range or the value is another
    /// type.
    #[deprecated(note = "use `get_as::<&Uuid>(index).map(Uuid::as_bytes)`")]
    #[must_use]
    #[inline]
    pub fn get_uuid(&self, index: usize) -> Option<&[u8; 16]> {
        self.get_as(index).map(Uuid::as_bytes)
    }

    /// Returns the file descriptor at `index`, or `None` if `index` is out of range or the value is
    /// another type.
    #[deprecated(note = "use `get_as::<&Fd>`")]
    #[must_use]
    #[inline]
    pub fn get_fd(&self, index: usize) -> Option<&Fd> {
        self.get_as(index)
    }

    /// Returns the number of values.
    ///
    /// This corresponds to [`xpc_array_get_count`](libxpc_sys::xpc_array_get_count).
    #[doc(alias = "xpc_array_get_count")]
    #[must_use]
    #[inline]
    pub fn len(&self) -> usize {
        // SAFETY: `self` is a live array
        unsafe { xpc_array_get_count(self.as_ptr()) }
    }

    /// Returns true if the array has no values.
    #[must_use]
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Returns an iterator over the values in order.
    ///
    /// ```
    /// use xpc::message::{Array, ValueRef};
    ///
    /// let sizes = Array::builder().push(800).push(600).build();
    /// let total: i64 = sizes
    ///     .iter()
    ///     .filter_map(|value| match value {
    ///         ValueRef::Int64(n) => Some(n.value()),
    ///         _ => None,
    ///     })
    ///     .sum();
    /// assert_eq!(total, 1400);
    /// ```
    #[inline]
    pub fn iter(&self) -> ArrayIter<'_> {
        ArrayIter {
            array: self,
            indices: 0..self.len(),
        }
    }
}

/// An iterator over an array's values, from [`Array::iter`].
///
/// It reads the array's length once, when it is created.
#[derive(Debug, Clone)]
#[must_use = "iterators do nothing unless consumed"]
pub struct ArrayIter<'a> {
    array: &'a Array,
    indices: Range<usize>,
}

impl<'a> Iterator for ArrayIter<'a> {
    type Item = ValueRef<'a>;

    #[inline]
    fn next(&mut self) -> Option<ValueRef<'a>> {
        let index = self.indices.next()?;
        // SAFETY: `indices` stays below the length, and nothing changes the array while it is
        // borrowed
        Some(ValueRef::from(unsafe { self.array.get_unchecked(index) }))
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.indices.size_hint()
    }
}

impl DoubleEndedIterator for ArrayIter<'_> {
    #[inline]
    fn next_back(&mut self) -> Option<Self::Item> {
        let index = self.indices.next_back()?;
        // SAFETY: `indices` stays below the length, and nothing changes the array while it is
        // borrowed
        Some(ValueRef::from(unsafe { self.array.get_unchecked(index) }))
    }
}

impl ExactSizeIterator for ArrayIter<'_> {}

impl FusedIterator for ArrayIter<'_> {}

impl<'a> IntoIterator for &'a Array {
    type Item = ValueRef<'a>;
    type IntoIter = ArrayIter<'a>;

    #[inline]
    fn into_iter(self) -> ArrayIter<'a> {
        self.iter()
    }
}

impl<'a> IntoIterator for &'a Retained<Array> {
    type Item = ValueRef<'a>;
    type IntoIter = ArrayIter<'a>;

    #[inline]
    fn into_iter(self) -> ArrayIter<'a> {
        self.iter()
    }
}

macro_rules! deprecated_pushes {
    ($($name:ident($value:ty);)*) => {
        $(
            #[doc = concat!("Appends a `", stringify!($value), "`.")]
            #[deprecated(note = "use `push`")]
            #[inline]
            pub fn $name(self, value: $value) -> Self {
                self.push(value)
            }
        )*
    };
}

impl ArrayBuilder {
    /// Appends `value`. A `None` value appends [`Null`](super::Null), so later indices don't shift.
    ///
    /// [`ToValue`] lists the types `value` can be and the XPC type each becomes. A Rust string can
    /// hold a nul, so it needs [`try_push`](Self::try_push) instead.
    ///
    /// # Panics
    ///
    /// Panics in debug builds if `value` is a connection.
    #[doc(
        alias = "xpc_array_append_value",
        alias = "xpc_array_set_bool",
        alias = "xpc_array_set_int64",
        alias = "xpc_array_set_uint64",
        alias = "xpc_array_set_double",
        alias = "xpc_array_set_string",
        alias = "xpc_array_set_data"
    )]
    #[expect(
        clippy::needless_pass_by_value,
        reason = "owned values such as `String` and `Vec<u8>` are written in place"
    )]
    #[inline]
    pub fn push<V: ToValue<Error = Infallible>>(mut self, value: V) -> Self {
        let Ok(()) = value.write(Slot::Append {
            array: &mut self.array,
        });
        self
    }

    /// Appends `value` like [`push`](Self::push), or fails if a Rust string holds a nul. A failure
    /// drops the builder, so a message with a bad value is never sent half-built.
    ///
    /// # Errors
    ///
    /// Returns [`InsertError::Value`] if a Rust string holds a nul.
    ///
    /// # Panics
    ///
    /// Panics in debug builds if `value` is a connection.
    #[expect(
        clippy::needless_pass_by_value,
        reason = "owned values such as `String` and `Vec<u8>` are written in place"
    )]
    #[inline]
    pub fn try_push<V: ToValue>(mut self, value: V) -> Result<Self, InsertError> {
        value
            .write(Slot::Append {
                array: &mut self.array,
            })
            .map_err(Into::into)?;
        Ok(self)
    }

    deprecated_pushes! {
        push_bool(bool);
        push_int64(i64);
        push_uint64(u64);
        push_double(f64);
        push_string(&CStr);
        push_data(&[u8]);
    }

    /// Appends a date `unix_nanos` nanoseconds after the Unix epoch.
    #[deprecated(note = "use `push(Date::from_unix_nanos(unix_nanos))`")]
    #[inline]
    pub fn push_date(self, unix_nanos: i64) -> Self {
        self.push(Date::from_unix_nanos(unix_nanos))
    }

    /// Appends `value` as an XPC UUID.
    #[deprecated(note = "use `push(Uuid::new(bytes))`")]
    #[inline]
    pub fn push_uuid(self, value: &[u8; 16]) -> Self {
        self.push(Uuid::new(*value))
    }

    /// Returns the finished array.
    #[must_use]
    #[inline]
    pub fn build(self) -> Retained<Array> {
        self.array
    }
}

/// Appends each value like [`push`](ArrayBuilder::push).
///
/// # Panics
///
/// Panics in debug builds if a value is a connection.
impl<V: ToValue<Error = Infallible>> Extend<V> for ArrayBuilder {
    #[inline]
    fn extend<I: IntoIterator<Item = V>>(&mut self, iter: I) {
        for value in iter {
            let Ok(()) = value.write(Slot::Append {
                array: &mut self.array,
            });
        }
    }
}

/// Builds an array from values in order.
///
/// ```
/// use xpc::message::{ArrayBuilder, String};
///
/// let names = [c"a", c"b"].map(String::new);
/// let array = names.iter().collect::<ArrayBuilder>().build();
/// assert_eq!(array.get_as(1), Some(c"b"));
/// ```
///
/// # Panics
///
/// Panics in debug builds if a value is a connection.
impl<V: ToValue<Error = Infallible>> FromIterator<V> for ArrayBuilder {
    #[inline]
    fn from_iter<I: IntoIterator<Item = V>>(iter: I) -> Self {
        let mut builder = Array::builder();
        builder.extend(iter);
        builder
    }
}

impl Default for ArrayBuilder {
    #[inline]
    fn default() -> Self {
        Array::builder()
    }
}

#[cfg(test)]
mod tests;
