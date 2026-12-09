use std::{
    collections::{BTreeMap, HashMap},
    ffi::{CStr, CString},
    fs::File,
    marker::PhantomData,
    os::fd::AsFd,
    panic::{self, AssertUnwindSafe},
};

use ::serde::{
    Deserialize, Serialize, Serializer,
    de::{DeserializeOwned, IntoDeserializer, Visitor, value},
};

use super::{
    Error, ObjectVisitor, ValueDeserializer, ValueSerializer, from_dictionary, to_dictionary,
    value::{ValueVisitor, deserialize_uuid, serialize_uuid, uuid_from_other},
};
use crate::{
    message::{
        Array, AsValue, Data, Date, Dictionary, Double, Endpoint, Fd, Int64, Null, String, Uint64,
        Uuid, Value, ValueRef,
        tests::{endpoint, unwrapped},
    },
    rc::Retained,
};

const _: () = {
    const fn owned<T: Send + Sync + 'static>() {}
    owned::<Error>();
};

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Unit;

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Newtype(u32);

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Pair(i32, std::string::String);

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Inner {
    name: std::string::String,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
enum Shape {
    Empty,
    Circle(f64),
    Line(i32, i32),
    Rect { w: u32, h: u32 },
    Maybe(Option<u32>),
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Everything {
    bool: bool,
    i8: i8,
    i16: i16,
    i32: i32,
    i64: i64,
    i128: i128,
    u8: u8,
    u16: u16,
    u32: u32,
    u64: u64,
    u128: u128,
    f32: f32,
    f64: f64,
    char: char,
    string: std::string::String,
    #[serde(with = "serde_bytes")]
    bytes: Vec<u8>,
    unit: (),
    unit_struct: Unit,
    newtype: Newtype,
    some: Option<u32>,
    none: Option<u32>,
    seq: Vec<Option<u8>>,
    tuple: (u8, std::string::String),
    tuple_struct: Pair,
    map: HashMap<std::string::String, i32>,
    char_keys: BTreeMap<char, bool>,
    nested: Inner,
    shapes: Vec<Shape>,
}

fn everything() -> Everything {
    Everything {
        bool: true,
        i8: -8,
        i16: -16,
        i32: -32,
        i64: i64::MIN,
        i128: -128,
        u8: 8,
        u16: 16,
        u32: 32,
        u64: u64::MAX,
        u128: 128,
        f32: 1.5,
        f64: -2.25,
        char: 'é',
        string: "text".into(),
        bytes: vec![0, 1, 255],
        unit: (),
        unit_struct: Unit,
        newtype: Newtype(7),
        some: Some(3),
        none: None,
        seq: vec![Some(1), None],
        tuple: (4, "four".into()),
        tuple_struct: Pair(-5, "five".into()),
        map: HashMap::from([("a".into(), 1), ("b".into(), 2)]),
        char_keys: BTreeMap::from([('x', true)]),
        nested: Inner {
            name: "inner".into(),
        },
        shapes: vec![
            Shape::Empty,
            Shape::Circle(1.0),
            Shape::Line(1, 2),
            Shape::Rect { w: 3, h: 4 },
            Shape::Maybe(None),
            Shape::Maybe(Some(5)),
        ],
    }
}

/// A struct with one field `v`, for tests about a single value.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct V<T> {
    v: T,
}

fn single(value: impl AsValue) -> Retained<Dictionary> {
    Dictionary::builder().insert(c"v", value).build()
}

fn read<T: DeserializeOwned>(value: impl AsValue) -> Result<T, Error> {
    from_dictionary::<V<T>>(&single(value)).map(|v| v.v)
}

fn read_err<T: DeserializeOwned>(value: impl AsValue) -> std::string::String {
    read::<T>(value)
        .err()
        .expect("deserialization fails")
        .to_string()
}

fn write_err<T: Serialize>(value: T) -> std::string::String {
    to_dictionary(&V { v: value })
        .expect_err("serialization fails")
        .to_string()
}

const UUID: [u8; 16] = [
    0x6f, 0x1c, 0x0a, 0x52, 0x9b, 0x3e, 0x4d, 0x1f, 0x8a, 0x7c, 0x2e, 0x5b, 0x9d, 0x0c, 0x4f, 0x61,
];
const UUID_TEXT: &str = "6f1c0a52-9b3e-4d1f-8a7c-2e5b9d0c4f61";

fn cbor<T: Serialize + ?Sized>(value: &T) -> Vec<u8> {
    let mut out = Vec::new();
    ciborium::into_writer(value, &mut out).unwrap();
    out
}

fn dev_null() -> Retained<Fd> {
    Fd::new(File::open("/dev/null").unwrap().as_fd()).unwrap()
}

#[test]
fn every_mapping_round_trips() {
    let value = everything();
    let dict = to_dictionary(&value).unwrap();

    assert_eq!(dict.get_as::<bool>(c"bool"), Some(true));
    assert_eq!(dict.get_as::<i64>(c"i8"), Some(-8));
    assert_eq!(dict.get_as::<i64>(c"i16"), Some(-16));
    assert_eq!(dict.get_as::<i64>(c"i32"), Some(-32));
    assert_eq!(dict.get_as::<i64>(c"i64"), Some(i64::MIN));
    assert_eq!(dict.get_as::<i64>(c"i128"), Some(-128));
    assert_eq!(dict.get_as::<u64>(c"u8"), Some(8));
    assert_eq!(dict.get_as::<u64>(c"u16"), Some(16));
    assert_eq!(dict.get_as::<u64>(c"u32"), Some(32));
    assert_eq!(dict.get_as::<u64>(c"u64"), Some(u64::MAX));
    assert_eq!(dict.get_as::<u64>(c"u128"), Some(128));
    assert_eq!(dict.get_as::<f64>(c"f32"), Some(1.5));
    assert_eq!(dict.get_as::<f64>(c"f64"), Some(-2.25));
    assert_eq!(dict.get_as::<&CStr>(c"char"), Some(c"é"));
    assert_eq!(dict.get_as::<&CStr>(c"string"), Some(c"text"));
    assert_eq!(dict.get_as::<&[u8]>(c"bytes"), Some(&[0, 1, 255][..]));
    assert!(matches!(dict.get(c"unit"), Some(ValueRef::Null(_))));
    assert!(matches!(dict.get(c"unit_struct"), Some(ValueRef::Null(_))));
    assert_eq!(dict.get_as::<u64>(c"newtype"), Some(7));
    assert_eq!(dict.get_as::<u64>(c"some"), Some(3));
    assert!(!dict.contains_key(c"none"));

    let seq = dict.get_as::<&Array>(c"seq").unwrap();
    assert_eq!(seq.len(), 2);
    assert_eq!(seq.get_as::<u64>(0), Some(1));
    assert!(matches!(seq.get(1), Some(ValueRef::Null(_))));
    let tuple = dict.get_as::<&Array>(c"tuple").unwrap();
    assert_eq!(tuple.get_as::<u64>(0), Some(4));
    assert_eq!(tuple.get_as::<&CStr>(1), Some(c"four"));
    let tuple_struct = dict.get_as::<&Array>(c"tuple_struct").unwrap();
    assert_eq!(tuple_struct.get_as::<i64>(0), Some(-5));
    let map = dict.get_as::<&Dictionary>(c"map").unwrap();
    assert_eq!(map.get_as::<i64>(c"b"), Some(2));
    assert_eq!(
        dict.get_as::<&Dictionary>(c"char_keys")
            .unwrap()
            .get_as::<bool>(c"x"),
        Some(true)
    );
    assert_eq!(
        dict.get_as::<&Dictionary>(c"nested")
            .unwrap()
            .get_as::<&CStr>(c"name"),
        Some(c"inner")
    );

    let shapes = dict.get_as::<&Array>(c"shapes").unwrap();
    assert_eq!(shapes.get_as::<&CStr>(0), Some(c"Empty"));
    let circle = shapes.get_as::<&Dictionary>(1).unwrap();
    assert_eq!(circle.len(), 1);
    assert_eq!(circle.get_as::<f64>(c"Circle"), Some(1.0));
    let line = shapes
        .get_as::<&Dictionary>(2)
        .unwrap()
        .get_as::<&Array>(c"Line")
        .unwrap();
    assert_eq!(line.get_as::<i64>(1), Some(2));
    let rect = shapes
        .get_as::<&Dictionary>(3)
        .unwrap()
        .get_as::<&Dictionary>(c"Rect");
    assert_eq!(rect.unwrap().get_as::<u64>(c"h"), Some(4));
    let none = shapes.get_as::<&Dictionary>(4).unwrap();
    assert!(matches!(none.get(c"Maybe"), Some(ValueRef::Null(_))));

    assert_eq!(from_dictionary::<Everything>(&dict).unwrap(), value);
}

#[test]
fn none_is_left_out_of_struct_fields_and_null_elsewhere() {
    let map = HashMap::from([("a".to_owned(), None), ("b".to_owned(), Some(1))]);
    let dict = to_dictionary(&map).unwrap();
    assert!(matches!(dict.get(c"a"), Some(ValueRef::Null(_))));
    assert_eq!(dict.get_as::<i64>(c"b"), Some(1));
    assert_eq!(
        from_dictionary::<HashMap<std::string::String, Option<i32>>>(&dict).unwrap(),
        map
    );

    let dict = to_dictionary(&V {
        v: (None::<u8>, Some(Some(2))),
    })
    .unwrap();
    let array = dict.get_as::<&Array>(c"v").unwrap();
    assert!(matches!(array.get(0), Some(ValueRef::Null(_))));
    assert_eq!(array.get_as::<i64>(1), Some(2));

    let dict = to_dictionary(&V {
        v: Some(None::<u8>),
    })
    .unwrap();
    assert!(dict.is_empty());
}

#[test]
fn missing_keys_and_null_read_as_none() {
    assert_eq!(read::<Option<u32>>(Null::new()).unwrap(), None);
    assert_eq!(read::<Option<u32>>(Uint64::new(3)).unwrap(), Some(3));
    let empty = Dictionary::builder().build();
    assert_eq!(from_dictionary::<V<Option<u32>>>(&empty).unwrap().v, None);
    let err = from_dictionary::<V<u32>>(&empty).unwrap_err();
    assert_eq!(err.to_string(), "missing field `v`");
}

#[test]
fn integers_cross_signedness_when_they_fit() {
    assert_eq!(read::<u64>(Int64::new(0)).unwrap(), 0);
    assert_eq!(
        read::<u64>(Int64::new(i64::MAX)).unwrap(),
        i64::MAX.unsigned_abs()
    );
    assert_eq!(
        read_err::<u64>(Int64::new(-1)),
        "v: invalid value: integer `-1`, expected u64"
    );
    assert_eq!(read::<u8>(Int64::new(255)).unwrap(), 255);
    assert!(read::<u8>(Int64::new(256)).is_err());
    assert_eq!(read::<u8>(Uint64::new(255)).unwrap(), 255);
    assert!(read::<u8>(Uint64::new(256)).is_err());

    let max = i64::MAX.unsigned_abs();
    assert_eq!(read::<i64>(Uint64::new(max)).unwrap(), i64::MAX);
    assert_eq!(
        read_err::<i64>(Uint64::new(max + 1)),
        "v: invalid value: integer `9223372036854775808`, expected i64"
    );
    assert_eq!(read::<i8>(Uint64::new(127)).unwrap(), 127);
    assert!(read::<i8>(Uint64::new(128)).is_err());
    assert_eq!(read::<i8>(Int64::new(-128)).unwrap(), -128);
    assert!(read::<i8>(Int64::new(-129)).is_err());

    assert_eq!(
        read::<i128>(Uint64::new(u64::MAX)).unwrap(),
        i128::from(u64::MAX)
    );
    assert_eq!(
        read::<u128>(Uint64::new(u64::MAX)).unwrap(),
        u128::from(u64::MAX)
    );
    assert!(read::<u128>(Int64::new(-1)).is_err());
    assert_eq!(read::<f64>(Double::new(0.5)).unwrap(), 0.5);
}

#[test]
fn wide_integers_must_fit_in_64_bits() {
    let fits = to_dictionary(&V {
        v: i128::from(i64::MIN),
    })
    .unwrap();
    assert_eq!(fits.get_as::<i64>(c"v"), Some(i64::MIN));
    assert_eq!(
        write_err(i128::from(i64::MAX) + 1),
        "v: 9223372036854775808 doesn't fit in an XPC int64"
    );
    assert_eq!(
        write_err(u128::from(u64::MAX) + 1),
        "v: 18446744073709551616 doesn't fit in an XPC uint64"
    );
    let fits = to_dictionary(&V {
        v: u128::from(u64::MAX),
    })
    .unwrap();
    assert_eq!(fits.get_as::<u64>(c"v"), Some(u64::MAX));
}

#[derive(Serialize)]
struct LongKey {
    #[serde(rename = "a_key_that_is_longer_than_sixty_four_bytes_so_it_needs_a_heap_copy_x")]
    v: u8,
}

#[derive(Serialize)]
struct NulKey {
    #[serde(rename = "nul\0key")]
    v: u8,
}

#[derive(Serialize)]
enum NulVariant {
    #[serde(rename = "nul\0variant")]
    Bad(u8),
}

#[test]
fn strings_and_keys_reject_nuls() {
    let nul = "v: a string or key can't contain a nul";
    assert_eq!(write_err("a\0b"), nul);
    assert_eq!(write_err('\0'), nul);
    assert_eq!(write_err("x".repeat(100) + "\0"), nul);
    assert_eq!(
        to_dictionary(&NulKey { v: 1 }).unwrap_err().to_string(),
        "a string or key can't contain a nul"
    );
    assert_eq!(
        write_err(NulVariant::Bad(1)),
        "v: a string or key can't contain a nul"
    );
    assert_eq!(
        write_err(BTreeMap::from([("a\0", 1)])),
        "v: a string or key can't contain a nul"
    );

    for len in [63, 64, 100] {
        let text = "x".repeat(len);
        let dict = to_dictionary(&V { v: &text }).unwrap();
        assert_eq!(
            dict.get_as::<&CStr>(c"v").unwrap().to_bytes(),
            text.as_bytes()
        );
    }
    let dict = to_dictionary(&LongKey { v: 1 }).unwrap();
    assert_eq!(
        dict.get_as::<u64>(c"a_key_that_is_longer_than_sixty_four_bytes_so_it_needs_a_heap_copy_x"),
        Some(1)
    );
}

#[test]
fn map_keys_must_be_strings() {
    assert_eq!(
        write_err(BTreeMap::from([(1, 2)])),
        "v: a map key must serialize as a string, not int64"
    );
    assert_eq!(
        write_err(BTreeMap::from([(None::<&str>, 2)])),
        "v: a map key must serialize as a string, not `None`"
    );
    assert!(read::<BTreeMap<u32, u32>>(Dictionary::builder().insert(c"1", 1).build()).is_err());
}

#[test]
fn the_top_level_must_be_a_dictionary() {
    #[derive(Serialize)]
    struct Wrapper(Inner);

    let err = |result: Result<Retained<Dictionary>, Error>| result.unwrap_err().to_string();
    assert_eq!(
        err(to_dictionary(&5_u32)),
        "the top-level value must serialize as a dictionary, not uint64"
    );
    assert_eq!(
        err(to_dictionary(&[1])),
        "the top-level value must serialize as a dictionary, not array"
    );
    assert_eq!(
        err(to_dictionary(&None::<Inner>)),
        "the top-level value must serialize as a dictionary, not `None`"
    );
    assert_eq!(
        err(to_dictionary(&Shape::Empty)),
        "the top-level value must serialize as a dictionary, not string"
    );
    let inner = Inner { name: "n".into() };
    let wrapped = to_dictionary(&Wrapper(inner)).unwrap();
    assert_eq!(wrapped.get_as::<&CStr>(c"name"), Some(c"n"));
    let circle = to_dictionary(&Shape::Circle(2.0)).unwrap();
    assert_eq!(circle.get_as::<f64>(c"Circle"), Some(2.0));
    let map = to_dictionary(&BTreeMap::from([("k", "v")])).unwrap();
    assert_eq!(map.get_as::<&CStr>(c"k"), Some(c"v"));
}

#[test]
fn borrowed_fields_point_into_the_dictionary() {
    #[derive(Deserialize)]
    struct Borrowed<'a> {
        text: &'a str,
        bytes: &'a [u8],
    }

    let dict = Dictionary::builder()
        .insert(c"text", c"hello")
        .insert(c"bytes", b"raw")
        .build();
    let borrowed: Borrowed<'_> = from_dictionary(&dict).unwrap();
    assert_eq!(borrowed.text, "hello");
    assert_eq!(borrowed.bytes, b"raw");
    assert_eq!(
        borrowed.text.as_ptr(),
        dict.get_as::<&CStr>(c"text").unwrap().as_ptr().cast()
    );
    assert_eq!(
        borrowed.bytes.as_ptr(),
        dict.get_as::<&[u8]>(c"bytes").unwrap().as_ptr()
    );
}

