use super::{
    Array, Bool, Data, Date, Dictionary, Double, Fd, Int64, Message, MessageRef, Null, String,
    Uint64, Uuid,
};
use crate::{low_level::endpoint, object::Object, rc::Retained};

#[test]
fn unwrapped_types_become_other() {
    let endpoint = endpoint();
    let message = MessageRef::from(&*endpoint);
    assert!(matches!(message, MessageRef::Other(_)));
    assert_eq!(message.as_object().type_name(), c"endpoint");
    assert!(matches!(Message::from(endpoint), Message::Other(_)));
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
    assert_eq!(
        format!("{:?}", Message::from(endpoint())),
        "Other(\"endpoint\")"
    );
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
        endpoint(),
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
fn objects_without_a_value_debug_as_their_address() {
    use std::borrow::Borrow;

    let data = Data::new(b"d");
    assert!(format!("{:?}", Array::builder().build()).starts_with("Array(0x"));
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
        MessageRef::from(&*endpoint()).to_message(),
        Message::Other(_)
    ));
}

#[test]
fn builders_take_every_kind_of_value() {
    let data = Data::new(b"hi");
    let endpoint = endpoint();
    let message = Message::from(Data::new(b"m"));
    let array = Array::builder()
        .push(&data)
        .push(&*data)
        .push(data.clone())
        .push(&endpoint)
        .push(MessageRef::from(&message))
        .push(message.clone())
        .build();
    assert_eq!(array.len(), 6);
    let dict = Dictionary::builder()
        .insert(c"other", MessageRef::from(&*endpoint))
        .insert(c"message", message)
        .build();
    assert!(matches!(dict.get(c"other"), Some(MessageRef::Other(_))));
    assert!(matches!(dict.get(c"message"), Some(MessageRef::Data(d)) if d.as_slice() == b"m"));
}
