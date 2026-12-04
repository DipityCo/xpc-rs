use super::{Dictionary, DictionaryBuilder, non_null_or_abort};
use crate::{
    low_level::endpoint,
    message::{Data, Int64, MessageRef, String},
    tests::{SIGABRT, in_child, signal_from_child},
};

#[test]
fn lookups() {
    let dict = Dictionary::builder()
        .insert(c"data", Data::new(b"hi"))
        .insert(c"name", String::new(c"xpc"))
        .insert(c"int", Int64::new(7))
        .insert(c"endpoint", endpoint())
        .build();

    assert_eq!(dict.len(), 4);
    assert!(!dict.is_empty());
    assert!(dict.contains_key(c"data"));
    assert!(!dict.contains_key(c"missing"));
    assert!(dict.get(c"missing").is_none());
    assert!(matches!(dict.get(c"data"), Some(MessageRef::Data(d)) if d.as_slice() == b"hi"));
    assert!(matches!(dict.get(c"name"), Some(MessageRef::String(s)) if s.to_str() == Ok("xpc")));
    assert!(matches!(dict.get(c"int"), Some(MessageRef::Int64(i)) if i.value() == 7));
    assert!(
        matches!(dict.get(c"endpoint"), Some(MessageRef::Other(o)) if o.type_name() == c"endpoint")
    );
    assert!(Dictionary::builder().build().is_empty());
    assert!(dict.create_reply().is_none());
}

#[test]
fn typed_inserts_and_getters() {
    let dict = Dictionary::builder()
        .insert_bool(c"bool", true)
        .insert_int64(c"int64", -3)
        .insert_uint64(c"uint64", u64::MAX)
        .insert_double(c"double", 2.5)
        .insert_date(c"date", -5)
        .insert_string(c"string", c"s")
        .insert_data(c"data", b"d")
        .insert_data(c"empty", b"")
        .insert_uuid(c"uuid", &[9; 16])
        .build();

    assert!(dict.get_bool(c"bool"));
    assert_eq!(dict.get_int64(c"int64"), -3);
    assert_eq!(dict.get_uint64(c"uint64"), u64::MAX);
    assert_eq!(dict.get_double(c"double").to_bits(), 2.5_f64.to_bits());
    assert_eq!(dict.get_date(c"date"), -5);
    assert_eq!(dict.get_string(c"string"), Some(c"s"));
    assert_eq!(dict.get_data(c"data"), b"d");
    assert_eq!(dict.get_data(c"empty"), b"");
    assert_eq!(dict.get_uuid(c"uuid"), Some(&[9; 16]));

    assert!(!dict.get_bool(c"missing"));
    assert_eq!(dict.get_int64(c"string"), 0);
    assert_eq!(dict.get_uint64(c"missing"), 0);
    assert!(dict.get_double(c"int64").is_nan());
    assert_eq!(dict.get_date(c"missing"), 0);
    assert_eq!(dict.get_string(c"data"), None);
    assert_eq!(dict.get_data(c"missing"), b"");
    assert_eq!(dict.get_uuid(c"string"), None);
}

#[test]
fn a_null_copy_aborts() {
    if !in_child() {
        let signal = signal_from_child("message::dictionary::tests::a_null_copy_aborts");
        assert_eq!(signal, Some(SIGABRT));
        return;
    }
    non_null_or_abort(std::ptr::null_mut());
}

#[test]
fn the_default_builder_is_empty() {
    assert!(DictionaryBuilder::default().build().is_empty());
}

#[test]
fn copies_are_independent() {
    let dict = Dictionary::builder().insert_int64(c"n", 1).build();
    let copy = dict.copy();
    assert_ne!(copy.as_ptr(), dict.as_ptr());
    assert_eq!(copy.get_int64(c"n"), 1);
}

#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "a reply knows its connection")]
fn only_a_reply_can_be_sent_as_one() {
    let not_a_reply = super::ReplyBuilder {
        dict: Dictionary::builder().build(),
    };
    not_a_reply.send();
}

#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "only a received message takes a stripe lock")]
fn unreceived_messages_take_no_lock() {
    let _lock = Dictionary::builder().build().lock();
}
