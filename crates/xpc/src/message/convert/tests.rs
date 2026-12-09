use std::ffi::{CStr, CString};

use super::{GetError, InsertError, STACK_TEXT};
use crate::{
    message::{
        Array, ArrayBuilder, Bool, Date, Dictionary, DictionaryBuilder, Int64, Null, String,
        Uint64, Uuid, ValueRef, tests::with_inner_nul,
    },
    object::Object,
    rc::Retained,
};

fn every_infallible_value(dict: DictionaryBuilder) -> DictionaryBuilder {
    let owned = CString::new("owned").unwrap();
    let bytes = vec![1, 2];
    dict.insert(c"bool", true)
        .insert(c"i8", -8_i8)
        .insert(c"i16", -16_i16)
        .insert(c"i32", -32_i32)
        .insert(c"i64", i64::MIN)
        .insert(c"u8", 8_u8)
        .insert(c"u16", 16_u16)
        .insert(c"u32", 32_u32)
        .insert(c"u64", u64::MAX)
        .insert(c"f32", 0.5_f32)
        .insert(c"f64", 2.5)
        .insert(c"c_str", c"text")
        .insert(c"c_string", owned.clone())
        .insert(c"c_string_ref", &owned)
        .insert(c"slice", &bytes[..])
        .insert(c"vec", bytes.clone())
        .insert(c"vec_ref", &bytes)
        .insert(c"array", [3_u8, 4])
        .insert(c"array_ref", b"ab")
        .insert(c"object", Int64::new(7))
        .insert(c"object_ref", &*Int64::new(8))
        .insert(c"some", Some(9_u64))
}

#[test]
fn each_rust_type_becomes_its_xpc_type_in_a_dictionary() {
    let text = std::string::String::from("text");
    let dict = every_infallible_value(Dictionary::builder())
        .try_insert(c"str", "text")
        .and_then(|d| d.try_insert(c"string_ref", &text))
        .and_then(|d| d.try_insert(c"string", text.clone()))
        .unwrap()
        .build();

    assert_eq!(dict.get_as::<bool>(c"bool"), Some(true));
    for (key, n) in [
        (c"i8", -8),
        (c"i16", -16),
        (c"i32", -32),
        (c"i64", i64::MIN),
    ] {
        assert_eq!(dict.get_as::<i64>(key), Some(n), "{key:?}");
    }
    for (key, n) in [(c"u8", 8), (c"u16", 16), (c"u32", 32), (c"u64", u64::MAX)] {
        assert_eq!(dict.get_as::<u64>(key), Some(n), "{key:?}");
    }
    assert_eq!(dict.get_as::<f64>(c"f32"), Some(0.5));
    assert_eq!(dict.get_as::<f64>(c"f64"), Some(2.5));
    for key in [c"c_str", c"str", c"string", c"string_ref"] {
        assert_eq!(dict.get_as::<&CStr>(key), Some(c"text"), "{key:?}");
    }
    for key in [c"c_string", c"c_string_ref"] {
        assert_eq!(dict.get_as::<&CStr>(key), Some(c"owned"), "{key:?}");
    }
    for key in [c"slice", c"vec", c"vec_ref"] {
        assert_eq!(dict.get_as::<&[u8]>(key), Some(&[1, 2][..]), "{key:?}");
    }
    assert_eq!(dict.get_as::<&[u8]>(c"array"), Some(&[3, 4][..]));
    assert_eq!(dict.get_as::<&[u8]>(c"array_ref"), Some(&b"ab"[..]));
    assert_eq!(dict.get_as::<i64>(c"object"), Some(7));
    assert_eq!(dict.get_as::<i64>(c"object_ref"), Some(8));
    assert_eq!(dict.get_as::<u64>(c"some"), Some(9));
}

