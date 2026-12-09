use std::ffi::CStr;

use super::{Array, ArrayBuilder};
use crate::message::{Data, Date, Dictionary, Endpoint, Int64, String, Uuid, ValueRef};

#[test]
fn push_and_get() {
    let inner = Dictionary::builder().insert(c"k", Data::new(b"v")).build();
    let array = Array::builder()
        .push(Data::new(b"first"))
        .push(String::new(c"second"))
        .push(&inner)
        .build();

    assert_eq!(array.len(), 3);
    assert!(matches!(array.get(0), Some(ValueRef::Data(d)) if d.as_slice() == b"first"));
    assert!(matches!(array.get(1), Some(ValueRef::String(s)) if s.to_str() == Ok("second")));
    assert!(matches!(array.get(2), Some(ValueRef::Dictionary(d)) if d.contains_key(c"k")));
    assert!(array.get(3).is_none());
    assert!(array.get(usize::MAX).is_none());
    assert!(Array::builder().build().is_empty());
}

#[test]
fn typed_pushes_and_getters() {
    let array = Array::builder()
        .push(true)
        .push(-3)
        .push(u64::MAX)
        .push(2.5)
        .push(Date::from_unix_nanos(-5))
        .push(c"s")
        .push(b"d")
        .push(Uuid::new([9; 16]))
        .build();

    assert_eq!(array.len(), 8);
    assert_eq!(array.get_as::<bool>(0), Some(true));
    assert_eq!(array.get_as::<i64>(1), Some(-3));
    assert_eq!(array.get_as::<u64>(2), Some(u64::MAX));
    assert_eq!(array.get_as::<f64>(3), Some(2.5));
    assert_eq!(array.get_as::<&Date>(4).map(Date::unix_nanos), Some(-5));
    assert_eq!(array.get_as::<&CStr>(5), Some(c"s"));
    assert_eq!(array.get_as::<&[u8]>(6), Some(&b"d"[..]));
    assert_eq!(array.get_as::<&Uuid>(7).map(Uuid::as_bytes), Some(&[9; 16]));

    assert_eq!(array.get_as::<bool>(1), None);
    assert_eq!(array.get_as::<i64>(5), None);
    assert_eq!(array.get_as::<f64>(8), None);
    assert_eq!(array.get_as::<&CStr>(usize::MAX), None);
    assert_eq!(array.get_as::<&Date>(8).map(Date::unix_nanos), None);
    assert_eq!(array.get_as::<&[u8]>(8), None);
    assert!(ArrayBuilder::default().build().is_empty());
    assert_eq!(array.get_as::<&[u8]>(0), None);
    assert_eq!(array.get_as::<&Uuid>(8).map(Uuid::as_bytes), None);
}

#[test]
fn stored_defaults_in_arrays_differ_from_missing_values() {
    let array = Array::builder()
        .push(false)
        .push(0)
        .push(Date::from_unix_nanos(0))
        .push(b"")
        .push(f64::NAN)
        .build();
    assert_eq!(array.get_as::<bool>(0), Some(false));
    assert_eq!(array.get_as::<i64>(1), Some(0));
    assert_eq!(array.get_as::<&Date>(2).map(Date::unix_nanos), Some(0));
    assert_eq!(array.get_as::<&[u8]>(3), Some(&b""[..]));
    assert!(array.get_as::<f64>(4).is_some_and(f64::is_nan));
}

#[test]
fn nested_values_and_file_descriptors_in_arrays() {
    use std::{fs::File, os::fd::AsFd};

    use crate::message::{Dictionary, Fd, tests::endpoint};

    let file = File::open("/dev/null").unwrap();
    let endpoint = endpoint();
    let array = Array::builder()
        .push(Dictionary::builder().insert(c"n", 1).build())
        .push(Array::builder().push(2).build())
        .push(Fd::new(file.as_fd()).unwrap())
        .push(&endpoint)
        .build();

    assert_eq!(
        array.get_as::<&Dictionary>(0).unwrap().get_as::<i64>(c"n"),
        Some(1)
    );
    assert_eq!(array.get_as::<&Array>(1).unwrap().get_as::<i64>(0), Some(2));
    assert!(array.get_as::<&Fd>(2).unwrap().dup().is_ok());
    assert_eq!(array.get_as::<&Endpoint>(3), Some(&*endpoint));

    assert!(array.get_as::<&Dictionary>(1).is_none());
    assert!(array.get_as::<&Array>(4).is_none());
    assert!(array.get_as::<&Fd>(0).is_none());
    assert!(array.get_as::<&Dictionary>(4).is_none());
    assert!(array.get_as::<&Array>(0).is_none());
    assert!(array.get_as::<&Fd>(4).is_none());
    assert!(array.get_as::<&Endpoint>(2).is_none());
    assert!(array.get_as::<&Endpoint>(4).is_none());
}

