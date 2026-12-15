use std::{
    any::Any,
    cell::UnsafeCell,
    convert::Infallible,
    ffi::CStr,
    iter::FusedIterator,
    marker::PhantomData,
    ops::ControlFlow,
    panic::{self, AssertUnwindSafe},
    ptr, thread, vec,
};

use libxpc_sys::{
    xpc_connection_send_message, xpc_copy, xpc_dictionary_apply, xpc_dictionary_create,
    xpc_dictionary_create_reply, xpc_dictionary_get_count, xpc_dictionary_get_remote_connection,
    xpc_dictionary_get_value,
};

use crate::{
    block::with_stack_applier_block,
    message::{
        Array, Date, Endpoint, Fd, FromValue, GetError, InsertError, Key, ToValue, Uuid, ValueRef,
        cache_bytes,
        convert::{self, Slot},
    },
    object::{Object, non_null_or_abort},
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
    ///     .insert(c"label", c"origin")
    ///     .insert(c"x", 0)
    ///     .build();
    ///
    /// assert_eq!(point.len(), 2);
    /// assert_eq!(point.get_as(c"label"), Some(c"origin"));
    /// assert!(point.contains_key(c"x"));
    /// assert!(point.get(c"y").is_none());
    /// ```
    #[doc(alias = "XPC_TYPE_DICTIONARY")]
    pub Dictionary: Dictionary
}

/// Sending a received message, or creating its reply, ends the message's transaction and takes its
/// reply port inside libxpc, so two threads doing either to one message at once crash libxpc or
/// answer the request twice. Each of these calls takes the lock that the message's address picks.
/// `Debug` takes the lock of every received message it describes, nested ones included, because
/// libxpc's description prints that state. `xpc_copy` reads none of it and takes no lock.
static RECEIVED_LOCKS: [UnfairLock; 64] = [const { UnfairLock(UnsafeCell::new(0)) }; 64];

/// A builder for a [`Dictionary`].
///
/// A built dictionary doesn't change. To send an amended copy, collect its entries into a new
/// builder. A later insert replaces the value already there for its key.
///
/// # Examples
///
/// ```
/// use xpc::message::{Dictionary, DictionaryBuilder};
///
/// let request = Dictionary::builder()
///     .insert(c"op", c"read")
///     .insert(c"interactive", true)
///     .build();
///
/// let next = request
///     .iter()
///     .collect::<DictionaryBuilder>()
///     .insert(c"op", c"next")
///     .insert(c"offset", 4096_u64)
///     .build();
///
/// assert_eq!(next.get_as(c"op"), Some(c"next"));
/// assert_eq!(next.get_as(c"interactive"), Some(true));
/// assert_eq!(request.get_as(c"op"), Some(c"read"));
/// ```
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
/// A request has only one reply, and a failed [`try_insert`](Self::try_insert) drops it. To answer
/// with an error instead, build the fallible fields in a [`DictionaryBuilder`] and extend the reply
/// with them, as the second example does.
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
///                 reply.insert(c"status", c"ready").send();
///             }
///         })
///         .detach();
/// });
/// loop {
///     std::thread::park();
/// }
/// ```
///
/// A reply that holds Rust strings, with an error when one holds a nul:
///
/// ```no_run
/// use xpc::{
///     connection::Listener,
///     message::{Dictionary, DictionaryBuilder, InsertError},
/// };
///
/// fn status(cwd: &str) -> Result<DictionaryBuilder, InsertError> {
///     Dictionary::builder()
///         .insert(c"status", c"ready")
///         .try_insert(c"cwd", cwd)
/// }
///
/// let _listener = Listener::listen(c"com.example.status", |incoming| {
///     let Ok(incoming) = incoming else { return };
///     incoming
///         .activate(|_connection, message| {
///             let Some(mut reply) = message.ok().and_then(Dictionary::create_reply) else {
///                 return;
///             };
///             let cwd = std::env::current_dir().unwrap_or_default();
///             match status(&cwd.to_string_lossy()) {
///                 Ok(body) => reply.extend(body.build().iter()),
///                 Err(_) => reply = reply.insert(c"error", c"the status holds a nul"),
///             }
///             reply.send();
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