#[test]
fn each_rust_type_becomes_its_xpc_type_in_an_array() {
    let owned = CString::new("owned").unwrap();
    let bytes = vec![1, 2];
    let text = std::string::String::from("text");
    let array = Array::builder()
        .push(true)
        .push(-8_i8)
        .push(-16_i16)
        .push(-32_i32)
        .push(i64::MIN)
        .push(8_u8)
        .push(16_u16)
        .push(32_u32)
        .push(u64::MAX)
        .push(0.5_f32)
        .push(2.5)
        .push(c"text")
        .push(owned.clone())
        .push(&owned)
        .push(&bytes[..])
        .push(bytes.clone())
        .push(&bytes)
        .push([3_u8, 4])
        .push(b"ab")
        .push(Int64::new(7))
        .push(Some(9_u64))
        .try_push("text")
        .and_then(|a| a.try_push(&text))
        .and_then(|a| a.try_push(text.clone()))
        .unwrap()
        .build();

    assert_eq!(array.get_as::<bool>(0), Some(true));
    for (index, n) in [(1, -8), (2, -16), (3, -32), (4, i64::MIN)] {
        assert_eq!(array.get_as::<i64>(index), Some(n), "{index}");
    }
    for (index, n) in [(5, 8), (6, 16), (7, 32), (8, u64::MAX)] {
        assert_eq!(array.get_as::<u64>(index), Some(n), "{index}");
    }
    assert_eq!(array.get_as::<f64>(9), Some(0.5));
    assert_eq!(array.get_as::<f64>(10), Some(2.5));
    assert_eq!(array.get_as::<&CStr>(11), Some(c"text"));
    assert_eq!(array.get_as::<&CStr>(12), Some(c"owned"));
    assert_eq!(array.get_as::<&CStr>(13), Some(c"owned"));
    for index in 14..=16 {
        assert_eq!(array.get_as::<&[u8]>(index), Some(&[1, 2][..]), "{index}");
    }
    assert_eq!(array.get_as::<&[u8]>(17), Some(&[3, 4][..]));
    assert_eq!(array.get_as::<&[u8]>(18), Some(&b"ab"[..]));
    assert_eq!(array.get_as::<i64>(19), Some(7));
    assert_eq!(array.get_as::<u64>(20), Some(9));
    for index in 21..=23 {
        assert_eq!(array.get_as::<&CStr>(index), Some(c"text"), "{index}");
    }
    assert_eq!(array.len(), 24);
}

#[test]
fn pointer_sized_integers_keep_their_signedness() {
    let dict = Dictionary::builder()
        .insert(c"isize", isize::MIN)
        .insert(c"usize", usize::MAX)
        .build();
    assert_eq!(dict.get_as::<i64>(c"isize"), Some(i64::MIN));
    assert_eq!(dict.get_as::<u64>(c"usize"), Some(u64::MAX));

    let array = Array::builder().push(-1_isize).push(1_usize).build();
    assert_eq!(array.get_as::<i64>(0), Some(-1));
    assert_eq!(array.get_as::<u64>(1), Some(1));
}

#[test]
fn none_removes_a_key_and_appends_null() {
    let dict = Dictionary::builder()
        .insert(c"kept", 1)
        .insert(c"removed", 2)
        .insert(c"removed", None::<i64>)
        .insert(c"absent", None::<bool>)
        .try_insert(c"text", None::<&str>)
        .unwrap()
        .build();
    assert_eq!(dict.get_as::<i64>(c"kept"), Some(1));
    assert!(!dict.contains_key(c"removed"));
    assert_eq!(dict.len(), 1);

    let array = Array::builder()
        .push(None::<i64>)
        .try_push(None::<&str>)
        .unwrap()
        .push(Some(1))
        .build();
    assert!(matches!(array.get(0), Some(ValueRef::Null(_))));
    assert!(matches!(array.get(1), Some(ValueRef::Null(_))));
    assert_eq!(array.get_as::<i64>(2), Some(1));
}

#[test]
fn rust_string_keys_work_like_c_string_keys() {
    let key = std::string::String::from("name");
    let owned = CString::new("owned").unwrap();
    let dict = Dictionary::builder()
        .insert(&owned, 1)
        .try_insert("text", 2)
        .and_then(|d| d.try_insert(&key, 3))
        .and_then(|d| d.try_insert(c"c_str", 4))
        .unwrap()
        .build();
    assert_eq!(dict.get_as::<i64>(c"owned"), Some(1));
    assert_eq!(dict.get_as::<i64>(c"text"), Some(2));
    assert_eq!(dict.get_as::<i64>(c"name"), Some(3));
    assert_eq!(dict.get_as::<i64>(c"c_str"), Some(4));
}

#[test]
fn text_at_the_stack_buffer_edges_works() {
    for len in [0, STACK_TEXT - 1, STACK_TEXT] {
        let text = "k".repeat(len);
        let key = CString::new(text.as_str()).unwrap();
        let dict = Dictionary::builder()
            .try_insert(text.as_str(), text.as_str())
            .unwrap()
            .build();
        assert_eq!(dict.get_as::<&CStr>(&key), Some(key.as_c_str()), "{len}");
    }
}

#[test]
fn a_nul_reports_its_side_and_position() {
    let long = format!("{}\0", "k".repeat(STACK_TEXT));
    for (text, position) in [("a\0b", 1), (long.as_str(), STACK_TEXT)] {
        let err = Dictionary::builder().try_insert(text, "v").unwrap_err();
        assert!(matches!(err, InsertError::Key(e) if e.nul_position() == position));
        assert_eq!(
            err.to_string(),
            format!("a key holds a nul at byte {position}")
        );

        let err = Dictionary::builder().try_insert("k", text).unwrap_err();
        assert!(matches!(err, InsertError::Value(e) if e.nul_position() == position));
        assert_eq!(
            err.to_string(),
            format!("a value holds a nul at byte {position}")
        );

        let err = Array::builder().try_push(text).unwrap_err();
        assert!(matches!(err, InsertError::Value(e) if e.nul_position() == position));
    }
}