#[test]
fn text_that_isnt_utf8_fails() {
    let invalid = || String::new(c"\xff");
    assert_eq!(
        read_err::<std::string::String>(invalid()),
        "v: invalid value: byte array, expected a string"
    );
    assert!(read_err::<Shape>(invalid()).starts_with("v: a string isn't UTF-8"));
    let variant = Dictionary::builder().insert(c"\xff", 1).build();
    assert!(read_err::<Shape>(variant).starts_with("v: a string isn't UTF-8"));
    let key = Dictionary::builder().insert(c"\xff", 1).build();
    assert_eq!(
        from_dictionary::<BTreeMap<std::string::String, i64>>(&key)
            .unwrap_err()
            .to_string(),
        "\u{fffd}: invalid value: byte array, expected a string"
    );
    let data: std::string::String = read(String::new(c"ok")).unwrap();
    assert_eq!(data, "ok");
}

#[test]
fn keys_that_arent_utf8_read_as_bytes() {
    #[derive(Debug, Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Strict {
        #[expect(dead_code, reason = "only the read matters")]
        name: std::string::String,
    }

    let dict = Dictionary::builder()
        .insert(c"name", c"n")
        .insert(c"\xff", 1)
        .build();
    assert_eq!(from_dictionary::<Inner>(&dict).unwrap().name, "n");
    assert!(
        from_dictionary::<Strict>(&dict)
            .unwrap_err()
            .to_string()
            .starts_with("\u{fffd}: unknown field")
    );
    let dict = Dictionary::builder().insert(c"\xff", 1).build();
    let keys = from_dictionary::<BTreeMap<std::ffi::CString, i64>>(&dict).unwrap();
    assert_eq!(keys.get(c"\xff"), Some(&1));
}

#[test]
fn byte_fields_read_text_that_isnt_utf8() {
    #[derive(Deserialize)]
    struct Bytes<'a> {
        #[serde(borrow, with = "serde_bytes")]
        v: &'a [u8],
    }

    let dict = single(String::new(c"\xff"));
    assert_eq!(from_dictionary::<Bytes<'_>>(&dict).unwrap().v, b"\xff");
    assert_eq!(
        read::<std::ffi::CString>(String::new(c"\xff")).unwrap(),
        c"\xff"
    );
}

#[test]
fn any_reads_every_plain_type() {
    let dict = Dictionary::builder()
        .insert(c"bool", true)
        .insert(c"int", -1)
        .insert(c"uint", 1_u64)
        .insert(c"double", 0.5)
        .insert(c"string", c"s")
        .insert(c"array", Array::builder().push(1).build())
        .insert(c"null", Null::new())
        .insert(c"dict", Dictionary::builder().build())
        .build();
    let json: serde_json::Value = from_dictionary(&dict).unwrap();
    assert_eq!(
        json,
        serde_json::json!({
            "bool": true,
            "int": -1,
            "uint": 1,
            "double": 0.5,
            "string": "s",
            "array": [1],
            "null": null,
            "dict": {},
        })
    );
    assert_eq!(
        read_err::<serde_json::Value>(Data::new(b"d")),
        "v: invalid type: byte array, expected any valid JSON value"
    );
    assert_eq!(
        read_err::<serde_json::Value>(String::new(c"\xff")),
        "v: invalid type: byte array, expected any valid JSON value"
    );
}

#[test]
fn plain_fields_read_the_serde_forms_of_xpc_types() {
    use serde_json::Value as Json;

    assert_eq!(
        read_err::<Json>(dev_null()),
        "v: an XPC fd deserializes only into a `Retained<Fd>` that serde doesn't buffer, so not under `#[serde(flatten)]` or in an untagged, internally tagged or adjacently tagged enum"
    );
    assert_eq!(
        read_err::<Json>(endpoint()),
        "v: an XPC endpoint deserializes only into a `Retained<Endpoint>` that serde doesn't buffer, so not under `#[serde(flatten)]` or in an untagged, internally tagged or adjacently tagged enum"
    );
    assert_eq!(
        read::<Json>(Uuid::new(UUID)).unwrap(),
        Json::from(UUID_TEXT)
    );
    assert_eq!(
        read::<Json>(Date::from_unix_nanos(1)).unwrap(),
        Json::from(1)
    );
    assert_eq!(
        read_err::<Json>(unwrapped()),
        "v: an XPC error has no serde form"
    );
}

