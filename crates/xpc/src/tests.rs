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