macro_rules! deprecated_getters {
    ($($name:ident -> $value:ty;)*) => {
        $(
            #[doc = concat!(
                "Returns the `", stringify!($value), "` for `key`, or `None` if the key is missing or holds another type."
            )]
            #[deprecated(note = "use `get_as`")]
            #[must_use]
            #[inline]
            pub fn $name(&self, key: &CStr) -> Option<$value> {
                self.get_as(key)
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
    pub fn get(&self, key: &CStr) -> Option<ValueRef<'_>> {
        self.get_object(key).map(ValueRef::from)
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
        (!value.is_null()).then(|| {
            // SAFETY: The dictionary holds a retain on its value for as long as `self` is borrowed
            let value = unsafe { Object::from_ptr(value) };
            cache_unpacked(self.is_received(), value);
            value
        })
    }

    /// Returns true if `key` has a value.
    ///
    /// This corresponds to [`xpc_dictionary_get_value`](libxpc_sys::xpc_dictionary_get_value).
    #[doc(alias = "xpc_dictionary_get_value")]
    #[must_use]
    #[inline]
    pub fn contains_key(&self, key: &CStr) -> bool {
        // SAFETY: `self` is a live dictionary and `key` is a C string
        !unsafe { xpc_dictionary_get_value(self.as_ptr(), key.as_ptr()) }.is_null()
    }

    /// Returns the value for `key` as a `T`, or `None` if the key is missing or holds another XPC
    /// type.
    ///
    /// [`FromValue`] lists the types `T` can be and the XPC type each reads. A Rust string key, or a
    /// value read as a Rust string, can fail, so it needs [`try_get_as`](Self::try_get_as) instead.
    ///
    /// ```
    /// use xpc::message::Dictionary;
    ///
    /// let reply = Dictionary::builder()
    ///     .insert(c"ok", true)
    ///     .insert(c"offset", 4096_u64)
    ///     .insert(c"name", c"worker")
    ///     .build();
    ///
    /// assert_eq!(reply.get_as(c"ok"), Some(true));
    /// assert_eq!(reply.get_as::<u64>(c"offset"), Some(4096));
    /// assert_eq!(reply.get_as::<i64>(c"offset"), None);
    /// assert_eq!(reply.get_as(c"name"), Some(c"worker"));
    /// ```
    #[doc(
        alias = "xpc_dictionary_get_bool",
        alias = "xpc_dictionary_get_int64",
        alias = "xpc_dictionary_get_uint64",
        alias = "xpc_dictionary_get_double",
        alias = "xpc_dictionary_get_date",
        alias = "xpc_dictionary_get_string",
        alias = "xpc_dictionary_get_data",
        alias = "xpc_dictionary_get_uuid",
        alias = "xpc_dictionary_get_dictionary",
        alias = "xpc_dictionary_get_array",
        alias = "xpc_dictionary_dup_fd"
    )]
    #[must_use]
    #[inline]
    pub fn get_as<'a, T>(&'a self, key: &(impl Key<Error = Infallible> + ?Sized)) -> Option<T>
    where
        T: FromValue<'a, Error = Infallible>,
    {
        let Ok(value) = key.with_key(|key| self.get_object(key));
        convert::read(value)
    }

    /// Returns the value for `key` as a `T` like [`get_as`](Self::get_as), or fails if a Rust
    /// string key holds a nul or a value read as a Rust string isn't UTF-8.
    ///
    /// A bad key is an error, never `None`, so it can't pass for a missing one.
    ///
    /// ```
    /// use xpc::message::{Dictionary, GetError};
    ///
    /// # fn main() -> Result<(), GetError> {
    /// let values = Dictionary::builder().insert(c"user", c"ada").build();
    /// let name = std::string::String::from("user");
    ///
    /// let value: Option<&str> = values.try_get_as(name.as_str())?;
    /// assert_eq!(value, Some("ada"));
    /// assert!(matches!(values.try_get_as::<&str>("us\0er"), Err(GetError::Key(_))));
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// Returns [`GetError::Key`] if the key holds a nul, and [`GetError::Value`] if a value read as
    /// a Rust string isn't UTF-8.
    #[inline]
    pub fn try_get_as<'a, T>(&'a self, key: &(impl Key + ?Sized)) -> Result<Option<T>, GetError>
    where
        T: FromValue<'a>,
    {
        let value = key
            .with_key(|key| self.get_object(key))
            .map_err(Into::into)?;
        convert::try_read(value)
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

    /// Returns the date for `key` in nanoseconds since the Unix epoch, or `None` if the key is
    /// missing or holds another type.
    #[deprecated(note = "use `get_as::<&Date>(key).map(Date::unix_nanos)`")]
    #[must_use]
    #[inline]
    pub fn get_date(&self, key: &CStr) -> Option<i64> {
        self.get_as(key).map(Date::unix_nanos)
    }

    /// Returns the string for `key`, or `None` if the key is missing or holds another type.
    #[deprecated(note = "use `get_as::<&CStr>`, or `try_get_as::<&str>` for UTF-8")]
    #[must_use]
    #[inline]
    pub fn get_string(&self, key: &CStr) -> Option<&CStr> {
        self.get_as(key)
    }

    /// Returns the UUID for `key`, or `None` if the key is missing or holds another type.
    #[deprecated(note = "use `get_as::<&Uuid>(key).map(Uuid::as_bytes)`")]
    #[must_use]
    #[inline]
    pub fn get_uuid(&self, key: &CStr) -> Option<&[u8; 16]> {
        self.get_as(key).map(Uuid::as_bytes)
    }

    /// Returns the file descriptor for `key`, or `None` if the key is missing or holds another
    /// type.
    #[deprecated(note = "use `get_as::<&Fd>`")]
    #[must_use]
    #[inline]
    pub fn get_fd(&self, key: &CStr) -> Option<&Fd> {
        self.get_as(key)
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

    /// Returns an iterator over the keys and values, in no particular order.
    ///
    /// libxpc lists a dictionary's entries only through a callback, so the iterator collects them
    /// all before it yields the first. [`try_for_each`](Self::try_for_each) visits them without
    /// collecting, and can stop early.
    ///
    /// ```
    /// use xpc::message::{Dictionary, ValueRef};
    ///
    /// let message = Dictionary::builder()
    ///     .insert(c"width", 800)
    ///     .insert(c"height", 600)
    ///     .build();
    ///
    /// let mut area = 1;
    /// for (_, value) in &message {
    ///     if let ValueRef::Int64(n) = value {
    ///         area *= n.value();
    ///     }
    /// }
    /// assert_eq!(area, 480_000);
    /// ```
    ///
    /// This corresponds to [`xpc_dictionary_apply`](libxpc_sys::xpc_dictionary_apply).
    #[doc(alias = "xpc_dictionary_apply")]
    #[inline]
    pub fn iter(&self) -> DictionaryIter<'_> {
        let mut entries = Vec::with_capacity(self.len().min(MAX_PREALLOCATED_ENTRIES));
        let ControlFlow::Continue(()) = self.apply(|key, value| {
            entries.push((key, value));
            ControlFlow::<Infallible>::Continue(())
        });
        DictionaryIter {
            entries: entries.into_iter(),
        }
    }

    /// Calls `f` with each key and value, in no particular order, until `f` returns
    /// [`ControlFlow::Break`].
    ///
    /// Unlike [`iter`](Self::iter), it collects nothing, and a break stops libxpc's walk. A panic in
    /// `f` stops the walk too, and then unwinds from here.
    ///
    /// ```
    /// use std::ops::ControlFlow;
    ///
    /// use xpc::message::{Dictionary, ValueRef};
    ///
    /// let sizes = Dictionary::builder()
    ///     .insert(c"small", 10)
    ///     .insert(c"large", 9000)
    ///     .build();
    ///
    /// let large = sizes.try_for_each(|key, value| match value {
    ///     ValueRef::Int64(n) if n.value() > 1000 => ControlFlow::Break(key),
    ///     _ => ControlFlow::Continue(()),
    /// });
    /// assert_eq!(large, ControlFlow::Break(c"large"));
    /// ```
    ///
    /// This corresponds to [`xpc_dictionary_apply`](libxpc_sys::xpc_dictionary_apply).
    #[doc(alias = "xpc_dictionary_apply")]
    #[inline]
    pub fn try_for_each<'a, B, F>(&'a self, mut f: F) -> ControlFlow<B>
    where
        F: FnMut(&'a CStr, ValueRef<'a>) -> ControlFlow<B>,
    {
        self.apply(|key, value| f(key, ValueRef::from(value)))
    }

    /// Calls `f` with each entry from inside `xpc_dictionary_apply`, stopping at a break or a
    /// panic. The panic resumes once libxpc has returned.
    ///
    /// Coverage scores each instantiation separately, so the branches live in [`keep_going`] and
    /// [`resume`], which aren't generic.
    fn apply<'a, B>(
        &'a self,
        mut f: impl FnMut(&'a CStr, &'a Object) -> ControlFlow<B>,
    ) -> ControlFlow<B> {
        let mut stop = None;
        let mut panicked = None;
        let received = self.is_received();
        let applier = |key: &CStr, value: &Object| {
            // SAFETY: The dictionary owns its keys and values, and nothing changes it while `self`
            // is borrowed, so both live as long as `self`
            let (key, value) = unsafe { (&*ptr::from_ref(key), &*ptr::from_ref(value)) };
            cache_unpacked(received, value);
            let result = panic::catch_unwind(AssertUnwindSafe(|| {
                stop = f(key, value).break_value();
                stop.is_none()
            }));
            keep_going(result, &mut panicked)
        };
        // SAFETY: `self` is a live dictionary, and `xpc_dictionary_apply` calls the block on this
        // thread, one entry at a time, and only before it returns
        unsafe {
            with_stack_applier_block(applier, |block| xpc_dictionary_apply(self.as_ptr(), block));
        }
        resume(panicked);
        stop.map_or(ControlFlow::Continue(()), ControlFlow::Break)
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
    ///         reply.insert(c"status", c"done").send();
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
        let copy: Retained<Dictionary> = unsafe { Retained::from_raw(copy) };

        // A copy of a received message unpacks its values afresh
        cache_bytes(ValueRef::from(copy.as_object()));
        copy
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
        ReceivedLock::new(self.stripe())
    }

    /// Returns the index of the lock in `RECEIVED_LOCKS` that the message's address picks.
    #[inline]
    fn stripe(&self) -> usize {
        self.as_ptr() as usize / 16 % RECEIVED_LOCKS.len()
    }
}