#[test]
fn a_key_is_checked_even_when_its_value_is_none() {
    let err = Dictionary::builder()
        .try_insert("a\0", None::<i64>)
        .unwrap_err();
    assert!(matches!(err, InsertError::Key(_)));
}

#[test]
fn errors_are_std_errors() {
    let err: Box<dyn std::error::Error> = Dictionary::builder()
        .try_insert(c"k", "\0")
        .unwrap_err()
        .into();
    assert_eq!(err.to_string(), "a value holds a nul at byte 0");
}

#[test]
fn collected_builders_take_rust_values() {
    let array = [true, false].into_iter().collect::<ArrayBuilder>().build();
    assert_eq!(array.get_as::<bool>(1), Some(false));

    let dict = [(c"a", Some(1)), (c"b", None)]
        .into_iter()
        .collect::<DictionaryBuilder>()
        .build();
    assert_eq!(dict.get_as::<i64>(c"a"), Some(1));
    assert!(!dict.contains_key(c"b"));
}

#[test]
fn literal_keys_and_values_need_no_annotations() {
    let key: &CStr = c"k";
    let dict = Dictionary::builder().insert(key, 5).build();
    assert_eq!(dict.get_as::<i64>(key), Some(5));
    assert_eq!(dict.get_as::<u64>(key), None);
}

fn every_xpc_type() -> Retained<Dictionary> {
    Dictionary::builder()
        .insert(c"bool", true)
        .insert(c"i64", -3)
        .insert(c"u64", 3_u64)
        .insert(c"f64", 2.5)
        .insert(c"string", c"text")
        .insert(c"data", b"bytes")
        .insert(c"dictionary", Dictionary::builder().insert(c"k", 1).build())
        .insert(c"array", Array::builder().push(1).build())
        .insert(c"null", Null::new())
        .insert(c"date", Date::from_unix_nanos(-5))
        .insert(c"uuid", Uuid::new([9; 16]))
        .build()
}

#[test]
fn each_rust_type_reads_its_xpc_type() {
    let dict = every_xpc_type();
    assert_eq!(dict.get_as(c"bool"), Some(true));
    assert_eq!(dict.get_as(c"i64"), Some(-3_i64));
    assert_eq!(dict.get_as(c"u64"), Some(3_u64));
    assert_eq!(dict.get_as(c"f64"), Some(2.5));
    assert_eq!(dict.get_as(c"string"), Some(c"text"));
    assert_eq!(dict.get_as(c"string"), Some(c"text".to_owned()));
    assert_eq!(dict.try_get_as(c"string"), Ok(Some("text")));
    assert_eq!(dict.try_get_as(c"string"), Ok(Some("text".to_owned())));
    assert_eq!(dict.get_as(c"data"), Some(&b"bytes"[..]));
    assert_eq!(dict.get_as(c"data"), Some(b"bytes".to_vec()));
    let inner = dict.get_as::<&Dictionary>(c"dictionary").unwrap();
    assert_eq!(inner.get_as(c"k"), Some(1_i64));
    assert_eq!(dict.get_as::<&Array>(c"array").map(Array::len), Some(1));
    assert!(dict.get_as::<&Null>(c"null").is_some());
    let date = dict.get_as::<&Date>(c"date");
    assert_eq!(date.map(Date::unix_nanos), Some(-5));
    let uuid = dict.get_as::<&Uuid>(c"uuid");
    assert_eq!(uuid.map(Uuid::as_bytes), Some(&[9; 16]));
}

#[test]
fn every_key_reads_as_an_object() {
    let dict = every_xpc_type();
    for (key, value) in &dict {
        let object = dict.get_as::<&Object>(key).unwrap();
        assert!(std::ptr::eq(object, value.as_object()), "{key:?}");
    }
}

#[test]
fn a_retained_read_outlives_its_message() {
    let dict = every_xpc_type();
    let n: Retained<Int64> = dict.get_as(c"i64").unwrap();
    let inner: Retained<Dictionary> = dict.get_as(c"dictionary").unwrap();
    drop(dict);
    assert_eq!(n.value(), -3);
    assert_eq!(inner.get_as(c"k"), Some(1_i64));
}

