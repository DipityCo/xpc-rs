use std::{cell::UnsafeCell, ffi::CStr, marker::PhantomData, ptr};

use libxpc_sys::{
    xpc_connection_send_message, xpc_copy, xpc_dictionary_create, xpc_dictionary_create_reply,
    xpc_dictionary_get_count, xpc_dictionary_get_remote_connection, xpc_dictionary_get_string,
    xpc_dictionary_get_uuid, xpc_dictionary_get_value, xpc_dictionary_set_bool,
    xpc_dictionary_set_data, xpc_dictionary_set_date, xpc_dictionary_set_double,
    xpc_dictionary_set_int64, xpc_dictionary_set_string, xpc_dictionary_set_uint64,
    xpc_dictionary_set_uuid, xpc_dictionary_set_value, xpc_object_t,
};

use crate::{
    message::{
        Array, Bool, Data, Date, Double, Fd, Int64, MessageRef, String, Uint64, Value,
        debug_assert_not_connection,
    },
    object::Object,
    rc::{Retained, xpc_object},
};

xpc_object! {
    /// An XPC dictionary with C-string keys. Connections send and receive only dictionaries.
    ///
    /// # Examples
    ///
    /// ```
    /// use xpc::message::Dictionary;
    ///
    /// let point = Dictionary::builder()
    ///     .insert_string(c"label", c"origin")
    ///     .insert_int64(c"x", 0)
    ///     .build();
    ///
    /// assert_eq!(point.len(), 2);
    /// assert_eq!(point.get_string(c"label"), Some(c"origin"));
    /// assert!(point.contains_key(c"x"));
    /// assert!(point.get(c"y").is_none());
    /// ```
    #[doc(alias = "XPC_TYPE_DICTIONARY")]
    pub Dictionary: Dictionary
}

/// Sending a received message, or creating its reply, ends the message's transaction and takes its
/// reply port inside libxpc, so two threads doing either to one message at once crash libxpc or
/// answer the request twice. Each of these calls takes the lock that the message's address picks.
/// `xpc_copy` reads none of that state and takes no lock.
static RECEIVED_LOCKS: [UnfairLock; 64] = [const { UnfairLock(UnsafeCell::new(0)) }; 64];

/// A builder for a [`Dictionary`].
#[derive(Debug)]
#[must_use = "a builder does nothing until it is built"]
pub struct DictionaryBuilder {
    dict: Retained<Dictionary>,
}

/// A builder for the reply to a received request.
///
/// Dropping it unsent answers the requester with
/// [`ErrorKind::ConnectionInterrupted`](crate::error::ErrorKind::ConnectionInterrupted).
///
/// # Examples
///
/// ```no_run
/// use xpc::{connection::Listener, message::Dictionary};
///
/// let _listener = Listener::listen(c"com.example.status", |incoming| {
///     let Ok(incoming) = incoming else { return };
///     incoming
///         .activate(|_connection, message| {
///             if let Some(reply) = message.ok().and_then(Dictionary::create_reply) {
///                 reply.insert_string(c"status", c"ready").send();
///             }
///         })
///         .detach();
/// });
/// loop {
///     std::thread::park();
/// }
/// ```
#[derive(Debug)]
#[must_use = "dropping a reply unsent answers the requester with `ConnectionInterrupted`"]
pub struct ReplyBuilder {
    dict: Retained<Dictionary>,
}

macro_rules! typed_getters {
    ($($name:ident -> $value:ty = $ty:ident::$read:ident, $c:literal;)*) => {
        $(
            #[doc = concat!(
                "Returns the `", stringify!($value), "` for `key`, or `None` if the key is missing or holds another type.\n\n",
                "[`", $c, "`](libxpc_sys::", $c, ") returns a default value in both cases."
            )]
            #[doc(alias = $c)]
            #[must_use]
            #[inline]
            pub fn $name(&self, key: &CStr) -> Option<$value> {
                self.get_object(key)?.downcast_ref::<$ty>().map($ty::$read)
            }
        )*
    };
}

