//! Requirements evaluated against real peers. The peer is this test binary, which the linker
//! signs ad hoc on Apple silicon and leaves unsigned on Intel.

use std::{
    ffi::{CStr, CString},
    io,
    sync::mpsc,
    time::Duration,
};

use crate::{
    connection::{
        Condition, LightweightRequirement, Listener, PeerConnection, ValidationCategory,
        tests::{own_identifier, reply_error, replying_listener},
    },
    error::ErrorKind,
    message::{Dictionary, ValueRef},
};

const OTHER: &CStr = c"com.example.other";

/// Facts that need the process that sets a requirement to have a code signature.
const SIGNING_FACTS: [&CStr; 4] = [
    c"signing-identifier",
    c"team-identifier",
    c"cdhash",
    c"validation-category",
];

/// Returns whether `value` names a signing fact, at any depth.
fn names_signing_fact(value: ValueRef<'_>) -> bool {
    match value {
        ValueRef::Dictionary(dict) => dict
            .iter()
            .any(|(key, value)| SIGNING_FACTS.contains(&key) || names_signing_fact(value)),
        ValueRef::Array(array) => array.iter().any(names_signing_fact),
        _ => false,
    }
}

/// Returns what setting `requirement` and sending to a peer yields when the peer meets it or not.
///
/// libxpc checks a requirement against this process when it's set, and rejects it once the check
/// reaches a signing fact this unsigned process can't supply. Where that happens depends on the
/// order libxpc evaluates facts in, so a requirement that mixes signing facts with others keeps
/// every other fact true of this process, and the check always reaches the signing fact.
fn expected(
    requirement: &LightweightRequirement,
    accepted: bool,
) -> Result<Option<ErrorKind>, io::ErrorKind> {
    if own_identifier().is_none() && names_signing_fact(ValueRef::Dictionary(requirement.as_ref()))
    {
        Err(io::ErrorKind::InvalidInput)
    } else if accepted {
        Ok(None)
    } else {
        Ok(Some(ErrorKind::PeerCodeSigningRequirement))
    }
}

/// Asserts that this binary's own process, as a peer, meets `requirement` or fails it.
#[track_caller]
fn assert_peer(requirement: &LightweightRequirement, accepted: bool) {
    assert_eq!(
        reply_error(&replying_listener(), requirement.into()),
        expected(requirement, accepted),
        "{requirement:?}"
    );
}

/// Returns this binary's signing identifier, or one that no requirement in these tests names when
/// the binary is unsigned.
fn own() -> CString {
    own_identifier().unwrap_or_else(|| c"com.example.unsigned".to_owned())
}

/// Returns this binary's code directory hash, or `None` when it isn't signed.
fn own_cdhash() -> Option<Vec<u8>> {
    own_identifier()?;
    let output = std::process::Command::new("codesign")
        .args(["-d", "-vvv"])
        .arg(std::env::current_exe().unwrap())
        .output()
        .unwrap();
    let description = String::from_utf8(output.stderr).unwrap();
    let hex = description
        .lines()
        .find_map(|line| line.strip_prefix("CDHash="))
        .expect("codesign prints the hash of a signed binary");
    let digits: Vec<u8> = hex
        .chars()
        .map(|digit| u8::try_from(digit.to_digit(16).unwrap()).unwrap())
        .collect();
    Some(
        digits
            .chunks(2)
            .map(|pair| pair[0] << 4 | pair[1])
            .collect(),
    )
}

fn identifier(identifier: &CStr) -> LightweightRequirement {
    LightweightRequirement::builder()
        .signing_identifier(identifier)
        .build()
        .unwrap()
}

/// Returns a requirement that this binary meets and one that it fails.
fn met_and_failed() -> (LightweightRequirement, LightweightRequirement) {
    (identifier(&own()), identifier(OTHER))
}

#[test]
fn signing_identifier_accepts_only_the_peers_own() {
    let own = own();
    assert_peer(&identifier(&own), true);
    assert_peer(&identifier(OTHER), false);

    let list = |identifiers| {
        LightweightRequirement::builder()
            .signing_identifier(Condition::OneOf(identifiers))
            .build()
            .unwrap()
    };
    assert_peer(&list(vec![OTHER, &own]), true);
    assert_peer(&list(vec![&own]), true);
    assert_peer(&list(vec![OTHER, c"com.example.another"]), false);
}

#[test]
fn team_identifier_refuses_a_peer_without_a_team() {
    let team = LightweightRequirement::builder()
        .team_identifier(c"8XCUU22SN2")
        .build()
        .unwrap();
    assert_peer(&team, false);

    let teams = LightweightRequirement::builder()
        .team_identifier(Condition::OneOf(vec![c"8XCUU22SN2", c"AAAAAAAAAA"]))
        .build()
        .unwrap();
    assert_peer(&teams, false);
}

