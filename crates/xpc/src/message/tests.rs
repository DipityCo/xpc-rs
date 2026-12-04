use libxpc_sys::_xpc_error_connection_invalid;

use super::{
    Array, Bool, Data, Date, Dictionary, Double, Endpoint, Fd, Int64, Message, MessageRef, Null,
    String, Uint64, Uuid,
};
use crate::{connection::Listener, object::Object, rc::Retained};

/// Returns an object of a type this crate doesn't wrap. libxpc's error objects are one.
pub(crate) fn unwrapped() -> Retained<Object> {
    // SAFETY: `_xpc_error_connection_invalid` is a libxpc global that lives for the whole process
    Retained::retain(unsafe {
        Object::from_ptr((&raw const _xpc_error_connection_invalid).cast_mut().cast())
    })
}

/// Returns the endpoint of an anonymous listener that has already stopped.
pub(crate) fn endpoint() -> Retained<Endpoint> {
    Listener::anonymous(|_| {}).endpoint()
}

#[test]
fn unwrapped_types_become_other() {
    let unwrapped = unwrapped();
    let message = MessageRef::from(&*unwrapped);
    assert!(matches!(message, MessageRef::Other(_)));
    assert_eq!(message.as_object().type_name(), c"error");
    assert!(matches!(Message::from(unwrapped), Message::Other(_)));
}

#[test]
fn endpoints_get_their_own_variant() {
    let endpoint: Retained<Object> = endpoint().into();
    assert!(matches!(
        MessageRef::from(&*endpoint),
        MessageRef::Endpoint(_)
    ));
    assert_eq!(endpoint.type_name(), c"endpoint");
    assert!(matches!(Message::from(endpoint), Message::Endpoint(_)));
}

#[test]
fn debug_shows_values() {
    assert_eq!(format!("{:?}", Int64::new(-3)), "Int64(-3)");
    assert_eq!(
        format!("{:?}", MessageRef::from(&*Bool::new(true))),
        "Bool(true)"
    );
    assert_eq!(
        format!("{:?}", Some(Message::from(Double::new(2.5)))),
        "Some(Double(2.5))"
    );
    assert_eq!(format!("{:?}", Null::new()), "Null");
    assert_eq!(
        format!("{:?}", Date::from_unix_nanos(-5)),
        "Date { unix_nanos: -5 }"
    );
    let uuid = Uuid::new([
        0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef, 0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd,
        0xef,
    ]);
    assert_eq!(
        format!("{uuid:?}"),
        "Uuid(01234567-89ab-cdef-0123-456789abcdef)"
    );
    assert_eq!(format!("{:?}", Message::from(endpoint())), "<endpoint>");
}

#[test]
fn wrapped_types_get_their_variant() {
    let data: Retained<Object> = Data::new(b"hi").into();
    assert!(matches!(MessageRef::from(&*data), MessageRef::Data(d) if d.as_slice() == b"hi"));
    assert!(matches!(Message::from(data), Message::Data(_)));

    let int: Retained<Object> = Int64::new(-7).into();
    assert!(matches!(MessageRef::from(&*int), MessageRef::Int64(i) if i.value() == -7));
}

#[test]
fn every_variant_converts() {
    use std::os::fd::AsFd;

    let file = std::fs::File::open("/dev/null").unwrap();
    let values: Vec<Retained<Object>> = vec![
        Array::builder().build().into(),
        Bool::new(true).into(),
        Data::new(b"d").into(),
        Date::from_unix_nanos(1).into(),
        Dictionary::builder().build().into(),
        Double::new(1.0).into(),
        Fd::new(file.as_fd()).unwrap().into(),
        Int64::new(1).into(),
        Null::new().into(),
        String::new(c"s").into(),
        Uint64::new(1).into(),
        Uuid::new([0; 16]).into(),
        endpoint().into(),
        unwrapped(),
    ];
    for value in values {
        let message = Message::from(value.clone());
        let borrowed = MessageRef::from(&message);
        assert_eq!(message.as_object().as_ptr(), value.as_ptr());
        assert_eq!(borrowed.as_object().as_ptr(), value.as_ptr());
        assert_eq!(
            MessageRef::from(&*value).as_object().as_ptr(),
            value.as_ptr()
        );
        assert_ne!(format!("{message:?}"), "");
        assert_eq!(borrowed.to_message().into_object().as_ptr(), value.as_ptr());
        assert_eq!(Retained::<Object>::from(message).as_ptr(), value.as_ptr());
    }
}

