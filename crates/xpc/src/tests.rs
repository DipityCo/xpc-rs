use std::{
    collections::HashMap,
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
    owned::<crate::service::Transaction>();

    generic::<Object>();
};

/// The oldest macOS the crate supports. Without a `macos-*` feature, the crate imports nothing
/// that the SDK headers date later.
const FLOOR: (u32, u32) = (11, 0);

/// The newest release whose symbols this binary may import, which is the release of the newest
/// enabled `macos-*` feature.
const LOAD_FLOOR: (u32, u32) = if cfg!(feature = "macos-14-4") {
    (14, 4)
} else if cfg!(feature = "macos-12") {
    (12, 0)
} else {
    FLOOR
};

/// Fails if this binary imports a libxpc function or static newer than [`LOAD_FLOOR`], which
/// would build here and fail to load on an older macOS. An import that the SDK headers don't date
/// fails under every feature, because no release is known to have it. The check covers only the
/// symbols this test binary imports, which come from the paths the tests reach. CI's coverage runs
/// hold the tests to every line in every combination of features.
#[test]
fn imported_libxpc_symbols_exist_on_the_oldest_macos_the_features_allow() {
    let introduced = introduced_versions(include_str!("../../libxpc-sys/src/bindings.rs"));
    let nm = Command::new("nm")
        .args(["-u", "-j"])
        .arg(env::current_exe().unwrap())
        .output()
        .unwrap();
    assert!(nm.status.success(), "{nm:?}");
    let symbols = String::from_utf8(nm.stdout).unwrap();
    let imported: HashMap<_, _> = symbols
        .lines()
        .filter_map(|symbol| symbol.strip_prefix('_'))
        .filter_map(|name| Some((name, *introduced.get(name)?)))
        .collect();
    assert!(
        imported.contains_key("xpc_connection_create"),
        "found no libxpc imports in {symbols}"
    );

    let mut too_new: Vec<_> = imported
        .into_iter()
        .filter(|(_, version)| version.is_none_or(|version| version > LOAD_FLOOR))
        .collect();
    too_new.sort_unstable();
    let (major, minor) = LOAD_FLOOR;
    assert!(
        too_new.is_empty(),
        "newer than macOS {major}.{minor}: {too_new:?}"
    );
}

/// Maps each function and static in the bindings to the macOS release that introduced it, or to
/// `None` when the SDK headers give no availability.
fn introduced_versions(bindings: &str) -> HashMap<&str, Option<(u32, u32)>> {
    let mut versions = HashMap::new();
    let mut docs = Vec::new();
    for line in bindings.lines().map(str::trim) {
        if line.starts_with("#[doc") {
            docs.push(line);
            continue;
        }
        let name = line
            .strip_prefix("pub fn ")
            .or_else(|| line.strip_prefix("pub static "))
            .and_then(|rest| rest.split(['(', ':']).next());
        if let Some(name) = name {
            versions.insert(name, introduced(&docs));
        }
        docs.clear();
    }
    versions
}

/// Reads the release from an item's docs, or `None` for an item the docs say has no availability.
/// The generator leaves out availability at or below macOS 10.12, the oldest release Rust
/// supports, so an item without a note counts as 10.12.
fn introduced(docs: &[&str]) -> Option<(u32, u32)> {
    if docs
        .iter()
        .any(|doc| doc.contains("give no macOS availability"))
    {
        return None;
    }
    let Some(version) = docs
        .iter()
        .find_map(|doc| doc.split("Available on macOS ").nth(1))
    else {
        return Some((10, 12));
    };
    let (major, rest) = version.split_once('.')?;
    let minor = rest.split(' ').next()?;
    Some((major.parse().ok()?, minor.parse().ok()?))
}
