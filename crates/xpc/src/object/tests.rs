use libxpc_sys::xpc_int64_create;

use super::Object;
use crate::{
    message::{Data, Dictionary, Int64},
    rc::Retained,
    sys,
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

#[test]
fn as_ptr_reaches_the_raw_bindings() {
    let dict = Dictionary::builder().insert_int64(c"n", 1).build();
    assert_eq!(unsafe { sys::xpc_dictionary_get_count(dict.as_ptr()) }, 1);
}

#[test]
fn a_retain_round_trips_through_a_raw_pointer() {
    let dict = Dictionary::builder().insert_int64(c"n", 1).build();
    let ptr = dict.as_ptr();
    let raw = Retained::into_raw(dict);
    assert_eq!(raw, ptr);

    let dict: Retained<Dictionary> = unsafe { Retained::from_raw(raw) };
    assert_eq!(dict.get_int64(c"n"), Some(1));
}

#[test]
fn a_raw_pointer_from_the_bindings_can_be_borrowed_or_owned() {
    let ptr = unsafe { sys::xpc_int64_create(7) };
    let borrowed = unsafe { Object::from_ptr(ptr) };
    assert_eq!(borrowed.downcast_ref::<Int64>().map(Int64::value), Some(7));

    let owned = unsafe { Retained::<Object>::from_raw(ptr) };
    assert_eq!(owned.downcast::<Int64>().unwrap().value(), 7);
}
