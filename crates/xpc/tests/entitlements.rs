//! Entitlement checks in lightweight code requirements, judged by libxpc against a real peer.
//!
//! The peer is this test binary, so it needs the entitlements in `entitlements.plist`. Cargo runs
//! this target only when it's named. CI builds, signs and runs it:
//!
//! ```sh
//! cargo test -p xpc --features macos-14-4 --test entitlements --no-run
//! codesign -s - -f -i xpc-entitlement-tests --entitlements crates/xpc/tests/entitlements.plist "$BIN"
//! "$BIN"
//! ```
//!
//! A binary without the entitlements fails every test before it evaluates a requirement.

use std::{
    ffi::CStr,
    ffi::CString,
    process::Command,
    sync::{OnceLock, mpsc},
    time::Duration,
};

use xpc::{
    connection::{
        EntitlementCheck, EntitlementQuery, EntitlementType, LightweightRequirement, Listener,
        PeerConnection, ValidationCategory,
    },
    error::ErrorKind,
    message::Dictionary,
};

// AMFI kills an ad hoc signed binary whose entitlements fall outside `com.apple.security.`
const PREFIX: &str = "com.apple.security.xpc-rs.";

fn codesign(args: &[&str]) -> std::process::Output {
    Command::new("codesign")
        .args(args)
        .arg(std::env::current_exe().unwrap())
        .output()
        .unwrap()
}

#[track_caller]
fn assert_entitled() {
    static ENTITLED: OnceLock<bool> = OnceLock::new();
    let entitled = *ENTITLED.get_or_init(|| {
        let entitlements = codesign(&["-d", "--xml", "--entitlements", "-"]).stdout;
        String::from_utf8_lossy(&entitlements).contains(&format!("{PREFIX}flag<"))
    });
    assert!(
        entitled,
        "this binary lacks the entitlements in tests/entitlements.plist, so sign it as this \
         file's documentation shows"
    );
}

fn identifier() -> &'static CStr {
    static IDENTIFIER: OnceLock<CString> = OnceLock::new();
    IDENTIFIER.get_or_init(|| {
        let identifier = String::from_utf8(codesign(&["-dv"]).stderr)
            .unwrap()
            .lines()
            .find_map(|line| line.strip_prefix("Identifier=").map(str::to_owned))
            .expect("codesign prints the identifier of a signed binary");
        CString::new(identifier).unwrap()
    })
}

fn key(name: &str) -> EntitlementQuery {
    EntitlementQuery::key(&CString::new(format!("{PREFIX}{name}")).unwrap())
}

fn ent(check: EntitlementCheck) -> LightweightRequirement {
    LightweightRequirement::builder()
        .entitlement(check)
        .build()
        .unwrap()
}

fn me() -> LightweightRequirement {
    let identifier = identifier();
    LightweightRequirement::builder()
        .signing_identifier(identifier)
        .build()
        .unwrap()
}

fn stranger() -> LightweightRequirement {
    LightweightRequirement::builder()
        .signing_identifier(c"com.example.other")
        .build()
        .unwrap()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    Accepted,
    Refused,
}

use Outcome::{Accepted, Refused};

fn replying_listener() -> Listener {
    Listener::anonymous_builder()
        .listen(|incoming| {
            if let Ok(incoming) = incoming {
                incoming
                    .activate(|_, message| {
                        if let Some(reply) = message.ok().and_then(Dictionary::create_reply) {
                            reply.send();
                        }
                    })
                    .detach();
            }
        })
        .unwrap()
}

/// Judges this process as a service, through a connection that requires `requirement` of it.
fn as_service(requirement: &LightweightRequirement) -> Outcome {
    assert_entitled();
    let listener = replying_listener();
    let client = PeerConnection::endpoint_builder(&listener.endpoint())
        .peer_requirement(requirement)
        .connect(|_, _| {})
        .unwrap();
    match client.send_message_with_reply_sync(Dictionary::builder().build()) {
        Ok(_) => Accepted,
        Err(error) => {
            assert_eq!(error.kind(), ErrorKind::PeerCodeSigningRequirement);
            Refused
        }
    }
}

/// Judges this process as a client, through a listener that requires `requirement` of it.
fn as_client(requirement: &LightweightRequirement) -> Outcome {
    assert_entitled();
    let (tx, rx) = mpsc::channel();
    let listener = Listener::anonymous_builder()
        .peer_requirement(requirement)
        .listen(move |incoming| {
            if let Ok(incoming) = incoming {
                let _ = tx.send(());
                incoming
                    .activate(|_, message| {
                        if let Some(reply) = message.ok().and_then(Dictionary::create_reply) {
                            reply.send();
                        }
                    })
                    .detach();
            }
        })
        .unwrap();
    let client = PeerConnection::connect_endpoint(&listener.endpoint(), |_, _| {});
    let reply = client.send_message_with_reply_sync(Dictionary::builder().build());
    let seen = rx.recv_timeout(Duration::from_millis(200)).is_ok();
    match reply {
        Ok(_) => {
            assert!(seen);
            Accepted
        }
        Err(error) => {
            assert_eq!(error.kind(), ErrorKind::ConnectionInterrupted);
            assert!(!seen);
            Refused
        }
    }
}