#[test]
fn enums_read_both_forms() {
    assert_eq!(read::<Shape>(String::new(c"Empty")).unwrap(), Shape::Empty);
    let tagged = |key, value: Retained<crate::object::Object>| {
        Dictionary::builder().insert(key, value).build()
    };
    assert_eq!(
        read::<Shape>(tagged(c"Empty", Null::new().into())).unwrap(),
        Shape::Empty
    );
    assert_eq!(
        read_err::<Shape>(tagged(c"Empty", Int64::new(1).into())),
        "v.Empty: invalid type: integer `1`, expected unit"
    );
    assert_eq!(
        read_err::<Shape>(Int64::new(1)),
        "v: expected an enum as a string or a dictionary with one key, found int64"
    );
    let two_keys = Dictionary::builder()
        .insert(c"a", 1)
        .insert(c"b", 2)
        .build();
    assert_eq!(
        read_err::<Shape>(two_keys),
        "v: expected an enum as a string or a dictionary with one key, found dictionary"
    );
    for variant in [c"Circle", c"Line", c"Rect"] {
        let err = read_err::<Shape>(String::new(variant));
        let name = variant.to_str().unwrap();
        assert_eq!(
            err,
            format!("v: variant `{name}` needs a dictionary with its value")
        );
    }
    assert_eq!(
        read_err::<Shape>(tagged(c"Circle", String::new(c"x").into())),
        "v.Circle: invalid type: string \"x\", expected f64"
    );
    assert_eq!(
        read_err::<Shape>(tagged(c"Line", Array::builder().push(1).build().into())),
        "v.Line: invalid length 1, expected tuple variant Shape::Line with 2 elements"
    );
    assert_eq!(
        read_err::<Shape>(tagged(
            c"Rect",
            Dictionary::builder().insert(c"w", 1).build().into()
        )),
        "v.Rect: missing field `h`"
    );
    assert!(read_err::<Shape>(String::new(c"Nope")).starts_with("v: unknown variant `Nope`"));
}

#[test]
fn arrays_must_not_have_extra_values() {
    let array = || Array::builder().push(1).push(2).push(3);
    assert_eq!(
        read_err::<(u32, u32)>(array().build()),
        "v: invalid length 3, expected 2 values"
    );
    assert_eq!(read::<[u32; 3]>(array().build()).unwrap(), [1, 2, 3]);
    assert!(read::<(u32, u32, u32, u32)>(array().build()).is_err());
}

#[test]
fn errors_name_their_path() {
    #[derive(Serialize)]
    enum Text {
        Plain(&'static str),
        Pair(u8, &'static str),
        Named { a: &'static str },
    }

    #[derive(Debug, Serialize, Deserialize)]
    struct Outer {
        items: Vec<Inner>,
        grid: Vec<Vec<u8>>,
    }

    let items = Array::builder()
        .push(Dictionary::builder().insert(c"name", c"a").build())
        .push(Dictionary::builder().insert(c"name", 5).build())
        .build();
    let grid = Array::builder()
        .push(Array::builder().push(1).build())
        .build();
    let dict = Dictionary::builder()
        .insert(c"items", &items)
        .insert(c"grid", &grid)
        .build();
    assert_eq!(
        from_dictionary::<Outer>(&dict).unwrap_err().to_string(),
        "items[1].name: invalid type: integer `5`, expected a string"
    );

    let grid = Array::builder()
        .push(Array::builder().push(1).build())
        .push(Array::builder().push(2).push(300).build())
        .build();
    let dict = Dictionary::builder()
        .insert(c"items", Array::builder().build())
        .insert(c"grid", grid)
        .build();
    assert_eq!(
        from_dictionary::<Outer>(&dict).unwrap_err().to_string(),
        "grid[1][1]: invalid value: integer `300`, expected u8"
    );

    let outer = Outer {
        items: vec![Inner { name: "a\0".into() }],
        grid: vec![],
    };
    assert_eq!(
        to_dictionary(&outer).unwrap_err().to_string(),
        "items[0].name: a string or key can't contain a nul"
    );
    assert_eq!(
        write_err(BTreeMap::from([("k", "a\0")])),
        "v.k: a string or key can't contain a nul"
    );
    assert_eq!(
        write_err(Text::Plain("a\0")),
        "v.Plain: a string or key can't contain a nul"
    );
    assert_eq!(
        write_err(Text::Pair(1, "a\0")),
        "v.Pair[1]: a string or key can't contain a nul"
    );
    assert_eq!(
        write_err(Text::Named { a: "a\0" }),
        "v.Named.a: a string or key can't contain a nul"
    );
}

#[derive(Serialize, Deserialize)]
struct Handles {
    fd: Retained<Fd>,
    endpoint: Retained<Endpoint>,
    uuid: Retained<Uuid>,
    date: Retained<Date>,
    fds: Vec<Retained<Fd>>,
    some_uuid: Option<Retained<Uuid>>,
    no_uuid: Option<Retained<Uuid>>,
    dates: BTreeMap<std::string::String, Retained<Date>>,
}

#[test]
fn xpc_types_pass_through_unchanged() {
    #[derive(Serialize)]
    struct Borrowing<'a> {
        fd: &'a Fd,
    }

    let handles = Handles {
        fd: dev_null(),
        endpoint: endpoint(),
        uuid: Uuid::new([7; 16]),
        date: Date::from_unix_nanos(-5),
        fds: vec![dev_null(), dev_null()],
        some_uuid: Some(Uuid::new([8; 16])),
        no_uuid: None,
        dates: BTreeMap::from([("start".into(), Date::from_unix_nanos(9))]),
    };
    let dict = to_dictionary(&handles).unwrap();
    assert_eq!(
        dict.get_as::<&Fd>(c"fd").unwrap().as_ptr(),
        handles.fd.as_ptr()
    );
    assert_eq!(
        dict.get_as::<&Endpoint>(c"endpoint").unwrap().as_ptr(),
        handles.endpoint.as_ptr()
    );
    assert_eq!(
        dict.get_as::<&Uuid>(c"uuid").map(Uuid::as_bytes),
        Some(&[7; 16])
    );
    assert_eq!(
        dict.get_as::<&Date>(c"date").map(Date::unix_nanos),
        Some(-5)
    );
    let fds = dict.get_as::<&Array>(c"fds").unwrap();
    assert_eq!(
        fds.get_as::<&Fd>(1).unwrap().as_ptr(),
        handles.fds[1].as_ptr()
    );
    assert_eq!(
        dict.get_as::<&Uuid>(c"some_uuid").map(Uuid::as_bytes),
        Some(&[8; 16])
    );
    assert!(!dict.contains_key(c"no_uuid"));
    let dates = dict.get_as::<&Dictionary>(c"dates").unwrap();
    assert_eq!(
        dates.get_as::<&Date>(c"start").map(Date::unix_nanos),
        Some(9)
    );

    let back: Handles = from_dictionary(&dict).unwrap();
    assert_eq!(back.fd.as_ptr(), handles.fd.as_ptr());
    assert_eq!(back.endpoint, handles.endpoint);
    assert_eq!(back.uuid.as_bytes(), &[7; 16]);
    assert_eq!(back.date.unix_nanos(), -5);
    assert_eq!(back.fds[0].as_ptr(), handles.fds[0].as_ptr());
    assert_eq!(back.some_uuid.unwrap().as_bytes(), &[8; 16]);
    assert!(back.no_uuid.is_none());
    assert_eq!(back.dates["start"].unix_nanos(), 9);
    let dict = to_dictionary(&Borrowing { fd: &handles.fd }).unwrap();
    assert_eq!(
        dict.get_as::<&Fd>(c"fd").unwrap().as_ptr(),
        handles.fd.as_ptr()
    );

    let read_null: Option<Retained<Uuid>> = read(Null::new()).unwrap();
    assert!(read_null.is_none());
}

#[test]
fn xpc_type_fields_check_the_type() {
    assert_eq!(
        read_err::<Retained<Fd>>(Int64::new(1)),
        "v: expected an XPC `Fd`, found int64"
    );
    assert_eq!(
        read_err::<Retained<Uuid>>(Date::from_unix_nanos(1)),
        "v: expected an XPC `Uuid`, found date"
    );
    let err = from_dictionary::<Retained<Date>>(&Dictionary::builder().build()).unwrap_err();
    assert_eq!(err.to_string(), "expected an XPC `Date`, found dictionary");
}

#[test]
fn unknown_fields_skip_xpc_types() {
    let dict = Dictionary::builder()
        .insert(c"name", c"n")
        .insert(c"fd", dev_null())
        .build();
    let inner: Inner = from_dictionary(&dict).unwrap();
    assert_eq!(inner.name, "n");
}

#[test]
fn other_formats_use_serde_forms() {
    let fd = dev_null();
    let err = serde_json::to_string(&fd).unwrap_err();
    assert_eq!(
        err.to_string(),
        "an `Fd` serializes only through `xpc::message::serde::to_dictionary`, outside fields that \
         serde buffers"
    );
    assert!(serde_json::to_string(&*endpoint()).is_err());

    let uuid = Uuid::new(UUID);
    assert_eq!(
        serde_json::to_string(&uuid).unwrap(),
        format!("\"{UUID_TEXT}\"")
    );
    let date = Date::from_unix_nanos(-5);
    assert_eq!(serde_json::to_string(&date).unwrap(), "-5");
    assert_eq!(
        serde_json::from_str::<Retained<Uuid>>(&format!("\"{}\"", UUID_TEXT.to_uppercase()))
            .unwrap()
            .as_bytes(),
        &UUID
    );
    assert_eq!(
        serde_json::from_str::<Retained<Date>>("7")
            .unwrap()
            .unix_nanos(),
        7
    );
    assert_eq!(
        serde_json::from_str::<Retained<Date>>("-7")
            .unwrap()
            .unix_nanos(),
        -7
    );

    let err = serde_json::from_str::<Retained<Fd>>("1").unwrap_err();
    assert_eq!(
        err.to_string(),
        "only `xpc::message::serde::from_dictionary` can deserialize a `Retained<Fd>`"
    );
    assert!(serde_json::from_str::<Retained<Endpoint>>("1").is_err());
    assert!(serde_json::from_str::<Retained<Uuid>>("1").is_err());
    assert_eq!(
        serde_json::from_str::<Retained<Date>>("18446744073709551615")
            .unwrap_err()
            .to_string(),
        "invalid value: integer `18446744073709551615`, expected nanoseconds since the Unix epoch \
         at line 1 column 20"
    );

    let number: value::U32Deserializer<value::Error> = 0_u32.into_deserializer();
    let err = Retained::<Fd>::deserialize(number).unwrap_err();
    assert_eq!(
        err.to_string(),
        "only `xpc::message::serde::from_dictionary` can deserialize a `Retained<Fd>`"
    );
}

#[test]
fn serdes_value_deserializers_read_uuids_and_dates() {
    #[derive(Deserialize)]
    struct Row {
        id: Retained<Uuid>,
    }

    let text: value::StrDeserializer<'_, value::Error> = UUID_TEXT.into_deserializer();
    assert_eq!(
        *Retained::<Uuid>::deserialize(text).unwrap().as_bytes(),
        UUID
    );
    let bytes: value::BytesDeserializer<'_, value::Error> = value::BytesDeserializer::new(&UUID);
    assert_eq!(
        *Retained::<Uuid>::deserialize(bytes).unwrap().as_bytes(),
        UUID
    );
    let nanos: value::I64Deserializer<value::Error> = (-5_i64).into_deserializer();
    assert_eq!(
        Retained::<Date>::deserialize(nanos).unwrap().unix_nanos(),
        -5
    );
    let nanos: value::U64Deserializer<value::Error> = 5_u64.into_deserializer();
    assert_eq!(
        Retained::<Date>::deserialize(nanos).unwrap().unix_nanos(),
        5
    );

    let fields = HashMap::from([("id", UUID_TEXT)]);
    let row = Row::deserialize(value::MapDeserializer::<_, value::Error>::new(
        fields.into_iter(),
    ))
    .unwrap();
    assert_eq!(*row.id.as_bytes(), UUID);
}

#[test]
fn typed_fields_report_why_a_form_doesnt_read() {
    assert_eq!(
        read_err::<Retained<Uuid>>(String::new(c"not-a-uuid")),
        "v: invalid value: string \"not-a-uuid\", expected a hyphenated UUID or 16 bytes"
    );
    assert_eq!(
        read_err::<Retained<Date>>(Uint64::new(u64::MAX)),
        "v: invalid value: integer `18446744073709551615`, expected nanoseconds since the Unix \
         epoch"
    );
    let raw = CString::new([0xff; 16]).unwrap();
    assert_eq!(
        read_err::<Retained<Uuid>>(String::new(&raw)),
        "v: expected an XPC `Uuid`, found string"
    );
    assert_eq!(
        *read::<Retained<Uuid>>(Data::new(&UUID)).unwrap().as_bytes(),
        UUID
    );
    assert_eq!(
        read_err::<Retained<Uuid>>(Int64::new(1)),
        "v: expected an XPC `Uuid`, found int64"
    );
    assert_eq!(
        read_err::<Retained<Date>>(String::new(c"1")),
        "v: expected an XPC `Date`, found string"
    );
    let flag: value::BoolDeserializer<value::Error> = true.into_deserializer();
    assert_eq!(
        Retained::<Uuid>::deserialize(flag).unwrap_err().to_string(),
        "invalid type: boolean `true`, expected an XPC `Uuid`"
    );
}

#[derive(Serialize, Deserialize)]
#[serde(rename = "$xpc::private::Fd")]
struct Impostor(u32);

#[derive(Debug, PartialEq, Deserialize)]
#[serde(rename = "$xpc::private::Claim")]
struct ClaimImpostor;

#[test]
fn reserved_names_write_other_types_unchanged() {
    let dict = to_dictionary(&V { v: Impostor(1) }).unwrap();
    assert_eq!(dict.get_as::<u64>(c"v"), Some(1));

    // A slot left offering an object would change serde_json's error to a type mismatch
    assert_eq!(read::<Impostor>(Uint64::new(2)).unwrap().0, 2);
    assert_eq!(read::<ClaimImpostor>(Null::new()).unwrap(), ClaimImpostor);
    for name in [super::CLAIM, "Unit"] {
        let null = super::ValueDeserializer {
            value: ValueRef::Null(&Null::new()),
        };
        let claimed = ::serde::Deserializer::deserialize_unit_struct(null, name, super::Claim);
        assert!(claimed.unwrap().is_none());
    }
    assert_eq!(
        serde_json::from_str::<Retained<Fd>>("1")
            .unwrap_err()
            .to_string(),
        "only `xpc::message::serde::from_dictionary` can deserialize a `Retained<Fd>`"
    );
}

#[test]
fn a_panic_resets_the_slot() {
    struct Panics;

    impl Serialize for Panics {
        fn serialize<S: Serializer>(&self, _: S) -> Result<S::Ok, S::Error> {
            panic!("serialize panicked");
        }
    }

    #[derive(Serialize)]
    #[serde(rename = "$xpc::private::Fd")]
    struct PanickingImpostor(Panics);

    let result = panic::catch_unwind(AssertUnwindSafe(|| {
        to_dictionary(&V {
            v: PanickingImpostor(Panics),
        })
    }));
    assert!(result.is_err());
    assert!(matches!(
        super::SLOT.replace(super::Slot::Idle),
        super::Slot::Idle
    ));
}

#[test]
fn an_unclaimed_object_is_released() {
    use std::{
        io::{self, Read},
        os::unix::net::UnixStream,
    };

    struct PanickingWriter;

    impl io::Write for PanickingWriter {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            panic!("write panicked");
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    // Stages the fd for serde_json, which panics before it can unstage, then reports success
    struct CatchesPanic<'a>(&'a Fd);

    impl Serialize for CatchesPanic<'_> {
        fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            let result = panic::catch_unwind(AssertUnwindSafe(|| {
                serde_json::to_writer(PanickingWriter, self.0)
            }));
            assert!(result.is_err());
            serializer.serialize_unit()
        }
    }

    #[derive(Serialize)]
    #[serde(rename = "$xpc::private::Fd")]
    struct Impostor<'a>(CatchesPanic<'a>);

    let (ours, theirs) = UnixStream::pair().unwrap();
    theirs.set_nonblocking(true).unwrap();
    let fd = Fd::new(ours.as_fd()).unwrap();
    drop(ours);

    let dict = to_dictionary(&V {
        v: Impostor(CatchesPanic(&fd)),
    })
    .unwrap();
    assert!(matches!(dict.get(c"v"), Some(ValueRef::Null(_))));
    drop(fd);
    // End of file means no copy of `ours` is left open
    assert_eq!((&theirs).read(&mut [0]).unwrap(), 0);
}

