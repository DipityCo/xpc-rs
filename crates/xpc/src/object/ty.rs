use libxpc_sys::{
    _xpc_type_array, _xpc_type_bool, _xpc_type_connection, _xpc_type_data, _xpc_type_date,
    _xpc_type_dictionary, _xpc_type_double, _xpc_type_endpoint, _xpc_type_error, _xpc_type_fd,
    _xpc_type_int64, _xpc_type_null, _xpc_type_string, _xpc_type_uint64, _xpc_type_uuid,
    xpc_get_type, xpc_type_t,
};

use super::Object;

/// Lists the XPC types this crate wraps or checks for.
pub enum Ty {
    Array,
    Bool,
    Connection,
    Data,
    Date,
    Dictionary,
    Double,
    Endpoint,
    Error,
    Fd,
    Int64,
    Null,
    String,
    Uint64,
    Uuid,
}

impl Ty {
    #[inline]
    pub(crate) fn value(&self) -> xpc_type_t {
        match self {
            Self::Array => &raw const _xpc_type_array,
            Self::Bool => &raw const _xpc_type_bool,
            Self::Connection => &raw const _xpc_type_connection,
            Self::Data => &raw const _xpc_type_data,
            Self::Date => &raw const _xpc_type_date,
            Self::Dictionary => &raw const _xpc_type_dictionary,
            Self::Double => &raw const _xpc_type_double,
            Self::Endpoint => &raw const _xpc_type_endpoint,
            Self::Error => &raw const _xpc_type_error,
            Self::Fd => &raw const _xpc_type_fd,
            Self::Int64 => &raw const _xpc_type_int64,
            Self::Null => &raw const _xpc_type_null,
            Self::String => &raw const _xpc_type_string,
            Self::Uint64 => &raw const _xpc_type_uint64,
            Self::Uuid => &raw const _xpc_type_uuid,
        }
    }
}

impl Object {
    #[inline]
    pub(crate) fn xpc_type(&self) -> xpc_type_t {
        // SAFETY: `self` is a live XPC object
        unsafe { xpc_get_type(self.as_ptr()) }
    }

    #[inline]
    pub(crate) fn is_ty(&self, ty: &Ty) -> bool {
        self.xpc_type() == ty.value()
    }
}