#[track_caller]
fn expect(requirement: &LightweightRequirement, outcome: Outcome) {
    assert_eq!(
        as_service(requirement),
        outcome,
        "as a service: {requirement:?}"
    );
    assert_eq!(
        as_client(requirement),
        outcome,
        "as a client: {requirement:?}"
    );
}

#[track_caller]
fn expect_checks(cases: Vec<(EntitlementCheck, Outcome)>) {
    for (check, outcome) in cases {
        expect(&ent(check), outcome);
    }
}

#[test]
fn exists_requires_only_that_its_selection_exists() {
    expect_checks(vec![
        (key("flag").exists(), Accepted),
        (key("off").exists(), Accepted),
        (key("str").exists(), Accepted),
        (key("list").exists(), Accepted),
        (key("empty-list").exists(), Accepted),
        (key("int").exists(), Accepted),
        (key("config").exists(), Accepted),
        (key("config").select_key(c"mode").exists(), Accepted),
        (
            key("config")
                .select_key(c"nested")
                .select_key(c"level")
                .exists(),
            Accepted,
        ),
        (key("missing").exists(), Refused),
        (key("config").select_key(c"missing").exists(), Refused),
        (
            key("config")
                .select_key(c"nested")
                .select_key(c"missing")
                .exists(),
            Refused,
        ),
        (key("str").select_key(c"mode").exists(), Refused),
        (key("list").select_key(c"admin").exists(), Refused),
    ]);
}

#[test]
fn matches_string_requires_an_equal_string() {
    expect_checks(vec![
        (key("str").matches_string(c"read-write"), Accepted),
        (
            key("config").select_key(c"mode").matches_string(c"fast"),
            Accepted,
        ),
        (
            key("config")
                .select_key(c"nested")
                .select_key(c"level")
                .matches_string(c"deep"),
            Accepted,
        ),
        (key("str").matches_string(c"admin"), Refused),
        (key("str").matches_string(c"read"), Refused),
        (key("str").matches_string(c""), Refused),
        (key("list").matches_string(c"admin"), Refused),
        (key("flag").matches_string(c"true"), Refused),
        (key("int").matches_string(c"3"), Refused),
        (key("missing").matches_string(c"read-write"), Refused),
    ]);
}

#[test]
fn matches_prefix_requires_a_string_with_the_prefix() {
    expect_checks(vec![
        (key("str").matches_prefix(c"read"), Accepted),
        (key("str").matches_prefix(c"read-write"), Accepted),
        (
            key("config").select_key(c"mode").matches_prefix(c"fa"),
            Accepted,
        ),
        (key("str").matches_prefix(c"write"), Refused),
        (key("str").matches_prefix(c"read-write-more"), Refused),
        (key("list").matches_prefix(c"read"), Refused),
        (key("flag").matches_prefix(c"t"), Refused),
        (key("missing").matches_prefix(c"read"), Refused),
    ]);
}

#[test]
fn matches_bool_tells_false_from_true_and_from_missing() {
    expect_checks(vec![
        (key("flag").matches_bool(true), Accepted),
        (key("off").matches_bool(false), Accepted),
        (
            key("config").select_key(c"enabled").matches_bool(true),
            Accepted,
        ),
        (key("flag").matches_bool(false), Refused),
        (key("off").matches_bool(true), Refused),
        (key("missing").matches_bool(true), Refused),
        (key("missing").matches_bool(false), Refused),
        (key("str").matches_bool(true), Refused),
        (key("int").matches_bool(true), Refused),
    ]);
}

#[test]
fn matches_int_requires_an_equal_integer() {
    expect_checks(vec![
        (key("int").matches_int(3), Accepted),
        (key("negative").matches_int(-5), Accepted),
        (key("config").select_key(c"count").matches_int(7), Accepted),
        (key("int").matches_int(4), Refused),
        (key("int").matches_int(-3), Refused),
        (key("negative").matches_int(5), Refused),
        (key("ints").matches_int(1), Refused),
        (key("str").matches_int(3), Refused),
        (key("flag").matches_int(1), Refused),
        (key("missing").matches_int(3), Refused),
    ]);
}