#[test]
fn an_untaken_claim_is_released() {
    use std::{io::Read, os::unix::net::UnixStream};

    use ::serde::{Deserializer, de::IgnoredAny};

    // Claims the offered object, then drops the answer without taking it
    struct Ignores;

    impl<'de> Deserialize<'de> for Ignores {
        fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
            deserializer
                .deserialize_unit_struct(super::CLAIM, IgnoredAny)
                .map(|_| Self)
        }
    }

    #[derive(Deserialize)]
    #[serde(rename = "$xpc::private::Fd")]
    struct Impostor(Ignores);

    let (ours, theirs) = UnixStream::pair().unwrap();
    theirs.set_nonblocking(true).unwrap();
    let message = single(&*Fd::new(ours.as_fd()).unwrap());
    drop(ours);

    from_dictionary::<V<Impostor>>(&message).unwrap();
    drop(message);
    // End of file means no copy of `ours` is left open
    assert_eq!((&theirs).read(&mut [0]).unwrap(), 0);
}

#[test]
fn a_caught_panic_leaves_the_capture_waiting() {
    use std::io;

    struct PanickingWriter;

    impl io::Write for PanickingWriter {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            panic!("write panicked");
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    // Like a serializer wrapper that also logs each value through serde_json
    struct Logs<'a, T>(&'a T);

    impl<T: Serialize> Serialize for Logs<'_, T> {
        fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            let logged = panic::catch_unwind(AssertUnwindSafe(|| {
                serde_json::to_writer(PanickingWriter, self.0)
            }));
            assert!(logged.is_err());
            self.0.serialize(serializer)
        }
    }

    let fd = dev_null();
    let out = super::ValueSerializer.serialize_newtype_struct(
        <Fd as super::Marked>::MARKER,
        &Logs(&super::Carrier(ValueRef::Fd(&fd))),
    );
    assert!(out.unwrap().unwrap().downcast::<Fd>().is_ok());
    assert!(matches!(
        super::SLOT.replace(super::Slot::Idle),
        super::Slot::Idle
    ));
}

#[test]
fn another_deserializer_cant_take_an_offered_object() {
    use ::serde::{
        Deserializer,
        de::{self, Visitor},
        forward_to_deserialize_any,
    };

    // Reads with serde_json in the middle of each newtype and unit visit
    struct Nosy<T>(T);

    fn snoop() {
        for json in ["null", "1"] {
            assert!(serde_json::from_str::<Retained<Fd>>(json).is_err());
        }
    }

    impl<'de, D: Deserializer<'de>> Deserializer<'de> for Nosy<D> {
        type Error = D::Error;

        fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, D::Error> {
            self.0.deserialize_any(visitor)
        }

        fn deserialize_newtype_struct<V: Visitor<'de>>(
            self,
            name: &'static str,
            visitor: V,
        ) -> Result<V::Value, D::Error> {
            self.0.deserialize_newtype_struct(name, Nosy(visitor))
        }

        fn deserialize_unit_struct<V: Visitor<'de>>(
            self,
            name: &'static str,
            visitor: V,
        ) -> Result<V::Value, D::Error> {
            self.0.deserialize_unit_struct(name, Nosy(visitor))
        }

        forward_to_deserialize_any! {
            bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes byte_buf
            option unit seq tuple tuple_struct map struct enum identifier ignored_any
        }
    }

    impl<'de, V: Visitor<'de>> Visitor<'de> for Nosy<V> {
        type Value = V::Value;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            self.0.expecting(f)
        }

        fn visit_unit<E: de::Error>(self) -> Result<V::Value, E> {
            snoop();
            self.0.visit_unit()
        }

        fn visit_newtype_struct<D: Deserializer<'de>>(
            self,
            deserializer: D,
        ) -> Result<V::Value, D::Error> {
            snoop();
            self.0.visit_newtype_struct(Nosy(deserializer))
        }
    }

    fn nosy<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Retained<Fd>, D::Error> {
        Retained::<Fd>::deserialize(Nosy(deserializer))
    }

    #[derive(Deserialize)]
    struct Message {
        #[serde(deserialize_with = "nosy")]
        v: Retained<Fd>,
    }

    let fd = dev_null();
    let message: Message = from_dictionary(&single(&fd)).unwrap();
    assert!(message.v.dup().is_ok());
}

