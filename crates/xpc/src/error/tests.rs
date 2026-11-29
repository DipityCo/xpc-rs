use libxpc_sys::{
    _xpc_error_connection_interrupted, _xpc_error_connection_invalid,
    _xpc_error_peer_code_signing_requirement, _xpc_error_termination_imminent,
};

use super::{Error, ErrorKind};
use crate::object::Object;

#[test]
fn kind_and_description_come_from_the_global() {
    for (global, kind) in [
        (
            (&raw const _xpc_error_connection_invalid).cast_mut().cast(),
            ErrorKind::ConnectionInvalid,
        ),
        (
            (&raw const _xpc_error_connection_interrupted)
                .cast_mut()
                .cast(),
            ErrorKind::ConnectionInterrupted,
        ),
        (
            (&raw const _xpc_error_termination_imminent)
                .cast_mut()
                .cast(),
            ErrorKind::TerminationImminent,
        ),
    ] {
        let error = unsafe { Error::from_global(Object::from_ptr(global)) };
        assert_eq!(error.kind(), kind);
        assert!(!error.description().is_empty());
    }
}

#[test]
fn unnamed_errors_are_other() {
    let global = (&raw const _xpc_error_peer_code_signing_requirement)
        .cast_mut()
        .cast();
    let error = unsafe { Error::from_global(Object::from_ptr(global)) };
    assert_eq!(error.kind(), ErrorKind::Other);
}

#[test]
fn errors_format_their_description() {
    let global = (&raw const _xpc_error_connection_invalid).cast_mut().cast();
    let error = unsafe { Error::from_global(Object::from_ptr(global)) };
    assert_eq!(error.to_string(), error.description().to_str().unwrap());
    assert!(format!("{error:?}").starts_with("Error { kind: ConnectionInvalid, description: "));
}

#[cfg(feature = "stream")]
#[test]
fn connection_invalid_is_the_invalid_global() {
    assert_eq!(
        Error::connection_invalid().kind(),
        ErrorKind::ConnectionInvalid
    );
}

#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "not an XPC error object")]
fn from_global_checks_the_type() {
    let dict = crate::message::Dictionary::builder().build();
    let _ = unsafe { Error::from_global(dict.as_object()) };
}
