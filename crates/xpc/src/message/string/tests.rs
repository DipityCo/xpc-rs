use super::String;

#[test]
#[expect(
    clippy::undocumented_unsafe_blocks,
    reason = "tests call unsafe internals on inputs they build"
)]
fn a_null_pointer_is_an_empty_string() {
    assert_eq!(unsafe { String::ptr_to_c_str(std::ptr::null()) }, c"");
}