#[test]
fn a_nested_read_cant_fill_an_outer_claim() {
    use std::cell::Cell;

    use ::serde::{
        Deserializer,
        de::{self, Visitor},
        forward_to_deserialize_any,
    };

    thread_local! {
        static NAME: Cell<&'static str> = const { Cell::new("") };
    }

    // Sends the unit struct name it saw last, and leaves whatever that fills
    struct Filler;

    impl<'de> Deserialize<'de> for Filler {
        fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
            deserializer
                .deserialize_unit_struct(NAME.get(), de::IgnoredAny)
                .map(|_| Self)
        }
    }

    type Filled = V<Filler>;

    // Reads another dictionary with `Filler` before forwarding each unit struct
    struct Nested<T>(T);

    impl<'de, D: Deserializer<'de>> Deserializer<'de> for Nested<D> {
        type Error = D::Error;

        fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, D::Error> {
            self.0.deserialize_any(visitor)
        }

        fn deserialize_newtype_struct<V: Visitor<'de>>(
            self,
            name: &'static str,
            visitor: V,
        ) -> Result<V::Value, D::Error> {
            self.0.deserialize_newtype_struct(name, Nested(visitor))
        }

        fn deserialize_unit_struct<V: Visitor<'de>>(
            self,
            name: &'static str,
            visitor: V,
        ) -> Result<V::Value, D::Error> {
            NAME.set(name);
            from_dictionary::<Filled>(&single(&*Uuid::new([2; 16]))).unwrap();
            self.0.deserialize_unit_struct(name, visitor)
        }

        forward_to_deserialize_any! {
            bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes byte_buf
            option unit seq tuple tuple_struct map struct enum identifier ignored_any
        }
    }

    impl<'de, V: Visitor<'de>> Visitor<'de> for Nested<V> {
        type Value = V::Value;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            self.0.expecting(f)
        }

        fn visit_newtype_struct<D: Deserializer<'de>>(
            self,
            deserializer: D,
        ) -> Result<V::Value, D::Error> {
            self.0.visit_newtype_struct(Nested(deserializer))
        }
    }

    fn nested<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Retained<Uuid>, D::Error> {
        Retained::<Uuid>::deserialize(Nested(deserializer))
    }

    #[derive(Deserialize)]
    struct Message {
        #[serde(deserialize_with = "nested")]
        v: Retained<Uuid>,
    }

    let message: Message = from_dictionary(&single(&*Uuid::new([1; 16]))).unwrap();
    assert_eq!(message.v.as_bytes(), &[1; 16]);
}

#[test]
fn errors_format() {
    let err = read::<u8>(Int64::new(-1)).unwrap_err();
    let debug = format!("{err:?}");
    assert!(debug.contains("path: \"v\""), "{debug}");
    let source: &dyn std::error::Error = &err;
    assert!(source.source().is_none());
    assert_eq!(
        <Error as ::serde::ser::Error>::custom("plain").to_string(),
        "plain"
    );
}

#[test]
fn a_map_value_serialized_without_its_key_is_an_error() {
    use ::serde::ser::SerializeMap;

    struct ValueTwice;

    impl Serialize for ValueTwice {
        fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            let mut map = serializer.serialize_map(None)?;
            map.serialize_key("v")?;
            map.serialize_value(&1)?;
            map.serialize_value(&2)?;
            map.end()
        }
    }

    assert_eq!(
        to_dictionary(&ValueTwice).unwrap_err().to_string(),
        "a map value was serialized before its key"
    );
}

#[test]
fn a_map_value_deserialized_without_its_key_is_an_error() {
    use ::serde::{
        Deserializer,
        de::{IgnoredAny, MapAccess, Visitor},
    };

    struct ValueTwice;

    impl<'de> Visitor<'de> for ValueTwice {
        type Value = ();

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a map")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
            map.next_key::<IgnoredAny>()?;
            map.next_value::<IgnoredAny>()?;
            map.next_value::<IgnoredAny>().map(drop)
        }
    }

    struct ReadsValueTwice;

    impl<'de> Deserialize<'de> for ReadsValueTwice {
        fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
            deserializer.deserialize_map(ValueTwice).map(|()| Self)
        }
    }

    let dict = Dictionary::builder().insert(c"v", 1).build();
    assert_eq!(
        from_dictionary::<ReadsValueTwice>(&dict)
            .err()
            .unwrap()
            .to_string(),
        "a map value was deserialized before its key"
    );
}

#[test]
fn options_that_serde_cant_rebuild_from_a_missing_key_round_trip() {
    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Label(Option<u32>);

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Request {
        label: Label,
        #[serde(default, with = "serde_bytes")]
        payload: Option<Vec<u8>>,
    }

    for request in [
        Request {
            label: Label(None),
            payload: None,
        },
        Request {
            label: Label(Some(7)),
            payload: Some(b"hi".to_vec()),
        },
    ] {
        let dict = to_dictionary(&request).unwrap();
        assert_eq!(from_dictionary::<Request>(&dict).unwrap(), request);
    }

    let dict = to_dictionary(&Request {
        label: Label(None),
        payload: None,
    })
    .unwrap();
    assert!(matches!(dict.get(c"label"), Some(ValueRef::Null(_))));
    assert!(!dict.contains_key(c"payload"));
}

#[test]
fn buffered_fields_cant_carry_xpc_types() {
    #[derive(Serialize, Deserialize)]
    struct Inner {
        fd: Retained<Fd>,
    }

    #[derive(Serialize, Deserialize)]
    struct Flattened {
        #[serde(flatten)]
        inner: Inner,
    }

    #[derive(Serialize)]
    enum Kind {
        Open { fd: Retained<Fd> },
    }

    #[derive(Serialize)]
    struct FlattenedEnum {
        #[serde(flatten)]
        kind: Kind,
    }

    #[derive(Serialize)]
    #[serde(tag = "type")]
    enum Tagged {
        Own { fd: Retained<Fd> },
        Wrap(Kind),
    }

    let dict = to_dictionary(&Flattened {
        inner: Inner { fd: dev_null() },
    })
    .unwrap();
    let err = from_dictionary::<Flattened>(&dict)
        .err()
        .unwrap()
        .to_string();
    assert!(
        err.contains("deserializes only into a `Retained<Fd>`"),
        "{err}"
    );

    let own = to_dictionary(&Tagged::Own { fd: dev_null() }).unwrap();
    assert!(own.get_as::<&Fd>(c"fd").is_some());
    assert!(
        write_err(Tagged::Wrap(Kind::Open { fd: dev_null() }))
            .contains("an `Fd` serializes only through")
    );

    assert_eq!(
        write_err(FlattenedEnum {
            kind: Kind::Open { fd: dev_null() },
        }),
        "v: an `Fd` serializes only through `xpc::message::serde::to_dictionary`, outside fields \
         that serde buffers"
    );
}

#[test]
fn string_like_keys_round_trip() {
    #[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
    struct Name(std::string::String);

    #[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
    enum Color {
        Red,
    }

    let options = BTreeMap::from([(Some("name".to_owned()), 1)]);
    let dict = to_dictionary(&options).unwrap();
    assert_eq!(dict.get_as::<i64>(c"name"), Some(1));
    assert_eq!(
        from_dictionary::<BTreeMap<Option<std::string::String>, i32>>(&dict).unwrap(),
        options
    );

    let colors = BTreeMap::from([(Color::Red, 3)]);
    let dict = to_dictionary(&colors).unwrap();
    assert_eq!(dict.get_as::<i64>(c"Red"), Some(3));
    assert_eq!(
        from_dictionary::<BTreeMap<Color, i32>>(&dict).unwrap(),
        colors
    );

    let names = BTreeMap::from([(Name("name".into()), 2)]);
    let dict = to_dictionary(&names).unwrap();
    assert_eq!(dict.get_as::<i64>(c"name"), Some(2));
    assert_eq!(
        from_dictionary::<BTreeMap<Name, i32>>(&dict).unwrap(),
        names
    );
}

#[test]
fn a_key_written_twice_is_an_error() {
    #[derive(Serialize)]
    struct Message {
        id: i32,
        #[serde(flatten)]
        extra: BTreeMap<std::string::String, i32>,
    }

    let message = Message {
        id: 1,
        extra: BTreeMap::from([("id".to_owned(), 2)]),
    };
    assert_eq!(
        to_dictionary(&message).unwrap_err().to_string(),
        "the key `id` appears twice in one dictionary"
    );
}

#[test]
fn a_flattening_struct_writes_its_none_fields_as_null() {
    #[derive(Serialize)]
    struct Inner {
        b: Option<i32>,
    }

    #[derive(Serialize)]
    struct Outer {
        a: Option<i32>,
        #[serde(flatten)]
        inner: Inner,
    }

    let dict = to_dictionary(&Outer {
        a: None,
        inner: Inner { b: None },
    })
    .unwrap();
    assert!(matches!(dict.get(c"a"), Some(ValueRef::Null(_))));
    assert!(matches!(dict.get(c"b"), Some(ValueRef::Null(_))));
}

#[test]
fn buffered_fields_cant_read_128_bit_integers() {
    #[derive(Debug, Serialize, Deserialize)]
    #[serde(tag = "type")]
    enum Tagged {
        Count { n: i128 },
    }

    #[derive(Debug, Serialize, Deserialize)]
    struct Counts {
        wide: u128,
    }

    #[derive(Debug, Serialize, Deserialize)]
    struct Message {
        #[serde(flatten)]
        counts: Counts,
    }

    let dict = to_dictionary(&Message {
        counts: Counts { wide: 7 },
    })
    .unwrap();
    assert_eq!(dict.get_as::<u64>(c"wide"), Some(7));
    assert_eq!(
        from_dictionary::<Message>(&dict).unwrap_err().to_string(),
        "u128 is not supported"
    );
    assert_eq!(read::<u128>(Uint64::new(7)).unwrap(), 7);

    let dict = to_dictionary(&Tagged::Count { n: -7 }).unwrap();
    assert_eq!(dict.get_as::<i64>(c"n"), Some(-7));
    assert_eq!(
        from_dictionary::<Tagged>(&dict).unwrap_err().to_string(),
        "i128 is not supported"
    );
}

