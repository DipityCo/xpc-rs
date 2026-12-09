use std::{
    ffi::{CStr, CString},
    ops::ControlFlow,
    panic::{AssertUnwindSafe, catch_unwind},
};

use super::{Dictionary, DictionaryBuilder};
use crate::{
    message::{Data, Date, Endpoint, InsertError, Int64, String, Uuid, ValueRef, tests::endpoint},
    object::non_null_or_abort,
    rc::Retained,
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
    assert!(matches!(dict.get(c"data"), Some(ValueRef::Data(d)) if d.as_slice() == b"hi"));
    assert!(matches!(dict.get(c"name"), Some(ValueRef::String(s)) if s.to_str() == Ok("xpc")));
    assert!(matches!(dict.get(c"int"), Some(ValueRef::Int64(i)) if i.value() == 7));
    assert!(matches!(dict.get(c"endpoint"), Some(ValueRef::Endpoint(_))));
    assert!(Dictionary::builder().build().is_empty());
    assert!(dict.create_reply().is_none());
}

#[test]
fn typed_inserts_and_getters() {
    let dict = Dictionary::builder()
        .insert(c"bool", true)
        .insert(c"int64", -3)
        .insert(c"uint64", u64::MAX)
        .insert(c"double", 2.5)
        .insert(c"date", Date::from_unix_nanos(-5))
        .insert(c"string", c"s")
        .insert(c"data", b"d")
        .insert(c"empty", b"")
        .insert(c"uuid", Uuid::new([9; 16]))
        .build();

    assert_eq!(dict.get_as::<bool>(c"bool"), Some(true));
    assert_eq!(dict.get_as::<i64>(c"int64"), Some(-3));
    assert_eq!(dict.get_as::<u64>(c"uint64"), Some(u64::MAX));
    assert_eq!(dict.get_as::<f64>(c"double"), Some(2.5));
    assert_eq!(
        dict.get_as::<&Date>(c"date").map(Date::unix_nanos),
        Some(-5)
    );
    assert_eq!(dict.get_as::<&CStr>(c"string"), Some(c"s"));
    assert_eq!(dict.get_as::<&[u8]>(c"data"), Some(&b"d"[..]));
    assert_eq!(dict.get_as::<&[u8]>(c"empty"), Some(&b""[..]));
    assert_eq!(
        dict.get_as::<&Uuid>(c"uuid").map(Uuid::as_bytes),
        Some(&[9; 16])
    );

    assert_eq!(dict.get_as::<bool>(c"missing"), None);
    assert_eq!(dict.get_as::<i64>(c"string"), None);
    assert_eq!(dict.get_as::<u64>(c"missing"), None);
    assert_eq!(dict.get_as::<f64>(c"int64"), None);
    assert_eq!(dict.get_as::<f64>(c"missing"), None);
    assert_eq!(dict.get_as::<&Date>(c"missing").map(Date::unix_nanos), None);
    assert_eq!(dict.get_as::<&CStr>(c"data"), None);
    assert_eq!(dict.get_as::<&[u8]>(c"missing"), None);
    assert_eq!(dict.get_as::<&Uuid>(c"string").map(Uuid::as_bytes), None);
}

#[test]
fn stored_defaults_differ_from_missing_values() {
    let dict = Dictionary::builder()
        .insert(c"bool", false)
        .insert(c"int64", 0)
        .insert(c"date", Date::from_unix_nanos(0))
        .insert(c"nan", f64::NAN)
        .build();
    assert_eq!(dict.get_as::<bool>(c"bool"), Some(false));
    assert!(dict.get_as::<f64>(c"nan").is_some_and(f64::is_nan));
    assert_eq!(dict.get_as::<i64>(c"int64"), Some(0));
    assert_eq!(dict.get_as::<&Date>(c"date").map(Date::unix_nanos), Some(0));
}

