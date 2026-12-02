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

    assert_eq!(dict.get_bool(c"bool"), Some(true));
    assert_eq!(dict.get_int64(c"int64"), Some(-3));
    assert_eq!(dict.get_uint64(c"uint64"), Some(u64::MAX));
    assert_eq!(dict.get_double(c"double"), Some(2.5));
    assert_eq!(dict.get_date(c"date"), Some(-5));
    assert_eq!(dict.get_string(c"string"), Some(c"s"));
    assert_eq!(dict.get_data(c"data"), Some(&b"d"[..]));
    assert_eq!(dict.get_data(c"empty"), Some(&b""[..]));
    assert_eq!(dict.get_uuid(c"uuid"), Some(&[9; 16]));

    assert_eq!(dict.get_bool(c"missing"), None);
    assert_eq!(dict.get_int64(c"string"), None);
    assert_eq!(dict.get_uint64(c"missing"), None);
    assert_eq!(dict.get_double(c"int64"), None);
    assert_eq!(dict.get_date(c"missing"), None);
    assert_eq!(dict.get_string(c"data"), None);
    assert_eq!(dict.get_data(c"missing"), None);
    assert_eq!(dict.get_uuid(c"string"), None);
}

#[test]
fn stored_defaults_differ_from_missing_values() {
    let dict = Dictionary::builder()
        .insert_bool(c"bool", false)
        .insert_int64(c"int64", 0)
        .insert_date(c"date", 0)
        .insert_double(c"nan", f64::NAN)
        .build();
    assert_eq!(dict.get_bool(c"bool"), Some(false));
    assert!(dict.get_double(c"nan").is_some_and(f64::is_nan));
    assert_eq!(dict.get_int64(c"int64"), Some(0));
    assert_eq!(dict.get_date(c"date"), Some(0));
}

#[test]
fn nested_values_and_file_descriptors() {
    use std::{fs::File, os::fd::AsFd};

    use crate::message::{Array, Fd};

    let file = File::open("/dev/null").unwrap();
    let inner = Dictionary::builder().insert_int64(c"n", 1).build();
    let list = Array::builder().push_int64(2).build();
    let dict = Dictionary::builder()
        .insert(c"inner", &inner)
        .insert(c"list", &list)
        .insert(c"fd", Fd::new(file.as_fd()).unwrap())
        .build();

    let inner = dict.get_dictionary(c"inner").unwrap();
    assert_eq!(inner.get_int64(c"n"), Some(1));
    assert_eq!(dict.get_array(c"list").unwrap().get_int64(0), Some(2));
    assert!(dict.get_fd(c"fd").unwrap().dup().is_ok());

    assert!(dict.get_dictionary(c"list").is_none());
    assert!(dict.get_array(c"missing").is_none());
    assert!(dict.get_fd(c"inner").is_none());
    assert!(dict.get_dictionary(c"missing").is_none());
    assert!(dict.get_array(c"inner").is_none());
    assert!(dict.get_fd(c"missing").is_none());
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
    assert_eq!(copy.get_int64(c"n"), Some(1));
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