/// Locks every received message in `value`, including those nested in dictionaries and arrays.
/// It takes the locks in index order and each one once, so two callers can't deadlock and no
/// caller locks a stripe twice.
pub(crate) fn lock_received(value: ValueRef<'_>) -> Vec<ReceivedLock> {
    let mut stripes = Vec::new();
    received_stripes(value, &mut stripes);
    stripes.sort_unstable();
    stripes.dedup();
    stripes.into_iter().map(ReceivedLock::new).collect()
}

fn received_stripes(value: ValueRef<'_>, stripes: &mut Vec<usize>) {
    match value {
        ValueRef::Dictionary(dict) => {
            if dict.is_received() {
                stripes.push(dict.stripe());
            }
            for (_, value) in dict {
                received_stripes(value, stripes);
            }
        }
        ValueRef::Array(array) => {
            for value in array {
                received_stripes(value, stripes);
            }
        }
        _ => {}
    }
}

/// Caches the bytes of the data in `value` if it came from a received message. A lookup there
/// unpacks a fresh copy of the value each time, so only this thread can reach it yet. Values in
/// other dictionaries were cached when they were created.
#[inline]
fn cache_unpacked(received: bool, value: &Object) {
    if received {
        cache_bytes(ValueRef::from(value));
    }
}

/// Returns whether an applier should continue, and keeps the payload of a panic, which stops it.
fn keep_going(result: thread::Result<bool>, panicked: &mut Option<Box<dyn Any + Send>>) -> bool {
    result.unwrap_or_else(|payload| {
        *panicked = Some(payload);
        false
    })
}