#[test]
fn objects_without_a_value_debug_as_their_description() {
    use std::borrow::Borrow;

    let data = Data::new(b"d");
    let dict = Dictionary::builder().insert_int64(c"key", 1).build();
    let debug = format!("{dict:?}");
    assert!(debug.starts_with("<dictionary: 0x"), "{debug}");
    assert!(debug.contains(r#""key" => <int64: "#), "{debug}");
    let debug = format!("{:?}", Array::builder().push_int64(1).build());
    assert!(debug.starts_with("<array: 0x"), "{debug}");
    assert!(debug.contains("0: <int64: "), "{debug}");
    let borrowed: &Data = data.borrow();
    assert_eq!(borrowed.as_slice(), b"d");
}

#[test]
fn conversions_round_trip() {
    let message = Message::from(Data::new(b"hi"));
    let borrowed = MessageRef::from(&message);
    assert_eq!(borrowed.as_object().type_name(), c"data");
    assert!(matches!(borrowed.to_message(), Message::Data(d) if d.as_slice() == b"hi"));
    assert_eq!(message.as_object().type_name(), c"data");
    assert!(
        Retained::<Object>::from(message.clone())
            .downcast::<Data>()
            .is_ok()
    );
    assert!(matches!(
        MessageRef::from(&*unwrapped()).to_message(),
        Message::Other(_)
    ));
}

#[test]
fn builders_take_every_kind_of_value() {
    let data = Data::new(b"hi");
    let unwrapped = unwrapped();
    let message = Message::from(Data::new(b"m"));
    let array = Array::builder()
        .push(&data)
        .push(&*data)
        .push(data.clone())
        .push(&unwrapped)
        .push(MessageRef::from(&message))
        .push(message.clone())
        .build();
    assert_eq!(array.len(), 6);
    let dict = Dictionary::builder()
        .insert(c"other", MessageRef::from(&*unwrapped))
        .insert(c"message", message)
        .build();
    assert!(matches!(dict.get(c"other"), Some(MessageRef::Other(_))));
    assert!(matches!(dict.get(c"message"), Some(MessageRef::Data(d)) if d.as_slice() == b"m"));
}

#[test]
fn values_compare_by_content() {
    let dict = |n| Dictionary::builder().insert_int64(c"n", n).build();
    assert_eq!(dict(1), dict(1));
    assert_ne!(dict(1), dict(2));
    assert_eq!(*dict(1), *dict(1));
    assert_eq!(Message::from(dict(1)), Message::from(dict(1)));
    assert_eq!(MessageRef::from(&*dict(1)), MessageRef::from(&*dict(1)));
    assert_ne!(Message::from(Int64::new(1)), Message::from(Uint64::new(1)));

    let nan = Double::new(f64::NAN);
    assert_ne!(nan, nan);
    let holds_nan = Array::builder().push(&nan).build();
    assert_ne!(holds_nan, holds_nan);
    assert_eq!(Double::new(0.0), Double::new(-0.0));
    let first = endpoint();
    assert_eq!(first, first.clone());
    assert_ne!(first, endpoint());
}

#[test]
fn equal_values_hash_the_same() {
    use std::{
        collections::HashSet,
        hash::{BuildHasher, RandomState},
        os::fd::AsFd,
    };

    fn check<T>(a: Retained<T>, b: Retained<T>, other: Retained<T>)
    where
        T: crate::rc::XpcObject + Eq + std::hash::Hash + std::fmt::Debug,
    {
        let state = RandomState::new();
        assert_eq!(a, b);
        assert_eq!(state.hash_one(&a), state.hash_one(&b));
        assert_eq!(state.hash_one(&*a), state.hash_one(&a));
        assert_ne!(a, other);
        let set: HashSet<_> = [a, b, other].into();
        assert_eq!(set.len(), 2);
    }

    check(Bool::new(true), Bool::new(true), Bool::new(false));
    check(Data::new(b"a"), Data::new(b"a"), Data::new(b"b"));
    check(
        Date::from_unix_nanos(1),
        Date::from_unix_nanos(1),
        Date::from_unix_nanos(2),
    );
    check(Int64::new(1), Int64::new(1), Int64::new(2));
    check(String::new(c"a"), String::new(c"a"), String::new(c"b"));
    check(Uint64::new(1), Uint64::new(1), Uint64::new(2));
    check(Uuid::new([1; 16]), Uuid::new([1; 16]), Uuid::new([2; 16]));
    let listener = Listener::anonymous(|_| {});
    check(listener.endpoint(), listener.endpoint(), endpoint());
    assert_eq!(Null::new(), Null::new());
    let state = RandomState::new();
    assert_eq!(state.hash_one(Null::new()), state.hash_one(Null::new()));

    let file = std::fs::File::open("/dev/null").unwrap();
    let fd = Fd::new(file.as_fd()).unwrap();
    assert_eq!(fd, fd.clone());
    assert_eq!(state.hash_one(&fd), state.hash_one(fd.clone()));
    assert_ne!(fd, Fd::new(file.as_fd()).unwrap());
}
