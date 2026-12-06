use std::{ffi::CStr, iter::FusedIterator, ops::Range, ptr};

use libxpc_sys::{
    XPC_ARRAY_APPEND, xpc_array_append_value, xpc_array_create, xpc_array_get_count,
    xpc_array_get_string, xpc_array_get_uuid, xpc_array_get_value, xpc_array_set_bool,
    xpc_array_set_data, xpc_array_set_date, xpc_array_set_double, xpc_array_set_int64,
    xpc_array_set_string, xpc_array_set_uint64, xpc_array_set_uuid,
};

use crate::{
    message::{
        AsValue, Bool, Data, Date, Dictionary, Double, Endpoint, Fd, Int64, String, Uint64,
        ValueRef, debug_assert_not_connection,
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
    ///     .push_string(c"first")
    ///     .push_string(c"second")
    ///     .build();
    ///
    /// assert_eq!(names.len(), 2);
    /// assert_eq!(names.get_string(1), Some(c"second"));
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

macro_rules! typed_getters {
    ($($name:ident -> $value:ty = $ty:ident::$read:ident, $c:literal;)*) => {
        $(
            #[doc = concat!(
                "Returns the `", stringify!($value), "` at `index`, or `None` if `index` is out of range or the value is another type.\n\n",
                "[`", $c, "`](libxpc_sys::", $c, ") returns a default value in both cases."
            )]
            #[doc(alias = $c)]
            #[must_use]
            #[inline]
            pub fn $name(&self, index: usize) -> Option<$value> {
                self.get_object(index)?.downcast_ref::<$ty>().map($ty::$read)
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

    typed_getters! {
        get_bool -> bool = Bool::value, "xpc_array_get_bool";
        get_int64 -> i64 = Int64::value, "xpc_array_get_int64";
        get_uint64 -> u64 = Uint64::value, "xpc_array_get_uint64";
        get_double -> f64 = Double::value, "xpc_array_get_double";
    }

    /// Returns the date at `index` in nanoseconds since the Unix epoch, or `None` if `index` is out
    /// of range or the value is another type.
    ///
    /// [`xpc_array_get_date`](libxpc_sys::xpc_array_get_date) returns 0 in both cases.
    #[doc(alias = "xpc_array_get_date")]
    #[must_use]
    #[inline]
    pub fn get_date(&self, index: usize) -> Option<i64> {
        self.get_object(index)?
            .downcast_ref::<Date>()
            .map(Date::unix_nanos)
    }

    /// Returns the string at `index`, or `None` if `index` is out of range or the value is another
    /// type.
    ///
    /// This corresponds to [`xpc_array_get_string`](libxpc_sys::xpc_array_get_string).
    #[doc(alias = "xpc_array_get_string")]
    #[must_use]
    #[inline]
    pub fn get_string(&self, index: usize) -> Option<&CStr> {
        if index >= self.len() {
            return None;
        }
        // SAFETY: `index` is in range
        let ptr = unsafe { xpc_array_get_string(self.as_ptr(), index) };
        // SAFETY: A non-null result is a C string the array owns while `self` is borrowed
        (!ptr.is_null()).then(|| unsafe { String::ptr_to_c_str(ptr) })
    }

    /// Returns the bytes at `index`, or `None` if `index` is out of range or the value is another
    /// type.
    ///
    /// [`xpc_array_get_data`](libxpc_sys::xpc_array_get_data) returns null in both cases, and can
    /// also return null for empty data.
    #[doc(alias = "xpc_array_get_data")]
    #[must_use]
    #[inline]
    pub fn get_data(&self, index: usize) -> Option<&[u8]> {
        self.get_object(index)?
            .downcast_ref::<Data>()
            .map(Data::as_slice)
    }

    /// Returns the UUID at `index`, or `None` if `index` is out of range or the value is another
    /// type.
    ///
    /// This corresponds to [`xpc_array_get_uuid`](libxpc_sys::xpc_array_get_uuid).
    #[doc(alias = "xpc_array_get_uuid")]
    #[must_use]
    #[inline]
    pub fn get_uuid(&self, index: usize) -> Option<&[u8; 16]> {
        if index >= self.len() {
            return None;
        }
        // SAFETY: `index` is in range
        let ptr = unsafe { xpc_array_get_uuid(self.as_ptr(), index) };
        // SAFETY: A non-null result is 16 bytes the array owns while `self` is borrowed
        (!ptr.is_null()).then(|| unsafe { &*ptr.cast() })
    }

    /// Returns the dictionary at `index`, or `None` if `index` is out of range or the value is
    /// another type.
    #[doc(alias = "xpc_array_get_dictionary")]
    #[must_use]
    #[inline]
    pub fn get_dictionary(&self, index: usize) -> Option<&Dictionary> {
        self.get_object(index)?.downcast_ref()
    }

    /// Returns the array at `index`, or `None` if `index` is out of range or the value is another
    /// type.
    #[doc(alias = "xpc_array_get_array")]
    #[must_use]
    #[inline]
    pub fn get_array(&self, index: usize) -> Option<&Array> {
        self.get_object(index)?.downcast_ref()
    }

    /// Returns the file descriptor at `index`, or `None` if `index` is out of range or the value is
    /// another type. [`Fd::dup`] gives the process its own copy.
    #[doc(alias = "xpc_array_dup_fd")]
    #[must_use]
    #[inline]
    pub fn get_fd(&self, index: usize) -> Option<&Fd> {
        self.get_object(index)?.downcast_ref()
    }

    /// Returns the endpoint at `index`, or `None` if `index` is out of range or the value is
    /// another type.
    /// [`PeerConnection::connect_endpoint`](crate::connection::PeerConnection::connect_endpoint)
    /// connects through it.
    #[must_use]
    #[inline]
    pub fn get_endpoint(&self, index: usize) -> Option<&Endpoint> {
        self.get_object(index)?.downcast_ref()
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
    /// let sizes = Array::builder().push_int64(800).push_int64(600).build();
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

macro_rules! typed_pushes {
    ($($name:ident($value:ty, $xpc:literal) = $set:ident, $c:literal;)*) => {
        $(
            #[doc = concat!(
                "Appends `value` as an XPC ", $xpc, ".\n\n",
                "This corresponds to [`", $c, "`](libxpc_sys::", $c, ") with ",
                "[`XPC_ARRAY_APPEND`](libxpc_sys::XPC_ARRAY_APPEND)."
            )]
            #[doc(alias = $c)]
            #[inline]
            pub fn $name(self, value: $value) -> Self {
                // SAFETY: The array is live and unshared
                unsafe { $set(self.array.as_ptr(), XPC_ARRAY_APPEND, value) };
                self
            }
        )*
    };
}

impl ArrayBuilder {
    /// Appends `value`.
    ///
    /// This corresponds to [`xpc_array_append_value`](libxpc_sys::xpc_array_append_value).
    ///
    /// # Panics
    ///
    /// Panics in debug builds if `value` is a connection.
    #[doc(alias = "xpc_array_append_value")]
    #[inline]
    pub fn push(mut self, value: impl AsValue) -> Self {
        self.append(value.as_object());
        self
    }

    #[inline]
    fn append(&mut self, value: &Object) {
        debug_assert_not_connection(value);
        // SAFETY: The array is live and unshared, and it takes its own retain on `value`
        unsafe { xpc_array_append_value(self.array.as_ptr(), value.as_ptr()) };
    }

    typed_pushes! {
        push_bool(bool, "bool") = xpc_array_set_bool, "xpc_array_set_bool";
        push_int64(i64, "int64") = xpc_array_set_int64, "xpc_array_set_int64";
        push_uint64(u64, "uint64") = xpc_array_set_uint64, "xpc_array_set_uint64";
        push_double(f64, "double") = xpc_array_set_double, "xpc_array_set_double";
    }

    /// Appends a date `unix_nanos` nanoseconds after the Unix epoch.
    ///
    /// This corresponds to [`xpc_array_set_date`](libxpc_sys::xpc_array_set_date) with
    /// [`XPC_ARRAY_APPEND`](libxpc_sys::XPC_ARRAY_APPEND).
    #[doc(alias = "xpc_array_set_date")]
    #[inline]
    pub fn push_date(self, unix_nanos: i64) -> Self {
        // SAFETY: The array is live and unshared
        unsafe { xpc_array_set_date(self.array.as_ptr(), XPC_ARRAY_APPEND, unix_nanos) };
        self
    }

    /// Appends `value` as an XPC string. Runtime text needs a [`CString`](std::ffi::CString)
    /// first, as the [module docs](crate::message#strings-and-keys) show.
    ///
    /// This corresponds to [`xpc_array_set_string`](libxpc_sys::xpc_array_set_string) with
    /// [`XPC_ARRAY_APPEND`](libxpc_sys::XPC_ARRAY_APPEND).
    #[doc(alias = "xpc_array_set_string")]
    #[inline]
    pub fn push_string(self, value: &CStr) -> Self {
        // SAFETY: The array is live and unshared, and libxpc copies the C string
        unsafe { xpc_array_set_string(self.array.as_ptr(), XPC_ARRAY_APPEND, value.as_ptr()) };
        self
    }

    /// Appends `value` as XPC data.
    ///
    /// This corresponds to [`xpc_array_set_data`](libxpc_sys::xpc_array_set_data) with
    /// [`XPC_ARRAY_APPEND`](libxpc_sys::XPC_ARRAY_APPEND).
    #[doc(alias = "xpc_array_set_data")]
    #[inline]
    pub fn push_data(self, value: &[u8]) -> Self {
        // SAFETY: The array is live and unshared, and libxpc copies `value.len()` bytes
        unsafe {
            xpc_array_set_data(
                self.array.as_ptr(),
                XPC_ARRAY_APPEND,
                value.as_ptr().cast(),
                value.len(),
            );
        }
        self
    }

    /// Appends `value` as an XPC UUID.
    ///
    /// This corresponds to [`xpc_array_set_uuid`](libxpc_sys::xpc_array_set_uuid) with
    /// [`XPC_ARRAY_APPEND`](libxpc_sys::XPC_ARRAY_APPEND).
    #[doc(alias = "xpc_array_set_uuid")]
    #[inline]
    pub fn push_uuid(self, value: &[u8; 16]) -> Self {
        // SAFETY: The array is live and unshared, and libxpc copies the 16 bytes
        unsafe { xpc_array_set_uuid(self.array.as_ptr(), XPC_ARRAY_APPEND, value.as_ptr()) };
        self
    }

    /// Returns the finished array.
    #[must_use]
    #[inline]
    pub fn build(self) -> Retained<Array> {
        self.array
    }
}

/// Appends each value.
///
/// # Panics
///
/// Panics in debug builds if a value is a connection.
impl<V: AsValue> Extend<V> for ArrayBuilder {
    #[inline]
    fn extend<I: IntoIterator<Item = V>>(&mut self, iter: I) {
        for value in iter {
            self.append(value.as_object());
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
/// assert_eq!(array.get_string(1), Some(c"b"));
/// ```
///
/// # Panics
///
/// Panics in debug builds if a value is a connection.
impl<V: AsValue> FromIterator<V> for ArrayBuilder {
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