#[test]
fn allows_string_requires_an_equal_string_or_list_element() {
    expect_checks(vec![
        (key("str").allows_string(c"read-write"), Accepted),
        (key("list").allows_string(c"read-write"), Accepted),
        (key("list").allows_string(c"admin"), Accepted),
        (key("str").allows_string(c"admin"), Refused),
        (key("list").allows_string(c"read"), Refused),
        (key("list").allows_string(c"nobody"), Refused),
        (key("empty-list").allows_string(c"admin"), Refused),
        (key("int").allows_string(c"3"), Refused),
        (key("missing").allows_string(c"admin"), Refused),
    ]);
}

#[test]
fn allows_prefix_requires_a_string_or_list_element_with_the_prefix() {
    expect_checks(vec![
        (key("str").allows_prefix(c"read"), Accepted),
        (key("str").allows_prefix(c"read-write"), Accepted),
        (key("list").allows_prefix(c"read-write"), Accepted),
        (key("list").allows_prefix(c"read"), Accepted),
        (key("list").allows_prefix(c"adm"), Accepted),
        (key("str").allows_prefix(c"write"), Refused),
        (key("list").allows_prefix(c"write"), Refused),
        (key("list").allows_prefix(c"administrator"), Refused),
        (key("empty-list").allows_prefix(c"read"), Refused),
        (key("int").allows_prefix(c"3"), Refused),
        (key("missing").allows_prefix(c"read"), Refused),
    ]);
}

#[test]
fn allows_int_requires_an_equal_integer_or_list_element() {
    expect_checks(vec![
        (key("int").allows_int(3), Accepted),
        (key("negative").allows_int(-5), Accepted),
        (key("ints").allows_int(1), Accepted),
        (key("ints").allows_int(2), Accepted),
        (key("int").allows_int(4), Refused),
        (key("ints").allows_int(5), Refused),
        (key("empty-list").allows_int(1), Refused),
        (key("list").allows_int(1), Refused),
        (key("str").allows_int(3), Refused),
        (key("missing").allows_int(3), Refused),
    ]);
}

#[test]
fn is_type_requires_the_selected_type() {
    expect_checks(vec![
        (key("config").is_type(EntitlementType::Dictionary), Accepted),
        (key("list").is_type(EntitlementType::Array), Accepted),
        (key("empty-list").is_type(EntitlementType::Array), Accepted),
        (key("int").is_type(EntitlementType::Integer), Accepted),
        (key("negative").is_type(EntitlementType::Integer), Accepted),
        (key("str").is_type(EntitlementType::String), Accepted),
        (key("flag").is_type(EntitlementType::Bool), Accepted),
        (key("off").is_type(EntitlementType::Bool), Accepted),
        (key("list").is_type(EntitlementType::Dictionary), Refused),
        (key("config").is_type(EntitlementType::Array), Refused),
        (key("str").is_type(EntitlementType::Integer), Refused),
        (key("int").is_type(EntitlementType::String), Refused),
        (key("flag").is_type(EntitlementType::String), Refused),
        (key("missing").is_type(EntitlementType::Bool), Refused),
    ]);
}

#[test]
fn an_entitlement_check_must_hold_beside_every_other_fact() {
    let identifier = identifier();
    let with = |check: EntitlementCheck, identifier: &CStr| {
        LightweightRequirement::builder()
            .signing_identifier(identifier)
            .entitlement(check)
            .build()
            .unwrap()
    };
    expect(&with(key("flag").matches_bool(true), identifier), Accepted);
    expect(&with(key("missing").exists(), identifier), Refused);
    expect(
        &with(key("flag").matches_bool(true), c"com.example.other"),
        Refused,
    );

    let every_fact = LightweightRequirement::builder()
        .signing_identifier(identifier)
        .validation_category(ValidationCategory::Other)
        .is_init_proc(false)
        .is_sip_protected(false)
        .on_system_volume(false)
        .on_authorized_authapfs_volume(false)
        .entitlement(key("list").allows_string(c"admin"));
    expect(&every_fact.clone().build().unwrap(), Accepted);
    expect(
        &every_fact
            .clone()
            .team_identifier(c"AAAAAAAAAA")
            .build()
            .unwrap(),
        Refused,
    );
    expect(
        &every_fact
            .entitlement(key("list").allows_string(c"nobody"))
            .build()
            .unwrap(),
        Refused,
    );
}