#[test]
fn a_thread_local_destructor_can_serialize_xpc_types() {
    struct Late(std::sync::mpsc::Sender<Result<i64, std::string::String>>);

    impl Drop for Late {
        fn drop(&mut self) {
            let result = to_dictionary(&V {
                v: Date::from_unix_nanos(7),
            })
            .map(|dict| dict.get_as::<&Date>(c"v").map_or(0, Date::unix_nanos))
            .map_err(|e| e.to_string());
            let _ = self.0.send(result);
        }
    }

    thread_local! {
        static LATE: std::cell::RefCell<Option<Late>> = const { std::cell::RefCell::new(None) };
    }

    let (tx, rx) = std::sync::mpsc::channel();
    let handle = std::thread::spawn(move || {
        LATE.with(|late| *late.borrow_mut() = Some(Late(tx)));
        to_dictionary(&V {
            v: Date::from_unix_nanos(1),
        })
        .unwrap();
    });
    assert!(handle.join().is_ok());
    assert_eq!(rx.recv().unwrap(), Ok(7));
}

#[test]
fn byte_fields_read_data_and_strings() {
    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Borrowed<'a> {
        #[serde(with = "serde_bytes")]
        v: &'a [u8],
    }

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Owned {
        #[serde(with = "serde_bytes")]
        v: Vec<u8>,
    }

    let dict = to_dictionary(&Borrowed { v: b"raw" }).unwrap();
    assert_eq!(dict.get_as::<&[u8]>(c"v"), Some(&b"raw"[..]));
    assert_eq!(
        from_dictionary::<Borrowed<'_>>(&dict).unwrap(),
        Borrowed { v: b"raw" }
    );
    assert_eq!(
        from_dictionary::<Owned>(&dict).unwrap(),
        Owned { v: b"raw".to_vec() }
    );

    let string = Dictionary::builder().insert(c"v", c"raw").build();
    assert_eq!(
        from_dictionary::<Borrowed<'_>>(&string).unwrap(),
        Borrowed { v: b"raw" }
    );
    assert_eq!(
        from_dictionary::<Owned>(&string).unwrap(),
        Owned { v: b"raw".to_vec() }
    );
    assert_eq!(
        read::<std::ffi::CString>(crate::message::String::new(c"raw")).unwrap(),
        c"raw"
    );
    let written = to_dictionary(&V {
        v: std::ffi::CString::from(c"raw"),
    })
    .unwrap();
    assert_eq!(written.get_as::<&[u8]>(c"v"), Some(&b"raw"[..]));
}

#[test]
fn other_enum_representations_round_trip() {
    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    #[serde(tag = "type")]
    enum Internal {
        Line { len: u64 },
        Point,
    }

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    #[serde(tag = "t", content = "c")]
    enum Adjacent {
        Line { len: u64 },
        Pair(u64, u64),
        Point,
    }

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    #[serde(untagged)]
    enum Untagged {
        Named { n: u64 },
        Text { text: std::string::String },
    }

    let line = to_dictionary(&Internal::Line { len: 3 }).unwrap();
    assert_eq!(line.get_as::<&CStr>(c"type"), Some(c"Line"));
    assert_eq!(line.get_as::<u64>(c"len"), Some(3));
    let point = to_dictionary(&Internal::Point).unwrap();
    assert_eq!(point.get_as::<&CStr>(c"type"), Some(c"Point"));
    for value in [Internal::Line { len: 3 }, Internal::Point] {
        let dict = to_dictionary(&value).unwrap();
        assert_eq!(from_dictionary::<Internal>(&dict).unwrap(), value);
    }

    let line = to_dictionary(&Adjacent::Line { len: 3 }).unwrap();
    assert_eq!(line.get_as::<&CStr>(c"t"), Some(c"Line"));
    assert_eq!(
        line.get_as::<&Dictionary>(c"c")
            .unwrap()
            .get_as::<u64>(c"len"),
        Some(3)
    );
    let pair = to_dictionary(&Adjacent::Pair(1, 2)).unwrap();
    assert_eq!(pair.get_as::<&Array>(c"c").unwrap().len(), 2);
    let point = to_dictionary(&Adjacent::Point).unwrap();
    assert_eq!(point.get_as::<&CStr>(c"t"), Some(c"Point"));
    assert!(!point.contains_key(c"c"));
    for value in [
        Adjacent::Line { len: 3 },
        Adjacent::Pair(1, 2),
        Adjacent::Point,
    ] {
        let dict = to_dictionary(&value).unwrap();
        assert_eq!(from_dictionary::<Adjacent>(&dict).unwrap(), value);
    }

    let named = to_dictionary(&Untagged::Named { n: 7 }).unwrap();
    assert_eq!(named.get_as::<u64>(c"n"), Some(7));
    for value in [
        Untagged::Named { n: 7 },
        Untagged::Text { text: "a".into() },
    ] {
        let dict = to_dictionary(&value).unwrap();
        assert_eq!(from_dictionary::<Untagged>(&dict).unwrap(), value);
    }
}

#[test]
fn buffered_enums_cant_read_xpc_types() {
    #[derive(Serialize, Deserialize)]
    #[serde(untagged)]
    enum Untagged {
        Open { fd: Retained<Fd> },
    }

    #[derive(Serialize, Deserialize)]
    #[serde(tag = "type")]
    enum Internal {
        Open { fd: Retained<Fd> },
    }

    #[derive(Serialize, Deserialize)]
    #[serde(tag = "t", content = "c")]
    enum TagT {
        Open { fd: Retained<Fd> },
    }

    #[derive(Serialize, Deserialize)]
    #[serde(tag = "c", content = "t")]
    enum TagC {
        Open { fd: Retained<Fd> },
    }

    const UNSUPPORTED: &str = "an XPC fd deserializes only into a `Retained<Fd>` that serde \
                               doesn't buffer, so not under `#[serde(flatten)]` or in an \
                               untagged, internally tagged or adjacently tagged enum";

    let dict = to_dictionary(&Untagged::Open { fd: dev_null() }).unwrap();
    assert!(dict.get_as::<&Fd>(c"fd").is_some());
    let err = from_dictionary::<Untagged>(&dict)
        .err()
        .unwrap()
        .to_string();
    assert!(err.ends_with(UNSUPPORTED), "{err}");

    let dict = to_dictionary(&Internal::Open { fd: dev_null() }).unwrap();
    assert!(dict.get_as::<&Fd>(c"fd").is_some());
    let err = from_dictionary::<Internal>(&dict)
        .err()
        .unwrap()
        .to_string();
    assert!(err.ends_with(UNSUPPORTED), "{err}");

    // Serde buffers an adjacently tagged enum's content only when it reads the content key
    // first, and libxpc decides the order without documenting it, so each read is checked
    // against its own dictionary's first key.
    let t_dict = to_dictionary(&TagT::Open { fd: dev_null() }).unwrap();
    let c_dict = to_dictionary(&TagC::Open { fd: dev_null() }).unwrap();
    for (dict, tag, read) in [
        (&t_dict, c"t", from_dictionary::<TagT>(&t_dict).map(drop)),
        (&c_dict, c"c", from_dictionary::<TagC>(&c_dict).map(drop)),
    ] {
        let tag_first = dict.iter().next().unwrap().0 == tag;
        match read {
            Ok(()) => assert!(tag_first),
            Err(err) => {
                assert!(!tag_first);
                let err = err.to_string();
                assert!(err.ends_with(UNSUPPORTED), "{err}");
            }
        }
    }
}

#[test]
fn an_untagged_variant_serializes_only_when_its_content_is_a_dictionary() {
    #[derive(Serialize)]
    #[serde(untagged)]
    enum Count {
        Wide(u64),
        Named { n: u64 },
    }

    assert!(to_dictionary(&Count::Wide(7)).is_err());
    let dict = to_dictionary(&Count::Named { n: 7 }).unwrap();
    assert_eq!(dict.get_as::<u64>(c"n"), Some(7));
}

#[test]
fn only_this_serializer_claims_an_xpc_object() {
    use ::serde::Serializer;

    use super::{Carrier, Marked};

    // Serializes the `Carrier` to JSON and to a nested dictionary first, as a teeing wrapper
    // would, then to the real serializer
    struct Tee<'a>(&'a Fd);

    impl Serialize for Tee<'_> {
        fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            assert_eq!(
                to_dictionary(&V {
                    v: Carrier(ValueRef::Fd(self.0))
                })
                .unwrap_err()
                .to_string(),
                "v: an `Fd` serializes only through `xpc::message::serde::to_dictionary`, outside \
                 fields that serde buffers"
            );
            let json = serde_json::to_string(&Carrier(ValueRef::Fd(self.0))).unwrap_err();
            assert_eq!(
                json.to_string(),
                "another serializer met an XPC object meant for \
                 `xpc::message::serde::to_dictionary`"
            );
            Carrier(ValueRef::Fd(self.0)).serialize(serializer)
        }
    }

    struct Wrapped(Retained<Fd>);

    impl Serialize for Wrapped {
        fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            serializer.serialize_newtype_struct(<Fd as Marked>::MARKER, &Tee(&self.0))
        }
    }

    #[derive(Serialize)]
    #[serde(rename = "$xpc::private::Carrier")]
    struct Impostor;

    let dict = to_dictionary(&V {
        v: Wrapped(dev_null()),
    })
    .unwrap();
    assert!(matches!(dict.get(c"v"), Some(ValueRef::Fd(_))));
    assert_eq!(
        to_dictionary(&V { v: Impostor }).unwrap_err().to_string(),
        "v: only this crate's XPC types can use a `$xpc::private` name"
    );
}

