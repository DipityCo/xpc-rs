use libxpc_sys::xpc_data_create;

use super::{Data, cache_bytes};
use crate::{
    message::{Array, Dictionary, ValueRef},
    rc::Retained,
};

/// Data straight from libxpc, without the pointer cache that `Data::new` fills.
fn uncached(bytes: &[u8]) -> Retained<Data> {
    unsafe { Retained::from_raw(xpc_data_create(bytes.as_ptr().cast(), bytes.len())) }
}

#[test]
fn bytes_round_trip() {
    assert_eq!(Data::new(b"hello").as_slice(), b"hello");
    assert_eq!(Data::new(b"").as_slice(), b"");
    assert_eq!(uncached(b"hello").as_slice(), b"hello");
}

#[test]
fn caching_walks_nested_values() {
    let tree = Dictionary::builder()
        .insert(c"n", 1)
        .insert(c"data", uncached(b"top"))
        .insert(
            c"list",
            Array::builder().push(uncached(b"nested")).push(2).build(),
        )
        .build();
    cache_bytes(ValueRef::from(&*tree));
    assert_eq!(tree.get_as::<&[u8]>(c"data"), Some(&b"top"[..]));
}