#[test]
fn validation_category_places_an_ad_hoc_binary_in_other() {
    let category = |condition: Condition<ValidationCategory>| {
        LightweightRequirement::builder()
            .validation_category(condition)
            .build()
            .unwrap()
    };
    assert_peer(&category(ValidationCategory::Other.into()), true);
    assert_peer(
        &category(Condition::OneOf(vec![
            ValidationCategory::DeveloperId,
            ValidationCategory::Other,
        ])),
        true,
    );
}

#[test]
fn validation_category_refuses_a_peer_in_another_category() {
    let system = LightweightRequirement::builder()
        .validation_category(ValidationCategory::OperatingSystem)
        .build()
        .unwrap();
    assert_peer(&system, false);

    let distributed = LightweightRequirement::builder()
        .validation_category(Condition::OneOf(vec![
            ValidationCategory::TestFlight,
            ValidationCategory::Development,
            ValidationCategory::AppStore,
            ValidationCategory::DeveloperId,
        ]))
        .build()
        .unwrap();
    assert_peer(&distributed, false);
}

#[test]
fn cdhash_accepts_only_the_peers_own() {
    let hash = |hash: &[u8]| {
        LightweightRequirement::builder()
            .cdhash(hash)
            .build()
            .unwrap()
    };
    let list = |hashes| {
        LightweightRequirement::builder()
            .cdhash(Condition::OneOf(hashes))
            .build()
            .unwrap()
    };
    if let Some(own) = own_cdhash() {
        let mut wrong = own.clone();
        wrong[0] ^= 0xff;
        let another = vec![0_u8; own.len()];
        assert_peer(&hash(&own), true);
        assert_peer(&hash(&wrong), false);
        assert_peer(&list(vec![&wrong[..], &own[..]]), true);
        assert_peer(&list(vec![&wrong[..], &another[..]]), false);
    } else {
        // An unsigned process has no hash, and libxpc rejects any cdhash requirement it sets
        assert_peer(&hash(&[0; 20]), false);
        assert_peer(&list(vec![&[0; 20][..], &[1; 20][..]]), false);
    }
}

#[test]
fn is_init_proc_tells_a_test_process_from_launchd() {
    let init = |value| {
        LightweightRequirement::builder()
            .is_init_proc(value)
            .build()
            .unwrap()
    };
    assert_peer(&init(false), true);
    assert_peer(&init(true), false);
}

#[test]
fn is_sip_protected_tells_a_test_binary_from_a_protected_file() {
    let protected = |value| {
        LightweightRequirement::builder()
            .is_sip_protected(value)
            .build()
            .unwrap()
    };
    assert_peer(&protected(false), true);
    assert_peer(&protected(true), false);
}

/// Asserts that `cfprefsd`, a daemon on the system volume that replies to an empty message, meets
/// `requirement` or fails it.
#[track_caller]
fn assert_system_peer(requirement: &LightweightRequirement, accepted: bool) {
    let reply = PeerConnection::builder(c"com.apple.cfprefsd.daemon")
        .peer_requirement(requirement)
        .connect(|_, _| {})
        .map_err(|error| error.kind())
        .map(|client| {
            client
                .send_message_with_reply_sync(Dictionary::builder().build())
                .err()
                .map(|error| error.kind())
        });
    assert_eq!(reply, expected(requirement, accepted), "{requirement:?}");
}

#[test]
fn volume_facts_tell_a_test_binary_from_a_system_daemon() {
    let operating_system = LightweightRequirement::builder()
        .validation_category(ValidationCategory::OperatingSystem)
        .build()
        .unwrap();
    assert_system_peer(&operating_system, true);
    assert_system_peer(&identifier(OTHER), false);

    let system = |value| {
        LightweightRequirement::builder()
            .on_system_volume(value)
            .build()
            .unwrap()
    };
    assert_peer(&system(false), true);
    assert_peer(&system(true), false);
    assert_system_peer(&system(true), true);
    assert_system_peer(&system(false), false);

    let authorized = |value| {
        LightweightRequirement::builder()
            .on_authorized_authapfs_volume(value)
            .build()
            .unwrap()
    };
    assert_peer(&authorized(false), true);
    assert_peer(&authorized(true), false);
    assert_system_peer(&authorized(true), true);
    assert_system_peer(&authorized(false), false);
}

#[test]
fn a_peer_must_match_every_fact_in_a_builder() {
    let with_identifier = |identifier: &CStr| {
        LightweightRequirement::builder()
            .signing_identifier(identifier)
            .is_init_proc(false)
            .is_sip_protected(false)
            .build()
            .unwrap()
    };
    assert_peer(&with_identifier(&own()), true);
    assert_peer(&with_identifier(OTHER), false);

    let with_init = |value| {
        LightweightRequirement::builder()
            .is_init_proc(value)
            .is_sip_protected(false)
            .on_system_volume(false)
            .build()
            .unwrap()
    };
    assert_peer(&with_init(false), true);
    assert_peer(&with_init(true), false);
}