/// Resumes a panic that [`keep_going`] kept.
fn resume(panicked: Option<Box<dyn Any + Send>>) {
    if let Some(payload) = panicked {
        panic::resume_unwind(payload);
    }
}

/// The most entries [`Dictionary::iter`] allocates for up front. A received message reports the
/// count its sender declared, so a larger count only grows the buffer as entries arrive.
const MAX_PREALLOCATED_ENTRIES: usize = 1024;

/// An iterator over a dictionary's keys and values, from [`Dictionary::iter`].
#[derive(Debug, Clone)]
#[must_use = "iterators do nothing unless consumed"]
pub struct DictionaryIter<'a> {
    entries: vec::IntoIter<(&'a CStr, &'a Object)>,
}

impl<'a> Iterator for DictionaryIter<'a> {
    type Item = (&'a CStr, ValueRef<'a>);

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        self.entries
            .next()
            .map(|(key, value)| (key, ValueRef::from(value)))
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.entries.size_hint()
    }
}

impl ExactSizeIterator for DictionaryIter<'_> {}

impl FusedIterator for DictionaryIter<'_> {}

impl<'a> IntoIterator for &'a Dictionary {
    type Item = (&'a CStr, ValueRef<'a>);
    type IntoIter = DictionaryIter<'a>;

