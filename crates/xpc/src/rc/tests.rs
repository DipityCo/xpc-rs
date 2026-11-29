use libxpc_sys::xpc_data_create;

use crate::{
    message::{Data, Dictionary},
    object::Object,
    rc::Retained,
};

#[test]
#[should_panic(expected = "is not a")]
fn cast_unchecked_checks_type() {
    let obj: Retained<Object> = unsafe { Retained::cast_unchecked(Data::new(b"hello")) };
    let _: Retained<Dictionary> = unsafe { Retained::cast_unchecked(obj) };
}

#[test]
#[should_panic(expected = "null XPC object")]
fn from_raw_rejects_null() {
    let _: Retained<Dictionary> = unsafe { Retained::from_raw(std::ptr::null_mut()) };
}

#[test]
#[should_panic(expected = "is not a")]
fn from_raw_checks_type() {
    let ptr = unsafe { xpc_data_create(c"hello".as_ptr().cast(), 5) };
    let _: Retained<Dictionary> = unsafe { Retained::from_raw(ptr) };
}