#[test]
fn conversions_match_serde_json() {
    #[derive(Debug, PartialEq, Deserialize)]
    struct Size {
        w: u32,
        h: u32,
    }

    #[derive(Debug, PartialEq, Deserialize)]
    enum Shape {
        Rect { w: u32, h: u32 },
    }

    #[derive(Debug, PartialEq, Deserialize)]
    struct Owned {
        #[serde(with = "serde_bytes")]
        v: Vec<u8>,
    }

    fn json<T: DeserializeOwned>(text: &str) -> T {
        serde_json::from_str(text).unwrap()
    }

    assert_eq!(
        read::<f64>(Int64::new((1 << 53) + 1)).unwrap(),
        json::<f64>("9007199254740993")
    );
    assert_eq!(
        read::<f64>(Uint64::new(u64::MAX)).unwrap(),
        json::<f64>(&u64::MAX.to_string())
    );
    assert_eq!(
        read::<f32>(Uint64::new((1 << 24) + 1)).unwrap(),
        json::<f32>("16777217")
    );
    assert_eq!(
        read::<f32>(Double::new(f64::MAX)).unwrap(),
        json::<f32>(&format!("{:e}", f64::MAX))
    );

    let array = Array::builder().push(3_u64).push(4_u64).build();
    assert_eq!(read::<Size>(&array).unwrap(), json::<Size>("[3, 4]"));
    let variant = Dictionary::builder().insert(c"Rect", &array).build();
    assert_eq!(
        read::<Shape>(variant).unwrap(),
        json::<Shape>(r#"{"Rect": [3, 4]}"#)
    );

    assert_eq!(
        read::<std::string::String>(Data::new(b"resize")).unwrap(),
        "resize"
    );
    let numbers = single(Array::builder().push(1_u64).build());
    assert_eq!(
        from_dictionary::<Owned>(&numbers).unwrap(),
        json::<Owned>(r#"{"v": [1]}"#)
    );
}

#[test]
fn untyped_values_pass_through_this_modules_functions() {
    #[derive(Serialize, Deserialize)]
    struct Message {
        extra: Value,
    }

    let dict = Dictionary::builder()
        .insert(c"fd", dev_null())
        .insert(c"small", 5_u64)
        .build();
    let value = from_dictionary::<Value>(&dict).unwrap();
    let Value::Dictionary(read) = &value else {
        panic!("expected a dictionary, found {value:?}");
    };
    assert!(std::ptr::eq(read.as_object(), dict.as_object()));
    let written = to_dictionary(&value).unwrap();
    assert!(std::ptr::eq(written.as_object(), dict.as_object()));

    let message = to_dictionary(&Message {
        extra: Uint64::new(5).into(),
    })
    .unwrap();
    assert!(matches!(message.get(c"extra"), Some(ValueRef::Uint64(_))));
    let read = from_dictionary::<Message>(&message).unwrap();
    assert!(matches!(read.extra, Value::Uint64(_)));
}

#[test]
fn untyped_values_keep_types_without_a_variant() {
    #[derive(Serialize, Deserialize)]
    struct Message {
        extra: Value,
    }

    let other = unwrapped();
    let message = to_dictionary(&Message {
        extra: Value::from(other.clone()),
    })
    .unwrap();
    let Some(ValueRef::Other(written)) = message.get(c"extra") else {
        panic!(
            "expected the object itself, found {:?}",
            message.get(c"extra")
        );
    };
    assert_eq!(written.as_ptr(), other.as_ptr());

    let read = from_dictionary::<Message>(&message).unwrap();
    let Value::Other(read) = read.extra else {
        panic!("expected the object itself, found {:?}", read.extra);
    };
    assert_eq!(read.as_ptr(), other.as_ptr());
}

#[test]
fn untyped_values_serialize_to_their_serde_forms() {
    use serde_json::json;

    let list = Array::builder().push(-1).push(Null::new()).build();
    let dict = Dictionary::builder()
        .insert(c"bool", true)
        .insert(c"int", -2)
        .insert(c"uint", u64::MAX)
        .insert(c"double", 1.5)
        .insert(c"string", c"text")
        .insert(c"data", [1, 2])
        .insert(c"null", Null::new())
        .insert(c"list", &list)
        .insert(c"uuid", Uuid::new(UUID))
        .insert(c"date", Date::from_unix_nanos(9))
        .build();
    assert_eq!(
        serde_json::to_value(&dict).unwrap(),
        json!({
            "bool": true,
            "int": -2,
            "uint": u64::MAX,
            "double": 1.5,
            "string": "text",
            "data": [1, 2],
            "null": null,
            "list": [-1, null],
            "uuid": UUID_TEXT,
            "date": 9,
        })
    );
    assert_eq!(serde_json::to_value(&list).unwrap(), json!([-1, null]));
    assert_eq!(
        serde_json::to_value(Value::from(Int64::new(3))).unwrap(),
        json!(3)
    );

    let err = |value: Value| serde_json::to_value(value).unwrap_err().to_string();
    assert_eq!(
        err(dev_null().into()),
        "an `Fd` serializes only through `xpc::message::serde::to_dictionary`, outside fields that \
         serde buffers"
    );
    assert_eq!(
        err(endpoint().into()),
        "an `Endpoint` serializes only through `xpc::message::serde::to_dictionary`, outside \
         fields that serde buffers"
    );
    assert_eq!(err(unwrapped().into()), "an XPC error has no serde form");
    assert!(err(String::new(c"\xff").into()).starts_with("a string isn't UTF-8"));
    let key = Dictionary::builder().insert(c"\xff", true).build();
    assert!(err(key.into()).starts_with("a string isn't UTF-8"));
}

#[test]
fn untyped_values_read_from_other_formats() {
    let value: Value = serde_json::from_str(
        r#"{
            "small": 5,
            "edge": 9223372036854775807,
            "over": 9223372036854775808,
            "big": 18446744073709551615,
            "negative": -5,
            "float": 0.5,
            "text": "x",
            "flag": true,
            "none": null,
            "list": [1, "two"],
            "map": { "k": 1 }
        }"#,
    )
    .unwrap();
    let Value::Dictionary(dict) = value else {
        panic!("expected a dictionary, found {value:?}");
    };
    assert_eq!(dict.get_as::<i64>(c"small"), Some(5));
    assert_eq!(dict.get_as::<i64>(c"edge"), Some(i64::MAX));
    assert_eq!(dict.get_as::<u64>(c"over"), Some(1 << 63));
    assert_eq!(dict.get_as::<u64>(c"big"), Some(u64::MAX));
    assert_eq!(dict.get_as::<i64>(c"negative"), Some(-5));
    assert_eq!(dict.get_as::<f64>(c"float"), Some(0.5));
    assert_eq!(dict.get_as::<&CStr>(c"text"), Some(c"x"));
    assert_eq!(dict.get_as::<bool>(c"flag"), Some(true));
    assert!(matches!(dict.get(c"none"), Some(ValueRef::Null(_))));
    let list = dict.get_as::<&Array>(c"list").unwrap();
    assert_eq!(list.get_as::<i64>(0), Some(1));
    assert_eq!(list.get_as::<&CStr>(1), Some(c"two"));
    assert_eq!(
        dict.get_as::<&Dictionary>(c"map")
            .unwrap()
            .get_as::<i64>(c"k"),
        Some(1)
    );

    let err = |json: &str| serde_json::from_str::<Value>(json).unwrap_err().to_string();
    assert!(err(r#""a\u0000""#).starts_with("a string can't contain a nul"));
    assert!(err(r#"["a\u0000"]"#).starts_with("a string can't contain a nul"));
    assert!(err(r#"{"a\u0000": 1}"#).starts_with("a key can't contain a nul"));
    assert!(err(r#"{"a": "\u0000"}"#).starts_with("a string can't contain a nul"));

    let bytes = value::BytesDeserializer::<value::Error>::new(b"ab");
    assert!(matches!(Value::deserialize(bytes).unwrap(), Value::Data(d) if d.as_slice() == b"ab"));
    assert!(matches!(
        ValueVisitor.visit_none::<Error>().unwrap(),
        Value::Null(_)
    ));
    let some = ValueVisitor
        .visit_some(&mut serde_json::Deserializer::from_str("2"))
        .unwrap();
    assert!(matches!(some, Value::Int64(_)));
    assert_eq!(
        ValueVisitor.visit_i128::<Error>(1).unwrap_err().to_string(),
        "invalid type: integer `1` as i128, expected an XPC value"
    );
}

#[test]
fn round_trips_through_other_formats_keep_what_the_format_keeps() {
    #[derive(Deserialize)]
    struct Typed {
        id: Retained<Uuid>,
        at: Retained<Date>,
    }

    let dict = Dictionary::builder()
        .insert(c"count", 42_u64)
        .insert(c"blob", b"\x01\x02")
        .insert(c"id", Uuid::new(UUID))
        .insert(c"at", Date::from_unix_nanos(9))
        .build();

    let json: Value = serde_json::from_str(&serde_json::to_string(&*dict).unwrap()).unwrap();
    let Value::Dictionary(json) = json else {
        panic!("expected a dictionary");
    };
    assert_eq!(json.get_as::<i64>(c"count"), Some(42));
    let blob = json.get_as::<&Array>(c"blob").unwrap();
    assert_eq!(
        (blob.get_as::<i64>(0), blob.get_as::<i64>(1)),
        (Some(1), Some(2))
    );
    assert_eq!(
        json.get_as::<&CStr>(c"id"),
        Some(c"6f1c0a52-9b3e-4d1f-8a7c-2e5b9d0c4f61")
    );
    assert_eq!(json.get_as::<i64>(c"at"), Some(9));

    let cbor_value: Value = ciborium::from_reader(&cbor(&*dict)[..]).unwrap();
    let Value::Dictionary(cbor_dict) = cbor_value else {
        panic!("expected a dictionary");
    };
    assert_eq!(cbor_dict.get_as::<i64>(c"count"), Some(42));
    assert_eq!(cbor_dict.get_as::<&[u8]>(c"blob"), Some(&b"\x01\x02"[..]));
    assert_eq!(cbor_dict.get_as::<&[u8]>(c"id"), Some(&UUID[..]));
    assert_eq!(cbor_dict.get_as::<i64>(c"at"), Some(9));

    let typed: Typed = ciborium::from_reader(&cbor(&*dict)[..]).unwrap();
    assert_eq!(*typed.id.as_bytes(), UUID);
    assert_eq!(typed.at.unix_nanos(), 9);
}

#[test]
fn untyped_maps_from_other_formats_check_their_keys() {
    #[derive(Debug, Deserialize)]
    #[serde(untagged)]
    enum Buffered {
        Value(Value),
    }

    let value: Value = serde_json::from_str(r#"{"a": 1, "a": 2}"#).unwrap();
    let Value::Dictionary(dict) = value else {
        panic!("expected a dictionary");
    };
    assert_eq!(dict.get_as::<i64>(c"a"), Some(2));
    assert_eq!(dict.len(), 1);

    let numbered = cbor(&BTreeMap::from([(1, 2)]));
    let err = ciborium::from_reader::<Value, _>(&numbered[..]).unwrap_err();
    assert!(
        err.to_string().contains("invalid type: integer `1`"),
        "{err:?}"
    );

    // Serde buffers an untagged enum's input, and hands a byte-string key over as bytes
    let byte_key = [0xa1, 0x41, b'a', 0x01];
    let err = ciborium::from_reader::<Buffered, _>(&byte_key[..]).unwrap_err();
    assert!(
        err.to_string().contains("did not match any variant"),
        "{err}"
    );
    let err = ciborium::from_reader::<Value, _>(&byte_key[..]).unwrap_err();
    assert!(err.to_string().contains("invalid type: bytes"), "{err:?}");

    let text_key = [0xa1, 0x61, b'a', 0x01];
    let Buffered::Value(Value::Dictionary(dict)) = ciborium::from_reader(&text_key[..]).unwrap()
    else {
        panic!("expected a dictionary");
    };
    assert_eq!(dict.get_as::<i64>(c"a"), Some(1));
}

#[test]
fn values_read_their_serde_forms_without_an_offer() {
    let text = String::new(&CString::new(UUID_TEXT).unwrap());
    let uuid = ObjectVisitor::<Uuid>(PhantomData)
        .visit_newtype_struct(ValueDeserializer {
            value: ValueRef::String(&text),
        })
        .unwrap();
    assert_eq!(uuid.as_bytes(), &UUID);

    let nanos = Int64::new(3);
    let date = ObjectVisitor::<Date>(PhantomData)
        .visit_newtype_struct(ValueDeserializer {
            value: ValueRef::Int64(&nanos),
        })
        .unwrap();
    assert_eq!(date.unix_nanos(), 3);

    let fd = ObjectVisitor::<Fd>(PhantomData)
        .visit_newtype_struct(ValueDeserializer {
            value: ValueRef::Int64(&nanos),
        })
        .unwrap_err();
    assert_eq!(
        fd.to_string(),
        "only `xpc::message::serde::from_dictionary` can deserialize a `Retained<Fd>`"
    );
    let endpoint = ObjectVisitor::<Endpoint>(PhantomData)
        .visit_newtype_struct(ValueDeserializer {
            value: ValueRef::Int64(&nanos),
        })
        .unwrap_err();
    assert_eq!(
        endpoint.to_string(),
        "only `xpc::message::serde::from_dictionary` can deserialize a `Retained<Endpoint>`"
    );

    let value = ValueVisitor
        .visit_newtype_struct(ValueDeserializer {
            value: ValueRef::Int64(&nanos),
        })
        .unwrap();
    assert!(matches!(value, Value::Int64(_)));
}

#[test]
fn uuids_convert_to_and_from_text_and_bytes() {
    assert_eq!(Uuid::new(UUID).to_string(), UUID_TEXT);

    let uuid = |text: &str| {
        let text = String::new(&CString::new(text).unwrap());
        deserialize_uuid(
            ValueDeserializer {
                value: ValueRef::String(&text),
            },
            true,
        )
        .map(|uuid| *uuid.as_bytes())
    };
    assert_eq!(uuid(UUID_TEXT).unwrap(), UUID);
    assert_eq!(uuid(&UUID_TEXT.to_uppercase()).unwrap(), UUID);
    assert_eq!(
        uuid("00000000-0000-0000-0000-000000000000").unwrap(),
        [0; 16]
    );
    for bad in [
        "6f1c0a52-9b3e-4d1f-8a7c-2e5b9d0c4f6",
        "6f1c0a52x9b3e-4d1f-8a7c-2e5b9d0c4f61",
        "6f1c0a52-9b3e-4d1f-8a7c-2e5b9d0c4f6g",
        "6f1c0a52-9b3e-4d1f-8a7c-2e5b9d0c4f-1",
        "gf1c0a52-9b3e-4d1f-8a7c-2e5b9d0c4f61",
        "6f1c0a52-9b3e-4d1f-8a7c-2e5b9d0c-f-1",
    ] {
        assert_eq!(
            uuid(bad).unwrap_err().to_string(),
            format!("invalid value: string \"{bad}\", expected a hyphenated UUID or 16 bytes")
        );
    }

    let bytes = |data: &[u8]| {
        let data = Data::new(data);
        deserialize_uuid(
            ValueDeserializer {
                value: ValueRef::Data(&data),
            },
            false,
        )
        .map(|uuid| *uuid.as_bytes())
    };
    assert_eq!(bytes(&UUID).unwrap(), UUID);
    assert_eq!(
        bytes(&UUID[..15]).unwrap_err().to_string(),
        "invalid length 15, expected a hyphenated UUID or 16 bytes"
    );

    let ascii = Data::new(b"0123456789abcdef");
    let ascii = uuid_from_other(ValueRef::Data(&ascii)).unwrap().unwrap();
    assert_eq!(ascii.as_bytes(), b"0123456789abcdef");

    let compact = serialize_uuid(&Uuid::new(UUID), ValueSerializer, false)
        .unwrap()
        .unwrap();
    assert!(matches!(ValueRef::from(&*compact), ValueRef::Data(d) if d.as_slice() == UUID));
    let readable = serialize_uuid(&Uuid::new(UUID), ValueSerializer, true)
        .unwrap()
        .unwrap();
    assert!(
        matches!(ValueRef::from(&*readable), ValueRef::String(s) if s.as_bytes() == UUID_TEXT.as_bytes())
    );

    let compact = cbor(&*Uuid::new(UUID));
    assert_eq!(
        ciborium::from_reader::<ciborium::Value, _>(&compact[..]).unwrap(),
        ciborium::Value::Bytes(UUID.to_vec())
    );
    let read: Retained<Uuid> = ciborium::from_reader(&compact[..]).unwrap();
    assert_eq!(*read.as_bytes(), UUID);
    assert_eq!(
        serde_json::to_string(&*Uuid::new(UUID)).unwrap(),
        format!("\"{UUID_TEXT}\"")
    );
}

#[test]
fn buffered_uuids_and_dates_travel_in_their_serde_forms() {
    #[derive(Serialize, Deserialize)]
    struct Stamp {
        id: Retained<Uuid>,
        at: Retained<Date>,
    }

    #[derive(Serialize, Deserialize)]
    struct Flattened {
        #[serde(flatten)]
        stamp: Stamp,
    }

    #[derive(Serialize)]
    enum Event {
        Stamped {
            id: Retained<Uuid>,
            at: Retained<Date>,
        },
    }

    #[derive(Serialize)]
    struct FlattenedEnum {
        #[serde(flatten)]
        event: Event,
    }

    let dict = to_dictionary(&Flattened {
        stamp: Stamp {
            id: Uuid::new(UUID),
            at: Date::from_unix_nanos(9),
        },
    })
    .unwrap();
    assert!(matches!(dict.get(c"id"), Some(ValueRef::Uuid(_))));
    let read = from_dictionary::<Flattened>(&dict).unwrap();
    assert_eq!(read.stamp.id.as_bytes(), &UUID);
    assert_eq!(read.stamp.at.unix_nanos(), 9);

    let dict = to_dictionary(&FlattenedEnum {
        event: Event::Stamped {
            id: Uuid::new(UUID),
            at: Date::from_unix_nanos(9),
        },
    })
    .unwrap();
    let stamped = dict.get_as::<&Dictionary>(c"Stamped").unwrap();
    assert_eq!(
        stamped.get_as::<&CStr>(c"id"),
        Some(c"6f1c0a52-9b3e-4d1f-8a7c-2e5b9d0c4f61")
    );
    assert_eq!(stamped.get_as::<i64>(c"at"), Some(9));

    // A direct field reads the serde form too, as a buffered one does
    let read = from_dictionary::<Stamp>(stamped).unwrap();
    assert_eq!(read.id.as_bytes(), &UUID);
    assert_eq!(read.at.unix_nanos(), 9);
    assert_eq!(
        read_err::<Retained<Uuid>>(Int64::new(1)),
        "v: expected an XPC `Uuid`, found int64"
    );
}

#[test]
fn flattened_untyped_values_keep_their_childrens_types() {
    #[derive(Serialize, Deserialize)]
    struct Request {
        op: std::string::String,
        #[serde(flatten)]
        extra: Value,
    }

    let extra = Dictionary::builder()
        .insert(c"id", Uuid::new(UUID))
        .insert(c"at", Date::from_unix_nanos(9))
        .insert(c"fd", dev_null())
        .insert(c"list", Array::builder().push(Uuid::new(UUID)).build())
        .build();
    let dict = to_dictionary(&Request {
        op: "open".into(),
        extra: extra.into(),
    })
    .unwrap();
    assert!(matches!(dict.get(c"id"), Some(ValueRef::Uuid(_))));
    assert!(matches!(dict.get(c"at"), Some(ValueRef::Date(_))));
    assert!(matches!(dict.get(c"fd"), Some(ValueRef::Fd(_))));
    let list = dict.get_as::<&Array>(c"list").unwrap();
    assert!(matches!(list.get(0), Some(ValueRef::Uuid(_))));

    // Serde buffers a flattened field on the way in, where it can't hold an fd
    let with_fd = Dictionary::builder()
        .insert(c"op", c"open")
        .insert(c"fd", dev_null())
        .build();
    let err = from_dictionary::<Request>(&with_fd)
        .err()
        .unwrap()
        .to_string();
    assert!(
        err.contains("deserializes only into a `Retained<Fd>`"),
        "{err}"
    );

    let odd_key = Dictionary::builder().insert(c"\xff", true).build();
    let err = to_dictionary(&Request {
        op: "open".into(),
        extra: odd_key.into(),
    })
    .err()
    .unwrap();
    assert!(err.to_string().contains("isn't UTF-8"), "{err}");

    let plain = Dictionary::builder()
        .insert(c"op", c"open")
        .insert(c"id", Uuid::new(UUID))
        .build();
    let read = from_dictionary::<Request>(&plain).unwrap();
    let Value::Dictionary(extra) = read.extra else {
        panic!("expected a dictionary");
    };
    assert_eq!(
        extra.get_as::<&CStr>(c"id"),
        Some(c"6f1c0a52-9b3e-4d1f-8a7c-2e5b9d0c4f61")
    );
}

#[test]
fn buffered_enum_variants_read_values_in_their_serde_forms() {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Message {
        Stamp { id: Value, at: Value },
    }

    let dict = Dictionary::builder()
        .insert(c"id", Uuid::new(UUID))
        .insert(c"at", Date::from_unix_nanos(9))
        .build();
    let Message::Stamp { id, at } = from_dictionary(&dict).unwrap();
    assert!(matches!(id, Value::String(s) if s.as_bytes() == UUID_TEXT.as_bytes()));
    assert!(matches!(at, Value::Int64(n) if n.value() == 9));

    let with_fd = Dictionary::builder()
        .insert(c"id", dev_null())
        .insert(c"at", Date::from_unix_nanos(9))
        .build();
    let err = from_dictionary::<Message>(&with_fd)
        .err()
        .unwrap()
        .to_string();
    assert!(
        err.contains("deserializes only into a `Retained<Fd>`"),
        "{err}"
    );
}