impl Dictionary {
    /// Returns a builder for a new dictionary.
    ///
    /// This corresponds to [`xpc_dictionary_create`](libxpc_sys::xpc_dictionary_create).
    #[doc(alias = "xpc_dictionary_create")]
    #[inline]
    pub fn builder() -> DictionaryBuilder {
        // SAFETY: An empty dictionary needs no keys or values
        let raw_dict = unsafe { xpc_dictionary_create(ptr::null(), ptr::null_mut(), 0) };
        DictionaryBuilder {
            // SAFETY: `xpc_dictionary_create` returns a new dictionary with one retain
            dict: unsafe { Retained::from_raw(raw_dict) },
        }
    }

    /// Returns the value for `key`, or `None` if there is none.
    ///
    /// This corresponds to [`xpc_dictionary_get_value`](libxpc_sys::xpc_dictionary_get_value).
    #[doc(alias = "xpc_dictionary_get_value")]
    #[must_use]
    #[inline]
    pub fn get(&self, key: &CStr) -> Option<MessageRef<'_>> {
        self.get_object(key).map(MessageRef::from)
    }

    /// Returns the value for `key` as an [`Object`], or `None` if there is none.
    ///
    /// This corresponds to [`xpc_dictionary_get_value`](libxpc_sys::xpc_dictionary_get_value).
    #[doc(alias = "xpc_dictionary_get_value")]
    #[must_use]
    #[inline]
    pub fn get_object(&self, key: &CStr) -> Option<&Object> {
        // SAFETY: `self` is a live dictionary and `key` is a C string
        let value = unsafe { xpc_dictionary_get_value(self.as_ptr(), key.as_ptr()) };
        // SAFETY: The dictionary holds a retain on its value for as long as `self` is borrowed
        (!value.is_null()).then(|| unsafe { Object::from_ptr(value) })
    }

    /// Returns true if `key` has a value.
    ///
    /// This corresponds to [`xpc_dictionary_get_value`](libxpc_sys::xpc_dictionary_get_value).
    #[doc(alias = "xpc_dictionary_get_value")]
    #[must_use]
    #[inline]
    pub fn contains_key(&self, key: &CStr) -> bool {
        self.get_object(key).is_some()
    }

    typed_getters! {
        get_bool -> bool = Bool::value, "xpc_dictionary_get_bool";
        get_int64 -> i64 = Int64::value, "xpc_dictionary_get_int64";
        get_uint64 -> u64 = Uint64::value, "xpc_dictionary_get_uint64";
        get_double -> f64 = Double::value, "xpc_dictionary_get_double";
    }

    /// Returns the date for `key` in nanoseconds since the Unix epoch, or `None` if the key is
    /// missing or holds another type.
    ///
    /// [`xpc_dictionary_get_date`](libxpc_sys::xpc_dictionary_get_date) returns 0 in both cases.
    #[doc(alias = "xpc_dictionary_get_date")]
    #[must_use]
    #[inline]
    pub fn get_date(&self, key: &CStr) -> Option<i64> {
        self.get_object(key)?
            .downcast_ref::<Date>()
            .map(Date::unix_nanos)
    }

    /// Returns the string for `key`, or `None` if the key is missing or holds another type.
    ///
    /// This corresponds to [`xpc_dictionary_get_string`](libxpc_sys::xpc_dictionary_get_string).
    #[doc(alias = "xpc_dictionary_get_string")]
    #[must_use]
    #[inline]
    pub fn get_string(&self, key: &CStr) -> Option<&CStr> {
        // SAFETY: `self` is a live dictionary and `key` is a C string
        let ptr = unsafe { xpc_dictionary_get_string(self.as_ptr(), key.as_ptr()) };
        // SAFETY: A non-null result is a C string the dictionary owns while `self` is borrowed
        (!ptr.is_null()).then(|| unsafe { String::ptr_to_c_str(ptr) })
    }

    /// Returns the bytes for `key`, or `None` if the key is missing or holds another type.
    ///
    /// [`xpc_dictionary_get_data`](libxpc_sys::xpc_dictionary_get_data) returns null in both cases,
    /// and can also return null for empty data.
    #[doc(alias = "xpc_dictionary_get_data")]
    #[must_use]
    #[inline]
    pub fn get_data(&self, key: &CStr) -> Option<&[u8]> {
        self.get_object(key)?
            .downcast_ref::<Data>()
            .map(Data::as_slice)
    }

    /// Returns the UUID for `key`, or `None` if the key is missing or holds another type.
    ///
    /// This corresponds to [`xpc_dictionary_get_uuid`](libxpc_sys::xpc_dictionary_get_uuid).
    #[doc(alias = "xpc_dictionary_get_uuid")]
    #[must_use]
    #[inline]
    pub fn get_uuid(&self, key: &CStr) -> Option<&[u8; 16]> {
        // SAFETY: `self` is a live dictionary and `key` is a C string
        let ptr = unsafe { xpc_dictionary_get_uuid(self.as_ptr(), key.as_ptr()) };
        // SAFETY: A non-null result is 16 bytes the dictionary owns while `self` is borrowed
        (!ptr.is_null()).then(|| unsafe { &*ptr.cast() })
    }

    /// Returns the dictionary for `key`, or `None` if the key is missing or holds another type.
    #[doc(alias = "xpc_dictionary_get_dictionary")]
    #[must_use]
    #[inline]
    pub fn get_dictionary(&self, key: &CStr) -> Option<&Dictionary> {
        self.get_object(key)?.downcast_ref()
    }

    /// Returns the array for `key`, or `None` if the key is missing or holds another type.
    #[doc(alias = "xpc_dictionary_get_array")]
    #[must_use]
    #[inline]
    pub fn get_array(&self, key: &CStr) -> Option<&Array> {
        self.get_object(key)?.downcast_ref()
    }

    /// Returns the file descriptor for `key`, or `None` if the key is missing or holds another
    /// type. [`Fd::dup`] gives the process its own copy.
    #[doc(alias = "xpc_dictionary_dup_fd")]
    #[must_use]
    #[inline]
    pub fn get_fd(&self, key: &CStr) -> Option<&Fd> {
        self.get_object(key)?.downcast_ref()
    }

    /// Returns the number of keys.
    ///
    /// This corresponds to [`xpc_dictionary_get_count`](libxpc_sys::xpc_dictionary_get_count).
    #[doc(alias = "xpc_dictionary_get_count")]
    #[must_use]
    #[inline]
    pub fn len(&self) -> usize {
        // SAFETY: `self` is a live dictionary
        unsafe { xpc_dictionary_get_count(self.as_ptr()) }
    }

    /// Returns true if the dictionary has no keys.
    #[must_use]
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Returns a builder for the reply to this message, or `None` if it isn't a request awaiting a
    /// reply.
    ///
    /// Only the first call returns a builder.
    ///
    /// This corresponds to
    /// [`xpc_dictionary_create_reply`](libxpc_sys::xpc_dictionary_create_reply).
    ///
    /// # Examples
    ///
    /// A service answers a request from its connection's handler. A dictionary it built itself
    /// isn't a request, so it has no reply to create.
    ///
    /// ```
    /// use xpc::message::Dictionary;
    ///
    /// fn answer(request: &Dictionary) {
    ///     if let Some(reply) = request.create_reply() {
    ///         reply.insert_string(c"status", c"done").send();
    ///     }
    /// }
    ///
    /// let built = Dictionary::builder().build();
    /// assert!(built.create_reply().is_none());
    /// answer(&built);
    /// ```
    #[doc(alias = "xpc_dictionary_create_reply")]
    #[must_use]
    #[inline]
    pub fn create_reply(&self) -> Option<ReplyBuilder> {
        let reply = {
            let _lock = self.is_received().then(|| self.lock());
            // SAFETY: `self` is a live dictionary
            unsafe { xpc_dictionary_create_reply(self.as_ptr()) }
        };
        (!reply.is_null()).then(|| ReplyBuilder {
            // SAFETY: A non-null result is a new dictionary with one retain
            dict: unsafe { Retained::from_raw(reply) },
        })
    }

    /// Returns a copy of the dictionary and its values.
    ///
    /// A copy of a received request doesn't await a reply.
    ///
    /// This corresponds to [`xpc_copy`](libxpc_sys::xpc_copy).
    #[doc(alias = "xpc_copy")]
    #[must_use]
    #[inline]
    pub fn copy(&self) -> Retained<Dictionary> {
        // SAFETY: `self` is a live dictionary
        let copy = non_null_or_abort(unsafe { xpc_copy(self.as_ptr()) });
        // SAFETY: A non-null copy of a dictionary is a new dictionary with one retain
        unsafe { Retained::from_raw(copy) }
    }

    /// Returns true for a received message, and for a reply created from one.
    #[inline]
    pub(crate) fn is_received(&self) -> bool {
        // SAFETY: `self` is a live dictionary
        !unsafe { xpc_dictionary_get_remote_connection(self.as_ptr()) }.is_null()
    }

    #[inline]
    pub(crate) fn lock(&self) -> ReceivedLock {
        debug_assert!(
            self.is_received(),
            "only a received message takes a stripe lock"
        );
        let lock = &RECEIVED_LOCKS[self.as_ptr() as usize / 16 % RECEIVED_LOCKS.len()];
        // SAFETY: The lock is a live static, and the guard unlocks it on this thread
        unsafe { os_unfair_lock_lock(lock.0.get()) };
        ReceivedLock {
            lock,
            _not_send: PhantomData,
        }
    }
}

