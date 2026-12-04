use libxpc_sys::xpc_string_create_with_format;

use super::String;
use crate::rc::Retained;

#[test]
#[expect(
    clippy::undocumented_unsafe_blocks,
    reason = "tests call unsafe internals on inputs they build"
)]
fn a_null_pointer_is_an_empty_string() {
    assert_eq!(unsafe { String::ptr_to_c_str(std::ptr::null()) }, c"");
}

/// Returns an XPC string with a nul between `a` and `b`, which `String::new` can't make.
fn with_inner_nul() -> Retained<String> {
    // SAFETY: The format takes one `int`, and libxpc returns a new string with one retain
    unsafe { Retained::from_raw(xpc_string_create_with_format(c"a%cb".as_ptr(), 0).cast()) }
}

#[test]
fn to_str_checks_utf8() {
    assert_eq!(String::new(c"héllo").to_str(), Ok("héllo"));
    assert!(String::new(c"\xff").to_str().is_err());
}

#[test]
fn to_c_str_ends_at_the_first_nul() {
    assert_eq!(String::new(c"hello").to_c_str(), c"hello");
    let inner = with_inner_nul();
    assert_eq!(inner.as_bytes(), b"a\0b");
    assert_eq!(inner.to_c_str(), c"a");
}

#[test]
fn display_replaces_invalid_utf8() {
    let hello = String::new(c"hello");
    assert_eq!(format!("{hello}|{hello:>7}"), "hello|  hello");
    assert_eq!(String::new(c"a\xffb").to_string(), "a\u{fffd}b");
}
