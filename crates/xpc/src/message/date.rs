use std::time::{Duration, SystemTime, UNIX_EPOCH};

use libxpc_sys::{xpc_date_create, xpc_date_create_from_current, xpc_date_get_value};

use crate::rc::{Retained, xpc_object};

xpc_object! {
    /// An XPC date.
    #[doc(alias = "XPC_TYPE_DATE")]
    pub Date: Date, custom_debug
}

impl std::fmt::Debug for Date {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Date")
            .field("unix_nanos", &self.unix_nanos())
            .finish()
    }
}

impl Date {
    /// Creates a date `nanos` nanoseconds after the Unix epoch, or before it if negative.
    ///
    /// This corresponds to [`xpc_date_create`](libxpc_sys::xpc_date_create).
    #[doc(alias = "xpc_date_create")]
    #[must_use]
    #[inline]
    pub fn from_unix_nanos(nanos: i64) -> Retained<Self> {
        // SAFETY: `xpc_date_create` returns a new date with one retain
        unsafe { Retained::from_raw(xpc_date_create(nanos)) }
    }

    /// Returns the current date.
    ///
    /// This corresponds to
    /// [`xpc_date_create_from_current`](libxpc_sys::xpc_date_create_from_current).
    #[doc(alias = "xpc_date_create_from_current")]
    #[must_use]
    #[inline]
    pub fn now() -> Retained<Self> {
        // SAFETY: `xpc_date_create_from_current` returns a new date with one retain
        unsafe { Retained::from_raw(xpc_date_create_from_current()) }
    }

    /// Converts a [`SystemTime`] to a date, or returns `None` if it is out of range.
    #[must_use]
    #[inline]
    pub fn from_system_time(time: SystemTime) -> Option<Retained<Self>> {
        let nanos = match time.duration_since(UNIX_EPOCH) {
            Ok(after) => i64::try_from(after.as_nanos()).ok()?,
            Err(before) => {
                0_i64.checked_sub_unsigned(u64::try_from(before.duration().as_nanos()).ok()?)?
            }
        };
        Some(Self::from_unix_nanos(nanos))
    }

    /// Returns nanoseconds since the Unix epoch, negative before it.
    ///
    /// This corresponds to [`xpc_date_get_value`](libxpc_sys::xpc_date_get_value).
    #[doc(alias = "xpc_date_get_value")]
    #[must_use]
    #[inline]
    pub fn unix_nanos(&self) -> i64 {
        // SAFETY: `self` is a live date
        unsafe { xpc_date_get_value(self.as_ptr()) }
    }

    /// Converts the date to a [`SystemTime`].
    #[must_use]
    #[inline]
    pub fn to_system_time(&self) -> SystemTime {
        let nanos = self.unix_nanos();
        let offset = Duration::from_nanos(nanos.unsigned_abs());
        if nanos < 0 {
            UNIX_EPOCH - offset
        } else {
            UNIX_EPOCH + offset
        }
    }
}

#[cfg(test)]
mod tests;
