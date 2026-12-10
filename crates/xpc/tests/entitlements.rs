//! Entitlement checks in lightweight code requirements, judged by libxpc against a real peer.
//!
//! The peer is this test binary, so it needs the entitlements in `entitlements.plist`. CI signs it
//! with them and runs it:
//!
//! ```sh
//! codesign -s - -f -i xpc-entitlement-tests --entitlements crates/xpc/tests/entitlements.plist "$BIN"
//! XPC_ENTITLEMENT_TESTS=1 "$BIN"
//! ```
//!
//! A binary without them holds nothing the checks select, so each test returns before it builds a
//! requirement. `XPC_ENTITLEMENT_TESTS` turns that into a failure, so a broken signing step can't
//! pass.

use std::{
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

struct Signature {
    entitled: bool,
    identifier: Option<CString>,
}

fn signature() -> &'static Signature {
    static SIGNATURE: OnceLock<Signature> = OnceLock::new();
    SIGNATURE.get_or_init(|| {
        let exe = std::env::current_exe().unwrap();
        let entitlements = Command::new("codesign")
            .args(["-d", "--xml", "--entitlements", "-"])
            .arg(&exe)
            .output()
            .unwrap();
        let entitled =
            String::from_utf8_lossy(&entitlements.stdout).contains(&format!("{PREFIX}flag<"));
        let details = Command::new("codesign")
            .arg("-dv")
            .arg(&exe)
            .output()
            .unwrap();
        let identifier = String::from_utf8_lossy(&details.stderr)
            .lines()
            .find_map(|line| line.strip_prefix("Identifier="))
            .map(|identifier| CString::new(identifier).unwrap());
        Signature {
            entitled,
            identifier,
        }
    })
}

/// Returns whether this binary holds the test entitlements. With `XPC_ENTITLEMENT_TESTS` set, a
/// binary without them fails instead.
fn entitled() -> bool {
    let entitled = signature().entitled;
    assert!(
        entitled || std::env::var_os("XPC_ENTITLEMENT_TESTS").is_none(),
        "XPC_ENTITLEMENT_TESTS is set, but this binary lacks the entitlements in \
         tests/entitlements.plist"
    );
    entitled
}

fn key(name: &str) -> EntitlementQuery {
    EntitlementQuery::key(&CString::new(format!("{PREFIX}{name}")).unwrap())
}

fn ent(check: impl Into<EntitlementCheck>) -> LightweightRequirement {
    LightweightRequirement::builder()
        .entitlement(check)
        .build()
        .unwrap()
}

fn me() -> LightweightRequirement {
    let identifier = signature().identifier.as_ref().unwrap();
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
fn a_query_alone_requires_only_that_its_selection_exists() {
    if !entitled() {
        return;
    }
    expect_checks(vec![
        (key("flag").into(), Accepted),
        (key("off").into(), Accepted),
        (key("str").into(), Accepted),
        (key("list").into(), Accepted),
        (key("empty-list").into(), Accepted),
        (key("int").into(), Accepted),
        (key("config").into(), Accepted),
        (key("config").select_key(c"mode").into(), Accepted),
        (
            key("config")
                .select_key(c"nested")
                .select_key(c"level")
                .into(),
            Accepted,
        ),
        (key("missing").into(), Refused),
        (key("config").select_key(c"missing").into(), Refused),
        (
            key("config")
                .select_key(c"nested")
                .select_key(c"missing")
                .into(),
            Refused,
        ),
        (key("str").select_key(c"mode").into(), Refused),
        (key("list").select_key(c"admin").into(), Refused),
    ]);
}

#[test]
fn matches_string_requires_an_equal_string() {
    if !entitled() {
        return;
    }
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
    if !entitled() {
        return;
    }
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
    if !entitled() {
        return;
    }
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
    if !entitled() {
        return;
    }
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
    if !entitled() {
        return;
    }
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
    if !entitled() {
        return;
    }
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
    if !entitled() {
        return;
    }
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
    if !entitled() {
        return;
    }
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
    if !entitled() {
        return;
    }
    let identifier = signature().identifier.as_ref().unwrap();
    let with = |check: EntitlementCheck, identifier: &CString| {
        LightweightRequirement::builder()
            .signing_identifier(identifier)
            .entitlement(check)
            .build()
            .unwrap()
    };
    let other = c"com.example.other".to_owned();
    expect(&with(key("flag").matches_bool(true), identifier), Accepted);
    expect(&with(key("missing").into(), identifier), Refused);
    expect(&with(key("flag").matches_bool(true), &other), Refused);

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
    if !entitled() {
        return;
    }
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
    let missing = || key("missing").into();
    expect(&checks(vec![a(), b()]), Accepted);
    expect(
        &checks(vec![a(), b(), key("str").matches_prefix(c"read")]),
        Accepted,
    );
    expect(&checks(vec![a(), missing()]), Refused);
    expect(&checks(vec![missing(), a()]), Refused);
    expect(&checks(vec![a(), b(), missing()]), Refused);
    expect(&checks(vec![a(), key("off").matches_bool(true)]), Refused);

    let identifier = signature().identifier.as_ref().unwrap();
    let interleaved = |last: &CString| {
        LightweightRequirement::builder()
            .entitlement(a())
            .signing_identifier(identifier)
            .entitlement(b())
            .signing_identifier(last)
            .build()
            .unwrap()
    };
    expect(&interleaved(identifier), Accepted);
    expect(&interleaved(&c"com.example.other".to_owned()), Refused);
}

#[test]
fn any_and_all_keep_entitlement_checks_inside_them() {
    if !entitled() {
        return;
    }
    let a = || ent(key("a").matches_bool(true));
    let b = || ent(key("b").matches_bool(true));
    let missing = || ent(key("missing"));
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
        .entitlement(key("missing"))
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

    if !entitled() {
        return;
    }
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
