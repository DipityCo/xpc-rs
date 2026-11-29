use std::{
    fs::File,
    io::{Read, Seek, Write},
    os::fd::{AsFd, AsRawFd},
};

use super::Fd;
use crate::tests::{in_child, run_in_child};

#[test]
fn dup_shares_the_open_file() {
    let path = std::env::temp_dir().join(format!("xpc-rs-fd-{}", std::process::id()));
    let mut file = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(true)
        .open(&path)
        .unwrap();
    file.write_all(b"hello").unwrap();

    let boxed = Fd::new(file.as_fd()).unwrap();
    drop(file);
    let first = boxed.dup().unwrap();
    let second = boxed.dup().unwrap();
    assert_ne!(first.as_raw_fd(), second.as_raw_fd());
    assert!(close_on_exec(first.as_raw_fd()));

    let mut reopened = File::from(first);
    reopened.rewind().unwrap();
    let mut contents = String::new();
    reopened.read_to_string(&mut contents).unwrap();
    assert_eq!(contents, "hello");
    std::fs::remove_file(path).unwrap();
}

#[expect(
    clippy::undocumented_unsafe_blocks,
    reason = "tests call unsafe internals on inputs they build"
)]
fn close_on_exec(fd: std::ffi::c_int) -> bool {
    const F_GETFD: std::ffi::c_int = 1;
    const FD_CLOEXEC: std::ffi::c_int = 1;

    unsafe extern "C" {
        fn fcntl(fd: std::ffi::c_int, cmd: std::ffi::c_int, ...) -> std::ffi::c_int;
    }

    unsafe { fcntl(fd, F_GETFD) & FD_CLOEXEC != 0 }
}

#[test]
#[expect(
    clippy::undocumented_unsafe_blocks,
    reason = "tests call unsafe internals on inputs they build"
)]
fn dup_reports_the_os_error() {
    use std::ffi::c_int;

    #[repr(C)]
    struct Rlimit {
        current: u64,
        max: u64,
    }

    const RLIMIT_NOFILE: c_int = 8;
    const EMFILE: i32 = 24;

    unsafe extern "C" {
        fn getrlimit(resource: c_int, limit: *mut Rlimit) -> c_int;
        fn setrlimit(resource: c_int, limit: *const Rlimit) -> c_int;
    }

    if !in_child() {
        assert!(run_in_child("message::fd::tests::dup_reports_the_os_error").success());
        return;
    }

    let file = File::open("/dev/null").unwrap();
    let fd = Fd::new(file.as_fd()).unwrap();

    // Every descriptor below the lowest free one is taken, so a limit there leaves none free
    let lowest_free = File::open("/dev/null").unwrap().as_raw_fd();
    let mut limit = Rlimit { current: 0, max: 0 };
    assert_eq!(unsafe { getrlimit(RLIMIT_NOFILE, &raw mut limit) }, 0);
    limit.current = u64::try_from(lowest_free).unwrap();
    assert_eq!(unsafe { setrlimit(RLIMIT_NOFILE, &raw const limit) }, 0);

    assert_eq!(fd.dup().unwrap_err().raw_os_error(), Some(EMFILE));
}

#[test]
#[expect(
    clippy::undocumented_unsafe_blocks,
    reason = "tests call unsafe internals on inputs they build"
)]
fn unsendable_descriptors_report_einval() {
    use std::os::fd::{FromRawFd, OwnedFd};

    unsafe extern "C" {
        fn kqueue() -> std::ffi::c_int;
    }

    let kq = unsafe { OwnedFd::from_raw_fd(kqueue()) };
    let err = Fd::new(kq.as_fd()).unwrap_err();
    assert_eq!(err.raw_os_error(), Some(22));
}