#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "a connection can't travel in a message")]
fn connections_are_not_values() {
    let conn = crate::low_level::anonymous_listener().activate(|_, _| {});
    let _ = Array::builder().push(conn.as_object());
}

#[test]
fn iteration_runs_both_ways() {
    let array = Array::builder().push(1).push(2).push(3).build();
    let ints = |values: Vec<ValueRef<'_>>| -> Vec<i64> {
        values
            .into_iter()
            .map(|value| match value {
                ValueRef::Int64(n) => n.value(),
                _ => unreachable!(),
            })
            .collect()
    };
    assert_eq!(ints(array.iter().collect()), [1, 2, 3]);
    assert_eq!(ints(array.iter().rev().collect()), [3, 2, 1]);

    let mut iter = array.iter();
    assert_eq!(iter.len(), 3);
    iter.next();
    iter.next_back();
    assert_eq!(iter.len(), 1);
    assert_eq!(ints(iter.by_ref().collect()), [2]);
    assert_eq!(iter.next(), None);
    assert_eq!(iter.next_back(), None);

    assert_eq!((&array).into_iter().count(), 3);
    assert_eq!((&*array).into_iter().count(), 3);
}

#[test]
fn builders_collect_and_extend() {
    let array = [Int64::new(1), Int64::new(2)]
        .into_iter()
        .collect::<ArrayBuilder>()
        .build();
    let mut builder = ArrayBuilder::default();
    builder.extend(&array);
    builder.extend([String::new(c"s")]);
    let copy = builder.build();
    assert_eq!(copy.len(), 3);
    assert_eq!(copy.get_as::<i64>(1), Some(2));
    assert_eq!(copy.get_as::<&CStr>(2), Some(c"s"));
}

#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "a connection can't travel in a message")]
fn extend_rejects_connections() {
    let conn = crate::low_level::anonymous_listener().activate(|_, _| {});
    let _ = [conn.as_object()].into_iter().collect::<ArrayBuilder>();
}

#[test]
#[expect(deprecated, reason = "the typed pushes stay until they're removed")]
fn deprecated_pushes_match_push() {
    let typed = Array::builder()
        .push_bool(true)
        .push_int64(-3)
        .push_uint64(3)
        .push_double(2.5)
        .push_date(-5)
        .push_string(c"s")
        .push_data(b"d")
        .push_uuid(&[9; 16])
        .build();
    let generic = Array::builder()
        .push(true)
        .push(-3)
        .push(3_u64)
        .push(2.5)
        .push(Date::from_unix_nanos(-5))
        .push(c"s")
        .push(b"d")
        .push(Uuid::new([9; 16]))
        .build();
    assert_eq!(typed, generic);
}

#[test]
#[expect(deprecated, reason = "the typed getters stay until they're removed")]
fn deprecated_getters_match_get_as() {
    use std::os::fd::AsFd;

    use crate::message::{Fd, tests::endpoint};

    let fd = Fd::new(std::io::stdin().as_fd()).unwrap();
    let array = Array::builder()
        .push(true)
        .push(-3)
        .push(3_u64)
        .push(2.5)
        .push(Date::from_unix_nanos(-5))
        .push(c"s")
        .push(b"d")
        .push(Uuid::new([9; 16]))
        .push(Dictionary::builder().build())
        .push(Array::builder().build())
        .push(&fd)
        .push(endpoint())
        .build();

    assert_eq!(array.get_bool(0), Some(true));
    assert_eq!(array.get_int64(1), Some(-3));
    assert_eq!(array.get_uint64(2), Some(3));
    assert_eq!(array.get_double(3), Some(2.5));
    assert_eq!(array.get_date(4), Some(-5));
    assert_eq!(array.get_string(5), Some(c"s"));
    assert_eq!(array.get_data(6), Some(&b"d"[..]));
    assert_eq!(array.get_uuid(7), Some(&[9; 16]));
    assert!(array.get_dictionary(8).is_some());
    assert!(array.get_array(9).is_some());
    assert!(array.get_fd(10).is_some());
    assert!(array.get_endpoint(11).is_some());
    assert_eq!(array.get_int64(2), None);
    assert_eq!(array.get_string(12), None);
}
