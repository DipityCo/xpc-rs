use std::{
    env,
    os::unix::process::ExitStatusExt,
    process::{Command, ExitStatus},
};

pub(crate) const SIGABRT: i32 = 6;

const CHILD: &str = "XPC_RS_TEST_CHILD";

/// True in the child process that [`run_in_child`] starts.
pub(crate) fn in_child() -> bool {
    env::var_os(CHILD).is_some()
}

/// Runs the test named `test` alone in a child process. The test checks [`in_child`] to tell
/// which side it is on.
pub(crate) fn run_in_child(test: &str) -> ExitStatus {
    let child = Command::new(env::current_exe().unwrap())
        .args(["--exact", test])
        .env(CHILD, "1")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&child.stderr);
    // A panic that reaches the unwinder uncaught also ends in `SIGABRT`, without any guard running
    assert!(!stderr.contains("failed to initiate panic"), "{stderr}");
    child.status
}

/// Runs `test` in a child process and returns the signal that ended it.
pub(crate) fn signal_from_child(test: &str) -> Option<i32> {
    run_in_child(test).signal()
}

const _: () = {
    const fn shared<T: Sync>() {}
    const fn owned<T: Send + Sync>() {}

    // Generic code over any object type keeps `Retained`'s `Send` and `Sync`
    const fn generic<T: crate::rc::XpcObject>() {
        owned::<crate::rc::Retained<T>>();
    }

    use crate::{
        message::{
            Array, Bool, Data, Date, Dictionary, Double, Endpoint, Fd, Int64, Null, String, Uint64,
            Uuid,
        },
        object::Object,
        rc::Retained,
    };

    shared::<Object>();
    shared::<Array>();
    shared::<Bool>();
    shared::<Data>();
    shared::<Date>();
    shared::<Dictionary>();
    shared::<Double>();
    shared::<Endpoint>();
    shared::<Fd>();
    shared::<Int64>();
    shared::<Null>();
    shared::<String>();
    shared::<Uint64>();
    shared::<Uuid>();
    shared::<crate::low_level::Connection>();
    owned::<Retained<Object>>();
    owned::<crate::error::Error>();

    generic::<Object>();
};