#[test]
fn repeated_entitlement_checks_must_all_hold() {
    let checks = |checks: Vec<EntitlementCheck>| {
        checks
            .into_iter()
            .fold(LightweightRequirement::builder(), |builder, check| {
                builder.entitlement(check)
            })
            .build()
            .unwrap()
    };
    let a = || key("a").matches_bool(true);
    let b = || key("b").matches_bool(true);
    let missing = || key("missing").exists();
    expect(&checks(vec![a(), b()]), Accepted);
    expect(
        &checks(vec![a(), b(), key("str").matches_prefix(c"read")]),
        Accepted,
    );
    expect(&checks(vec![a(), missing()]), Refused);
    expect(&checks(vec![missing(), a()]), Refused);
    expect(&checks(vec![a(), b(), missing()]), Refused);
    expect(&checks(vec![a(), key("off").matches_bool(true)]), Refused);

    let identifier = identifier();
    let interleaved = |last: &CStr| {
        LightweightRequirement::builder()
            .entitlement(a())
            .signing_identifier(identifier)
            .entitlement(b())
            .signing_identifier(last)
            .build()
            .unwrap()
    };
    expect(&interleaved(identifier), Accepted);
    expect(&interleaved(c"com.example.other"), Refused);
}

#[test]
fn any_and_all_keep_entitlement_checks_inside_them() {
    let a = || ent(key("a").matches_bool(true));
    let b = || ent(key("b").matches_bool(true));
    let missing = || ent(key("missing").exists());
    let all = |requirements: Vec<LightweightRequirement>| {
        LightweightRequirement::all(requirements).unwrap()
    };
    let any = |requirements: Vec<LightweightRequirement>| {
        LightweightRequirement::any(requirements).unwrap()
    };

    expect(&all(vec![a(), b()]), Accepted);
    expect(&all(vec![me(), a()]), Accepted);
    expect(&all(vec![a(), missing()]), Refused);
    expect(&all(vec![me(), missing()]), Refused);
    expect(&all(vec![stranger(), a()]), Refused);

    expect(&any(vec![missing(), a()]), Accepted);
    expect(&any(vec![missing(), me()]), Accepted);
    expect(&any(vec![a(), stranger()]), Accepted);
    expect(&any(vec![missing()]), Refused);
    expect(&any(vec![missing(), stranger()]), Refused);

    expect(&any(vec![all(vec![me(), a()]), stranger()]), Accepted);
    expect(&any(vec![all(vec![me(), missing()]), stranger()]), Refused);
    expect(&all(vec![any(vec![missing(), a()]), me()]), Accepted);
    expect(&all(vec![any(vec![missing(), stranger()]), me()]), Refused);

    let repeated = LightweightRequirement::builder()
        .entitlement(key("a").matches_bool(true))
        .entitlement(key("missing").exists())
        .build()
        .unwrap();
    expect(&any(vec![repeated.clone(), me()]), Accepted);
    expect(&any(vec![repeated, stranger()]), Refused);

    let (met, failed) = (a(), missing());
    expect(
        &LightweightRequirement::any([&failed, &met]).unwrap(),
        Accepted,
    );
    expect(
        &LightweightRequirement::all([&failed, &met]).unwrap(),
        Refused,
    );
}

#[cfg(feature = "stream")]
#[test]
fn stream_builders_take_a_requirement_with_an_entitlement_check() {
    use futures::{FutureExt, StreamExt, executor::block_on};
    use xpc::connection::stream;

    assert_entitled();
    let met = ent(key("flag").matches_bool(true));
    let failed = ent(key("off").matches_bool(true));

    let service = replying_listener();
    for (requirement, outcome) in [(&met, Accepted), (&failed, Refused)] {
        let client = stream::PeerConnection::endpoint_builder(&service.endpoint())
            .peer_requirement(requirement)
            .connect()
            .unwrap();
        let reply = block_on(client.send_message_with_reply(Dictionary::builder().build()));
        match outcome {
            Accepted => assert!(reply.is_ok(), "{requirement:?}"),
            Refused => assert_eq!(
                reply.unwrap_err().kind(),
                ErrorKind::PeerCodeSigningRequirement
            ),
        }
    }

    for (requirement, outcome) in [(&met, Accepted), (&failed, Refused)] {
        let mut service = stream::Listener::anonymous_builder()
            .peer_requirement(requirement)
            .listen()
            .unwrap();
        let client = stream::PeerConnection::connect_endpoint(&service.endpoint());
        let reply = client.send_message_with_reply(Dictionary::builder().build());
        match outcome {
            Accepted => {
                let mut peer = block_on(service.next()).unwrap().unwrap();
                let request = block_on(peer.next()).unwrap().unwrap();
                request.create_reply().unwrap().send();
                block_on(reply).unwrap();
            }
            Refused => {
                let error = block_on(reply).unwrap_err();
                assert_eq!(error.kind(), ErrorKind::ConnectionInterrupted);
                assert!(service.next().now_or_never().is_none());
            }
        }
    }
}
