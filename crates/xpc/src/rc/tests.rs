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

#[test]
fn retain_and_clone_share_the_object_and_keep_it_alive() {
    let original = Data::new(b"hello");
    let retained = Retained::retain(&*original);
    let cloned = retained.clone();
    assert_eq!(retained.as_ptr(), original.as_ptr());
    assert_eq!(cloned.as_ptr(), original.as_ptr());

    drop(original);
    drop(retained);
    assert_eq!(cloned.as_slice(), b"hello");
}