#[test]
fn nested_values_and_file_descriptors() {
    use std::{fs::File, os::fd::AsFd};

    use crate::message::{Array, Fd};

    let file = File::open("/dev/null").unwrap();
    let endpoint = endpoint();
    let inner = Dictionary::builder().insert(c"n", 1).build();
    let list = Array::builder().push(2).build();
    let dict = Dictionary::builder()
        .insert(c"inner", &inner)
        .insert(c"list", &list)
        .insert(c"fd", Fd::new(file.as_fd()).unwrap())
        .insert(c"endpoint", &endpoint)
        .build();

    let inner = dict.get_as::<&Dictionary>(c"inner").unwrap();
    assert_eq!(inner.get_as::<i64>(c"n"), Some(1));
    assert_eq!(
        dict.get_as::<&Array>(c"list").unwrap().get_as::<i64>(0),
        Some(2)
    );
    assert!(dict.get_as::<&Fd>(c"fd").unwrap().dup().is_ok());
    assert_eq!(dict.get_as::<&Endpoint>(c"endpoint"), Some(&*endpoint));

    assert!(dict.get_as::<&Dictionary>(c"list").is_none());
    assert!(dict.get_as::<&Array>(c"missing").is_none());
    assert!(dict.get_as::<&Fd>(c"inner").is_none());
    assert!(dict.get_as::<&Dictionary>(c"missing").is_none());
    assert!(dict.get_as::<&Array>(c"inner").is_none());
    assert!(dict.get_as::<&Fd>(c"missing").is_none());
    assert!(dict.get_as::<&Endpoint>(c"fd").is_none());
    assert!(dict.get_as::<&Endpoint>(c"missing").is_none());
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
    let dict = Dictionary::builder().insert(c"n", 1).build();
    let copy = dict.copy();
    assert_ne!(copy.as_ptr(), dict.as_ptr());
    assert_eq!(copy.get_as::<i64>(c"n"), Some(1));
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

#[test]
fn iteration_visits_every_entry() {
    let dict = Dictionary::builder()
        .insert(c"a", 1)
        .insert(c"b", c"x")
        .build();
    let iter = dict.iter();
    assert_eq!(iter.len(), 2);
    let mut entries: Vec<_> = iter.map(|(key, value)| (key, value.to_value())).collect();
    entries.sort_by_key(|(key, _)| *key);
    assert_eq!(entries[0].0, c"a");
    assert!(matches!(&entries[0].1, crate::message::Value::Int64(n) if n.value() == 1));
    assert_eq!(entries[1].0, c"b");
    assert!(matches!(&entries[1].1, crate::message::Value::String(s) if s.as_bytes() == b"x"));
    assert_eq!((&dict).into_iter().count(), 2);
    assert_eq!((&*dict).into_iter().count(), 2);
    assert_eq!(Dictionary::builder().build().iter().next(), None);
}

fn numbers() -> Retained<Dictionary> {
    (0..16)
        .map(|n| (CString::new(format!("n{n}")).unwrap(), Int64::new(n)))
        .collect::<DictionaryBuilder>()
        .build()
}

#[test]
fn try_for_each_visits_every_entry_until_a_break() {
    let dict = numbers();
    let mut sum = 0;
    let all = dict.try_for_each(|key, value| {
        // Reading the dictionary from inside the walk is fine
        assert!(dict.get(key).is_some());
        if let ValueRef::Int64(n) = value {
            sum += n.value();
        }
        ControlFlow::<()>::Continue(())
    });
    assert_eq!((all, sum), (ControlFlow::Continue(()), 120));

    let mut calls = 0;
    let first = dict.try_for_each(|key, _| {
        calls += 1;
        ControlFlow::Break(key)
    });
    assert!(matches!(first, ControlFlow::Break(key) if dict.get(key).is_some()));
    assert_eq!(calls, 1);
}

#[test]
fn a_panic_in_try_for_each_stops_the_walk_and_unwinds() {
    let dict = numbers();
    let mut calls = 0;
    let panic = catch_unwind(AssertUnwindSafe(|| {
        dict.try_for_each(|_, _| -> ControlFlow<()> {
            calls += 1;
            panic!("stop here")
        })
    }))
    .unwrap_err();
    assert_eq!(panic.downcast_ref::<&str>(), Some(&"stop here"));
    assert_eq!(calls, 1);
}

#[test]
fn builders_collect_and_extend() {
    let dict = Dictionary::builder()
        .insert(c"a", 1)
        .insert(c"b", endpoint())
        .build();
    let copy = dict.iter().collect::<DictionaryBuilder>().build();
    assert_eq!(copy.len(), 2);
    assert_eq!(copy.get_as::<i64>(c"a"), Some(1));

    let mut builder = DictionaryBuilder::default();
    builder.extend([(c"a", Int64::new(1)), (c"a", Int64::new(2))]);
    builder.extend([(c"s".to_owned(), String::new(c"t"))]);
    let dict = builder.build();
    assert_eq!(dict.get_as::<i64>(c"a"), Some(2));
    assert_eq!(dict.get_as::<&CStr>(c"s"), Some(c"t"));
}

#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "a connection can't travel in a message")]
fn extend_rejects_connections() {
    let conn = crate::low_level::anonymous_listener().activate(|_, _| {});
    let _ = [(c"c", conn.as_object())]
        .into_iter()
        .collect::<DictionaryBuilder>();
}

#[test]
fn replies_take_rust_values() {
    let mut reply = super::ReplyBuilder {
        dict: Dictionary::builder().build(),
    }
    .insert(c"n", 1_u64)
    .try_insert("text", "value")
    .unwrap();
    reply.extend([(c"m", 2)]);
    assert_eq!(reply.dict.get_as::<u64>(c"n"), Some(1));
    assert_eq!(reply.dict.get_as::<&CStr>(c"text"), Some(c"value"));
    assert_eq!(reply.dict.get_as::<i64>(c"m"), Some(2));

    let reply = || super::ReplyBuilder {
        dict: Dictionary::builder().build(),
    };
    assert!(matches!(
        reply().try_insert("\0", 1),
        Err(InsertError::Key(_))
    ));
    assert!(matches!(
        reply().try_insert(c"k", "\0"),
        Err(InsertError::Value(_))
    ));
}

macro_rules! deprecated_inserts_match_insert {
    ($builder:expr) => {{
        #[expect(deprecated, reason = "the typed inserts stay until they're removed")]
        let typed = $builder
            .insert_bool(c"bool", true)
            .insert_int64(c"int64", -3)
            .insert_uint64(c"uint64", 3)
            .insert_double(c"double", 2.5)
            .insert_date(c"date", -5)
            .insert_string(c"string", c"s")
            .insert_data(c"data", b"d")
            .insert_uuid(c"uuid", &[9; 16]);
        let generic = Dictionary::builder()
            .insert(c"bool", true)
            .insert(c"int64", -3)
            .insert(c"uint64", 3_u64)
            .insert(c"double", 2.5)
            .insert(c"date", Date::from_unix_nanos(-5))
            .insert(c"string", c"s")
            .insert(c"data", b"d")
            .insert(c"uuid", Uuid::new([9; 16]))
            .build();
        assert_eq!(typed.dict, generic);
    }};
}

#[test]
fn deprecated_inserts_match_insert() {
    deprecated_inserts_match_insert!(Dictionary::builder());
    deprecated_inserts_match_insert!(super::ReplyBuilder {
        dict: Dictionary::builder().build(),
    });
}

#[test]
#[expect(deprecated, reason = "the typed getters stay until they're removed")]
fn deprecated_getters_match_get_as() {
    use std::os::fd::AsFd;

    use crate::message::{Array, Fd};

    let fd = Fd::new(std::io::stdin().as_fd()).unwrap();
    let dict = Dictionary::builder()
        .insert(c"bool", true)
        .insert(c"int64", -3)
        .insert(c"uint64", 3_u64)
        .insert(c"double", 2.5)
        .insert(c"date", Date::from_unix_nanos(-5))
        .insert(c"string", c"s")
        .insert(c"data", b"d")
        .insert(c"uuid", Uuid::new([9; 16]))
        .insert(c"dictionary", Dictionary::builder().build())
        .insert(c"array", Array::builder().build())
        .insert(c"fd", &fd)
        .insert(c"endpoint", endpoint())
        .build();

    assert_eq!(dict.get_bool(c"bool"), Some(true));
    assert_eq!(dict.get_int64(c"int64"), Some(-3));
    assert_eq!(dict.get_uint64(c"uint64"), Some(3));
    assert_eq!(dict.get_double(c"double"), Some(2.5));
    assert_eq!(dict.get_date(c"date"), Some(-5));
    assert_eq!(dict.get_string(c"string"), Some(c"s"));
    assert_eq!(dict.get_data(c"data"), Some(&b"d"[..]));
    assert_eq!(dict.get_uuid(c"uuid"), Some(&[9; 16]));
    assert!(dict.get_dictionary(c"dictionary").is_some());
    assert!(dict.get_array(c"array").is_some());
    assert!(dict.get_fd(c"fd").is_some());
    assert!(dict.get_endpoint(c"endpoint").is_some());
    assert_eq!(dict.get_int64(c"uint64"), None);
    assert_eq!(dict.get_string(c"missing"), None);
}
