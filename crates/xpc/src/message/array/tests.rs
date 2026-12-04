use super::{Array, ArrayBuilder};
use crate::message::{Data, Dictionary, MessageRef, String};

#[test]
fn push_and_get() {
    let inner = Dictionary::builder().insert(c"k", Data::new(b"v")).build();
    let array = Array::builder()
        .push(Data::new(b"first"))
        .push(String::new(c"second"))
        .push(&inner)
        .build();

    assert_eq!(array.len(), 3);
    assert!(matches!(array.get(0), Some(MessageRef::Data(d)) if d.as_slice() == b"first"));
    assert!(matches!(array.get(1), Some(MessageRef::String(s)) if s.to_str() == Ok("second")));
    assert!(matches!(array.get(2), Some(MessageRef::Dictionary(d)) if d.contains_key(c"k")));
    assert!(array.get(3).is_none());
    assert!(array.get(usize::MAX).is_none());
    assert!(Array::builder().build().is_empty());
}

#[test]
fn typed_pushes_and_getters() {
    let array = Array::builder()
        .push_bool(true)
        .push_int64(-3)
        .push_uint64(u64::MAX)
        .push_double(2.5)
        .push_date(-5)
        .push_string(c"s")
        .push_data(b"d")
        .push_uuid(&[9; 16])
        .build();

    assert_eq!(array.len(), 8);
    assert!(array.get_bool(0));
    assert_eq!(array.get_int64(1), -3);
    assert_eq!(array.get_uint64(2), u64::MAX);
    assert_eq!(array.get_double(3).to_bits(), 2.5_f64.to_bits());
    assert_eq!(array.get_date(4), -5);
    assert_eq!(array.get_string(5), Some(c"s"));
    assert_eq!(array.get_data(6), b"d");
    assert_eq!(array.get_uuid(7), Some(&[9; 16]));

    assert!(!array.get_bool(1));
    assert_eq!(array.get_int64(5), 0);
    assert!(array.get_double(8).is_nan());
    assert_eq!(array.get_string(usize::MAX), None);
    assert_eq!(array.get_date(8), 0);
    assert_eq!(array.get_data(8), b"");
    assert!(ArrayBuilder::default().build().is_empty());
    assert_eq!(array.get_data(0), b"");
    assert_eq!(array.get_uuid(8), None);
}

#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "a connection can't travel in a message")]
fn connections_are_not_values() {
    let conn = crate::low_level::anonymous_listener().activate(|_, _| {});
    let _ = Array::builder().push(conn.as_object());
}
