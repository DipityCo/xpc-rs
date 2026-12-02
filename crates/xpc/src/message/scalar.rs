use libxpc_sys::{
    xpc_bool_create, xpc_bool_get_value, xpc_double_create, xpc_double_get_value, xpc_int64_create,
    xpc_int64_get_value, xpc_null_create, xpc_uint64_create, xpc_uint64_get_value,
};

use crate::rc::{Retained, xpc_object};

xpc_object! {
    /// XPC's null value.
    #[doc(alias = "XPC_TYPE_NULL")]
    pub Null: Null, custom_debug
}

impl std::fmt::Debug for Null {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Null")
    }
}

impl Null {
    /// Returns the null value.
    ///
    /// This corresponds to [`xpc_null_create`](libxpc_sys::xpc_null_create).
    #[doc(alias = "xpc_null_create")]
    #[must_use]
    #[inline]
    pub fn new() -> Retained<Self> {
        // SAFETY: `xpc_null_create` returns a null object with one retain
        unsafe { Retained::from_raw(xpc_null_create()) }
    }
}

macro_rules! scalar {
    (
        $(#[$meta:meta])* $name:ident, $value:ty, $xpc:literal,
        $create:ident = $create_c:literal, $get:ident = $get_c:literal
    ) => {
        xpc_object! {
            $(#[$meta])*
            pub $name: $name, custom_debug
        }

        impl std::fmt::Debug for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.debug_tuple(stringify!($name)).field(&self.value()).finish()
            }
        }

        impl $name {
            #[doc = concat!(
                "Creates an XPC ", $xpc, " holding `value`.\n\n",
                "This corresponds to [`", $create_c, "`](libxpc_sys::", $create_c, ")."
            )]
            #[doc(alias = $create_c)]
            #[must_use]
            #[inline]
            pub fn new(value: $value) -> Retained<Self> {
                // SAFETY: The create function returns a new object of this type with one retain
                unsafe { Retained::from_raw($create(value)) }
            }

            #[doc = concat!(
                "Returns the value it holds.\n\n",
                "This corresponds to [`", $get_c, "`](libxpc_sys::", $get_c, ")."
            )]
            #[doc(alias = $get_c)]
            #[must_use]
            #[inline]
            pub fn value(&self) -> $value {
                // SAFETY: `self` is a live object of this type
                unsafe { $get(self.as_ptr()) }
            }
        }
    };
}

scalar!(
    /// An XPC boolean.
    #[doc(alias = "XPC_TYPE_BOOL")]
    Bool,
    bool,
    "bool",
    xpc_bool_create = "xpc_bool_create",
    xpc_bool_get_value = "xpc_bool_get_value"
);
scalar!(
    /// An XPC signed 64-bit integer.
    #[doc(alias = "XPC_TYPE_INT64")]
    Int64,
    i64,
    "int64",
    xpc_int64_create = "xpc_int64_create",
    xpc_int64_get_value = "xpc_int64_get_value"
);
scalar!(
    /// An XPC unsigned 64-bit integer.
    #[doc(alias = "XPC_TYPE_UINT64")]
    Uint64,
    u64,
    "uint64",
    xpc_uint64_create = "xpc_uint64_create",
    xpc_uint64_get_value = "xpc_uint64_get_value"
);
scalar!(
    /// An XPC double.
    #[doc(alias = "XPC_TYPE_DOUBLE")]
    Double,
    f64,
    "double",
    xpc_double_create = "xpc_double_create",
    xpc_double_get_value = "xpc_double_get_value"
);

#[cfg(test)]
mod tests;