#[test]
fn any_accepts_a_peer_that_meets_one_requirement() {
    let (met, failed) = met_and_failed();
    let any = |requirements: &[&LightweightRequirement]| {
        LightweightRequirement::any(requirements.iter().copied()).unwrap()
    };
    assert_peer(&any(&[&failed, &met]), true);
    assert_peer(&any(&[&met, &failed]), true);
    assert_peer(&any(&[&met]), true);
    assert_peer(&any(&[&failed, &failed]), false);
    assert_peer(&any(&[&failed]), false);
}

#[test]
fn all_accepts_a_peer_that_meets_every_requirement() {
    let (met, failed) = met_and_failed();
    let all = |requirements: &[&LightweightRequirement]| {
        LightweightRequirement::all(requirements.iter().copied()).unwrap()
    };
    assert_peer(&all(&[&met, &met]), true);
    assert_peer(&all(&[&met]), true);
    assert_peer(&all(&[&met, &failed]), false);
    assert_peer(&all(&[&failed, &met]), false);
    assert_peer(&all(&[&failed]), false);
}

#[test]
fn nested_combinations_keep_their_grouping() {
    let (met, failed) = met_and_failed();
    let all = |requirements: &[&LightweightRequirement]| {
        LightweightRequirement::all(requirements.iter().copied()).unwrap()
    };
    let any = |requirements: &[&LightweightRequirement]| {
        LightweightRequirement::any(requirements.iter().copied()).unwrap()
    };

    // (met and failed) or met
    assert_peer(&any(&[&all(&[&met, &failed]), &met]), true);
    // (met and failed) or failed
    assert_peer(&any(&[&all(&[&met, &failed]), &failed]), false);
    // (met and met) or failed
    assert_peer(&any(&[&all(&[&met, &met]), &failed]), true);
    // (failed or met) and met
    assert_peer(&all(&[&any(&[&failed, &met]), &met]), true);
    // (failed or met) and failed
    assert_peer(&all(&[&any(&[&failed, &met]), &failed]), false);
    // (failed or failed) and met
    assert_peer(&all(&[&any(&[&failed, &failed]), &met]), false);
    // ((failed or met) and met) or failed
    assert_peer(
        &any(&[&all(&[&any(&[&failed, &met]), &met]), &failed]),
        true,
    );
}

#[test]
fn a_repeated_fact_requires_every_condition() {
    let own = own();
    let twice = |first: &CStr, second: &CStr| {
        LightweightRequirement::builder()
            .signing_identifier(first)
            .is_init_proc(false)
            .signing_identifier(second)
            .build()
            .unwrap()
    };
    assert_peer(&twice(&own, &own), true);
    assert_peer(&twice(&own, OTHER), false);
    assert_peer(&twice(OTHER, &own), false);

    // The fact beside the repeated one still applies
    let init = |value| {
        LightweightRequirement::builder()
            .is_sip_protected(false)
            .is_init_proc(value)
            .is_sip_protected(false)
            .build()
            .unwrap()
    };
    assert_peer(&init(false), true);
    assert_peer(&init(true), false);

    let narrowed = LightweightRequirement::builder()
        .signing_identifier(Condition::OneOf(vec![OTHER, &own]))
        .signing_identifier(&own)
        .build()
        .unwrap();
    assert_peer(&narrowed, true);

    // A list that fails inside the repeat still refuses the peer, in either order
    let others = || Condition::OneOf(vec![OTHER, c"com.example.another"]);
    let list_first = LightweightRequirement::builder()
        .signing_identifier(others())
        .signing_identifier(&own)
        .build()
        .unwrap();
    assert_peer(&list_first, false);
    let list_last = LightweightRequirement::builder()
        .signing_identifier(&own)
        .signing_identifier(others())
        .build()
        .unwrap();
    assert_peer(&list_last, false);
}

/// Returns whether a client reaches a listener that requires `requirement` of it.
fn listener_accepts(requirement: &LightweightRequirement) -> bool {
    let (tx, rx) = mpsc::channel();
    let listener = Listener::anonymous_builder()
        .peer_requirement(requirement)
        .listen(move |peer| {
            if let Ok(peer) = peer {
                let _ = tx.send(());
                peer.activate(|_, message| {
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
    if let Err(error) = &reply {
        assert_eq!(error.kind(), ErrorKind::ConnectionInterrupted);
    }
    assert_eq!(reply.is_ok(), seen);
    seen
}

#[test]
fn a_listener_checks_its_clients_against_a_typed_requirement() {
    // Process facts, which libxpc accepts in an unsigned process too
    let init = |value| {
        LightweightRequirement::builder()
            .is_init_proc(value)
            .build()
            .unwrap()
    };
    let (met, failed) = (init(false), init(true));
    assert!(listener_accepts(&met));
    assert!(!listener_accepts(&failed));
    assert!(listener_accepts(
        &LightweightRequirement::any([&failed, &met]).unwrap()
    ));
    assert!(!listener_accepts(
        &LightweightRequirement::all([&failed, &met]).unwrap()
    ));
}