#[test]
fn another_xpc_type_reads_as_none() {
    let dict = every_xpc_type();
    assert_eq!(dict.get_as::<u64>(c"i64"), None);
    assert_eq!(dict.get_as::<i64>(c"u64"), None);
    assert_eq!(dict.get_as::<f64>(c"i64"), None);
    assert_eq!(dict.get_as::<bool>(c"null"), None);
    assert_eq!(dict.get_as::<i64>(c"date"), None);
    assert_eq!(dict.get_as::<&[u8]>(c"uuid"), None);
    assert_eq!(dict.get_as::<&[u8]>(c"string"), None);
    assert_eq!(dict.try_get_as::<&str>(c"data"), Ok(None));
    assert!(dict.get_as::<&Uint64>(c"i64").is_none());
    assert!(dict.get_as::<Retained<Bool>>(c"i64").is_none());
}

#[test]
fn a_missing_entry_reads_as_none() {
    let dict = every_xpc_type();
    assert_eq!(dict.get_as::<i64>(c"missing"), None);
    assert_eq!(dict.try_get_as::<&str>("missing"), Ok(None));

    let array = Array::builder().push(1).build();
    assert_eq!(array.get_as::<i64>(1), None);
    assert_eq!(array.get_as::<i64>(usize::MAX), None);
    assert_eq!(array.try_get_as::<&str>(1), Ok(None));
}

#[test]
fn an_array_null_reads_only_as_null() {
    let array = Array::builder().push(None::<u64>).build();
    assert_eq!(array.get_as::<u64>(0), None);
    assert!(array.get_as::<&Null>(0).is_some());
}

#[test]
fn rust_string_keys_read_like_c_string_keys() {
    let dict = Dictionary::builder().insert(c"k", 1).build();
    let key = std::string::String::from("k");
    let owned = CString::new("k").unwrap();
    assert_eq!(dict.try_get_as("k"), Ok(Some(1_i64)));
    assert_eq!(dict.try_get_as(&key), Ok(Some(1_i64)));
    assert_eq!(dict.get_as(&owned), Some(1_i64));
    assert_eq!(dict.try_get_as(c"k"), Ok(Some(1_i64)));
}

#[test]
fn a_nul_in_a_read_key_is_an_error_not_a_missing_entry() {
    let dict = Dictionary::builder().insert(c"a", 1).build();
    let long = format!("{}\0", "k".repeat(STACK_TEXT));
    for (key, position) in [("a\0b", 1), (long.as_str(), STACK_TEXT)] {
        let err = dict.try_get_as::<i64>(key).unwrap_err();
        assert!(matches!(err, GetError::Key(e) if e.nul_position() == position));
        assert_eq!(
            err.to_string(),
            format!("a key holds a nul at byte {position}")
        );
    }
}

#[test]
fn invalid_utf8_is_an_error_without_the_text() {
    let secret = c"sec\xffret";
    let dict = Dictionary::builder().insert(c"k", secret).build();
    let array = Array::builder().push(secret).build();

    let errors = [
        dict.try_get_as::<&str>(c"k").unwrap_err(),
        dict.try_get_as::<std::string::String>(c"k").unwrap_err(),
        array.try_get_as::<&str>(0).unwrap_err(),
        array.get(0).unwrap().try_get_as::<&str>().unwrap_err(),
    ];
    for err in errors {
        assert!(matches!(err, GetError::Value(e) if e.valid_up_to() == 3));
        assert_eq!(err.to_string(), "a value isn't UTF-8 from byte 3");
    }
    assert_eq!(dict.get_as(c"k"), Some(secret));
}

#[test]
fn a_value_ref_reads_itself() {
    let array = Array::builder()
        .push(8_u64)
        .push(-1)
        .push(String::new(c"s"))
        .build();

    let all: Option<Vec<u64>> = array.iter().map(ValueRef::get_as).collect();
    assert_eq!(all, None);
    let unsigned: Vec<u64> = array.iter().filter_map(ValueRef::get_as).collect();
    assert_eq!(unsigned, [8]);
    let text = array.iter().map(ValueRef::try_get_as::<&str>);
    assert_eq!(
        text.collect::<Vec<_>>(),
        [Ok(None), Ok(None), Ok(Some("s"))]
    );
}

#[test]
fn get_errors_are_std_errors() {
    let dict = Dictionary::builder().build();
    let err: Box<dyn std::error::Error> = dict.try_get_as::<i64>("\0").unwrap_err().into();
    assert_eq!(err.to_string(), "a key holds a nul at byte 0");
}

#[test]
fn every_text_read_stops_at_an_inner_nul() {
    let dict = Dictionary::builder().insert(c"k", with_inner_nul()).build();
    assert_eq!(dict.get_as(c"k"), Some(c"a"));
    assert_eq!(dict.get_as(c"k"), Some(c"a".to_owned()));
    assert_eq!(dict.try_get_as(c"k"), Ok(Some("a")));
    assert_eq!(dict.try_get_as(c"k"), Ok(Some("a".to_owned())));
    let full = dict.get_as::<&String>(c"k").map(String::as_bytes);
    assert_eq!(full, Some(&b"a\0b"[..]));
}