macro_rules! inserts {
    () => {
        /// Inserts `value` for `key`, replacing any value already there.
        ///
        /// This corresponds to [`xpc_dictionary_set_value`](libxpc_sys::xpc_dictionary_set_value).
        ///
        /// # Panics
        ///
        /// Panics in debug builds if `value` is a connection.
        #[doc(alias = "xpc_dictionary_set_value")]
        #[inline]
        pub fn insert(self, key: &CStr, value: impl Value) -> Self {
            let obj = value.as_object();
            debug_assert_not_connection(obj);
            // SAFETY: `obj` is a live XPC object, and the dictionary takes its own retain on it
            unsafe { xpc_dictionary_set_value(self.dict.as_ptr(), key.as_ptr(), obj.as_ptr()) };
            self
        }

        inserts! {
            insert_bool(bool, "bool") = xpc_dictionary_set_bool, "xpc_dictionary_set_bool";
            insert_int64(i64, "int64") = xpc_dictionary_set_int64, "xpc_dictionary_set_int64";
            insert_uint64(u64, "uint64") = xpc_dictionary_set_uint64, "xpc_dictionary_set_uint64";
            insert_double(f64, "double") = xpc_dictionary_set_double, "xpc_dictionary_set_double";
        }

        /// Inserts a date for `key`, `unix_nanos` nanoseconds after the Unix epoch, replacing any
        /// value already there.
        ///
        /// This corresponds to [`xpc_dictionary_set_date`](libxpc_sys::xpc_dictionary_set_date).
        #[doc(alias = "xpc_dictionary_set_date")]
        #[inline]
        pub fn insert_date(self, key: &CStr, unix_nanos: i64) -> Self {
            // SAFETY: The dictionary is live and unshared, and `key` is a C string
            unsafe { xpc_dictionary_set_date(self.dict.as_ptr(), key.as_ptr(), unix_nanos) };
            self
        }

        /// Inserts `value` as an XPC string for `key`, replacing any value already there. Runtime
        /// text needs a [`CString`](std::ffi::CString) first, as the [module
        /// docs](crate::message#strings-and-keys) show.
        ///
        /// This corresponds to
        /// [`xpc_dictionary_set_string`](libxpc_sys::xpc_dictionary_set_string).
        #[doc(alias = "xpc_dictionary_set_string")]
        #[inline]
        pub fn insert_string(self, key: &CStr, value: &CStr) -> Self {
            // SAFETY: The dictionary is live and unshared, and libxpc copies both C strings
            unsafe { xpc_dictionary_set_string(self.dict.as_ptr(), key.as_ptr(), value.as_ptr()) };
            self
        }

        /// Inserts `value` as XPC data for `key`, replacing any value already there.
        ///
        /// This corresponds to [`xpc_dictionary_set_data`](libxpc_sys::xpc_dictionary_set_data).
        #[doc(alias = "xpc_dictionary_set_data")]
        #[inline]
        pub fn insert_data(self, key: &CStr, value: &[u8]) -> Self {
            // SAFETY: The dictionary is live and unshared, and libxpc copies `value.len()` bytes
            unsafe {
                xpc_dictionary_set_data(
                    self.dict.as_ptr(),
                    key.as_ptr(),
                    value.as_ptr().cast(),
                    value.len(),
                );
            }
            self
        }

        /// Inserts `value` as an XPC UUID for `key`, replacing any value already there.
        ///
        /// This corresponds to [`xpc_dictionary_set_uuid`](libxpc_sys::xpc_dictionary_set_uuid).
        #[doc(alias = "xpc_dictionary_set_uuid")]
        #[inline]
        pub fn insert_uuid(self, key: &CStr, value: &[u8; 16]) -> Self {
            // SAFETY: The dictionary is live and unshared, and libxpc copies the 16 bytes
            unsafe { xpc_dictionary_set_uuid(self.dict.as_ptr(), key.as_ptr(), value.as_ptr()) };
            self
        }
    };
    ($($name:ident($value:ty, $xpc:literal) = $set:ident, $c:literal;)*) => {
        $(
            #[doc = concat!(
                "Inserts `value` as an XPC ", $xpc, " for `key`, replacing any value already there.\n\n",
                "This corresponds to [`", $c, "`](libxpc_sys::", $c, ")."
            )]
            #[doc(alias = $c)]
            #[inline]
            pub fn $name(self, key: &CStr, value: $value) -> Self {
                // SAFETY: The dictionary is live and unshared, and `key` is a C string
                unsafe { $set(self.dict.as_ptr(), key.as_ptr(), value) };
                self
            }
        )*
    };
}