    #[inline]
    fn into_iter(self) -> DictionaryIter<'a> {
        self.iter()
    }
}

impl<'a> IntoIterator for &'a Retained<Dictionary> {
    type Item = (&'a CStr, ValueRef<'a>);
    type IntoIter = DictionaryIter<'a>;

    #[inline]
    fn into_iter(self) -> DictionaryIter<'a> {
        self.iter()
    }
}

macro_rules! inserts {
    () => {
        /// Inserts `value` for `key`, replacing any value already there. A `None` value removes the
        /// key.
        ///
        /// [`ToValue`] lists the types `value` can be and the XPC type each becomes. A Rust string
        /// can hold a nul, so a Rust string key or value needs
        /// [`try_insert`](Self::try_insert) instead.
        ///
        /// # Panics
        ///
        /// Panics in debug builds if `value` is a connection.
        #[doc(
            alias = "xpc_dictionary_set_value",
            alias = "xpc_dictionary_set_bool",
            alias = "xpc_dictionary_set_int64",
            alias = "xpc_dictionary_set_uint64",
            alias = "xpc_dictionary_set_double",
            alias = "xpc_dictionary_set_string",
            alias = "xpc_dictionary_set_data"
        )]
        #[inline]
        pub fn insert<K, V>(mut self, key: &K, value: V) -> Self
        where
            K: Key<Error = Infallible> + ?Sized,
            V: ToValue<Error = Infallible>,
        {
            let Ok(Ok(())) = key.with_key(|key| {
                value.write(Slot::Entry {
                    dict: &mut self.dict,
                    key,
                })
            });
            self
        }

        /// Inserts `value` for `key` like [`insert`](Self::insert), or fails if a Rust string key
        /// or value holds a nul. A failure drops the builder, so a message with a bad field is
        /// never sent half-built. A key is checked even when its value is `None`.
        ///
        /// # Errors
        ///
        /// Returns [`InsertError::Key`] or [`InsertError::Value`] for the one that holds a nul.
        ///
        /// # Panics
        ///
        /// Panics in debug builds if `value` is a connection.
        #[inline]
        pub fn try_insert<K, V>(mut self, key: &K, value: V) -> Result<Self, InsertError>
        where
            K: Key + ?Sized,
            V: ToValue,
        {
            key.with_key(|key| {
                value.write(Slot::Entry {
                    dict: &mut self.dict,
                    key,
                })
            })
            .map_err(Into::into)?
            .map_err(Into::into)?;
            Ok(self)
        }

        deprecated_inserts! {
            insert_bool(bool);
            insert_int64(i64);
            insert_uint64(u64);
            insert_double(f64);
            insert_string(&CStr);
            insert_data(&[u8]);
        }

        /// Inserts a date for `key`, `unix_nanos` nanoseconds after the Unix epoch, replacing any
        /// value already there.
        #[deprecated(note = "use `insert(key, Date::from_unix_nanos(unix_nanos))`")]
        #[inline]
        pub fn insert_date(self, key: &CStr, unix_nanos: i64) -> Self {
            self.insert(key, Date::from_unix_nanos(unix_nanos))
        }

        /// Inserts `value` as an XPC UUID for `key`, replacing any value already there.
        #[deprecated(note = "use `insert(key, Uuid::new(bytes))`")]
        #[inline]
        pub fn insert_uuid(self, key: &CStr, value: &[u8; 16]) -> Self {
            self.insert(key, Uuid::new(*value))
        }
    };
}

