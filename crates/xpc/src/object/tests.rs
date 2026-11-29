use libxpc_sys::xpc_int64_create;

use super::Object;
use crate::{
    message::{Data, Dictionary},
    rc::Retained,
};

fn int64() -> Retained<Object> {
    unsafe { Retained::from_raw(xpc_int64_create(7)) }
}

#[test]
fn downcast_ref_checks_the_type() {
    let data = Data::new(b"hello");
    let obj = data.as_object();
    assert_eq!(
        obj.downcast_ref::<Data>().map(Data::as_slice),
        Some(&b"hello"[..])
    );
    assert!(obj.downcast_ref::<Dictionary>().is_none());
    assert!(obj.downcast_ref::<Object>().is_some());
    assert!(obj.is::<Data>() && obj.is::<Object>() && !obj.is::<Dictionary>());
}

#[test]
fn downcast_hands_back_a_mismatch() {
    let obj = int64();
    let obj = obj.downcast::<Data>().unwrap_err();
    assert_eq!(obj.type_name(), c"int64");

    let data: Retained<Object> = Data::new(b"hi").into();
    assert_eq!(data.downcast::<Data>().unwrap().as_slice(), b"hi");
}

#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "null XPC object")]
fn from_ptr_rejects_null() {
    let _ = unsafe { Object::from_ptr(std::ptr::null_mut()) };
}

#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "is not a")]
fn cast_unchecked_checks_type() {
    let data = Data::new(b"hello");
    let _: &Dictionary = unsafe { data.as_object().cast_unchecked() };
}