impl DictionaryBuilder {
    inserts!();

    /// Returns the finished dictionary.
    #[must_use]
    #[inline]
    pub fn build(self) -> Retained<Dictionary> {
        self.dict
    }
}

impl Default for DictionaryBuilder {
    #[inline]
    fn default() -> Self {
        Dictionary::builder()
    }
}

impl ReplyBuilder {
    inserts!();

    /// Sends the reply to the requester.
    ///
    /// This corresponds to
    /// [`xpc_dictionary_get_remote_connection`](libxpc_sys::xpc_dictionary_get_remote_connection)
    /// and [`xpc_connection_send_message`](libxpc_sys::xpc_connection_send_message).
    #[inline]
    pub fn send(self) {
        // SAFETY: A reply holds a retain on the connection its request came in on
        let conn = unsafe { xpc_dictionary_get_remote_connection(self.dict.as_ptr()) };
        debug_assert!(!conn.is_null(), "a reply knows its connection");
        // SAFETY: The builder holds the only reference to the reply, so nothing else sends or
        // reads it during the call
        unsafe { xpc_connection_send_message(conn, self.dict.as_ptr()) }
    }
}

/// Aborts if `copy` is null. libxpc can copy any dictionary, so a null copy means it ran out of
/// memory.
#[inline]
fn non_null_or_abort(copy: xpc_object_t) -> xpc_object_t {
    if copy.is_null() {
        crate::block::abort();
    }
    copy
}

#[repr(transparent)]
struct UnfairLock(UnsafeCell<u32>);

// SAFETY: `os_unfair_lock` is built for sharing between threads
unsafe impl Sync for UnfairLock {}

/// `os_unfair_lock` must be unlocked by the thread that locked it, so the guard is `!Send`.
pub(crate) struct ReceivedLock {
    lock: &'static UnfairLock,
    _not_send: PhantomData<*const ()>,
}

impl Drop for ReceivedLock {
    #[inline]
    fn drop(&mut self) {
        // SAFETY: This thread locked it when it created the guard
        unsafe { os_unfair_lock_unlock(self.lock.0.get()) }
    }
}

unsafe extern "C" {
    fn os_unfair_lock_lock(lock: *mut u32);
    fn os_unfair_lock_unlock(lock: *mut u32);
}

#[cfg(test)]
mod tests;