macro_rules! deprecated_inserts {
    ($($name:ident($value:ty);)*) => {
        $(
            #[doc = concat!("Inserts a `", stringify!($value), "` for `key`, replacing any value already there.")]
            #[deprecated(note = "use `insert`")]
            #[inline]
            pub fn $name(self, key: &CStr, value: $value) -> Self {
                self.insert(key, value)
            }
        )*
    };
}

impl DictionaryBuilder {
    #[cfg(feature = "serde")]
    pub(super) fn contains_key(&self, key: &CStr) -> bool {
        self.dict.contains_key(key)
    }

    inserts!();

    /// Returns the finished dictionary.
    #[must_use]
    #[inline]
    pub fn build(self) -> Retained<Dictionary> {
        self.dict
    }
}

macro_rules! extend {
    ($($builder:ty),*) => {$(
        /// Inserts each key and value like [`insert`](DictionaryBuilder::insert).
        ///
        /// # Panics
        ///
        /// Panics in debug builds if a value is a connection.
        impl<K: AsRef<CStr>, V: ToValue<Error = Infallible>> Extend<(K, V)> for $builder {
            #[inline]
            fn extend<I: IntoIterator<Item = (K, V)>>(&mut self, iter: I) {
                for (key, value) in iter {
                    let Ok(()) = value.write(Slot::Entry { dict: &mut self.dict, key: key.as_ref() });
                }
            }
        }
    )*};
}

extend!(DictionaryBuilder, ReplyBuilder);

/// Builds a dictionary from keys and values. A later value replaces an earlier one for the same
/// key.
///
/// ```
/// use xpc::message::{DictionaryBuilder, Int64};
///
/// let sizes = [(c"width", 800), (c"height", 600)];
/// let message = sizes
///     .into_iter()
///     .map(|(key, n)| (key, Int64::new(n)))
///     .collect::<DictionaryBuilder>()
///     .build();
/// assert_eq!(message.get_as::<i64>(c"height"), Some(600));
/// ```
///
/// # Panics
///
/// Panics in debug builds if a value is a connection.
impl<K: AsRef<CStr>, V: ToValue<Error = Infallible>> FromIterator<(K, V)> for DictionaryBuilder {
    #[inline]
    fn from_iter<I: IntoIterator<Item = (K, V)>>(iter: I) -> Self {
        let mut builder = Dictionary::builder();
        builder.extend(iter);
        builder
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

#[repr(transparent)]
struct UnfairLock(UnsafeCell<u32>);

// SAFETY: `os_unfair_lock` is built for sharing between threads
unsafe impl Sync for UnfairLock {}

/// `os_unfair_lock` must be unlocked by the thread that locked it, so the guard is `!Send`.
pub(crate) struct ReceivedLock {
    lock: &'static UnfairLock,
    _not_send: PhantomData<*const ()>,
}

impl ReceivedLock {
    #[inline]
    fn new(stripe: usize) -> Self {
        let lock = &RECEIVED_LOCKS[stripe];
        // SAFETY: The lock is a live static, and the guard unlocks it on this thread
        unsafe { os_unfair_lock_lock(lock.0.get()) };
        Self {
            lock,
            _not_send: PhantomData,
        }
    }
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
