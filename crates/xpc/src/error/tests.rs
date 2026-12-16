#[cfg(feature = "macos-12")]
use libxpc_sys::_xpc_error_peer_code_signing_requirement;
use libxpc_sys::{
    _xpc_error_connection_interrupted, _xpc_error_connection_invalid,
    _xpc_error_termination_imminent,
};

use super::{Error, ErrorKind, ReplyError};
use crate::{message::Dictionary, object::Object};

#[test]
fn kind_and_message_come_from_the_global() {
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
        #[cfg(feature = "macos-12")]
        (
            (&raw const _xpc_error_peer_code_signing_requirement)
                .cast_mut()
                .cast(),
            ErrorKind::PeerCodeSigningRequirement,
        ),
    ] {
        let error = unsafe { Error::from_global(Object::from_ptr(global)) };
        assert_eq!(error.kind(), kind);
        assert!(!error.message().is_empty());
    }
}

/// libxpc exports no error without a variant, so a leaked dictionary stands in for one.
#[test]
fn unnamed_errors_are_other() {
    let dict: &'static Dictionary = Box::leak(Box::new(Dictionary::builder().build()));
    let error = Error {
        obj: dict.as_object(),
    };
    assert_eq!(error.kind(), ErrorKind::Other);
}

#[test]
fn errors_format_their_message() {
    let global = (&raw const _xpc_error_connection_invalid).cast_mut().cast();
    let error = unsafe { Error::from_global(Object::from_ptr(global)) };
    assert_eq!(error.to_string(), error.message().to_str().unwrap());
    assert!(format!("{error:?}").starts_with("Error { kind: ConnectionInvalid, message: "));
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

#[test]
fn a_reply_error_shows_its_cause() {
    let error = Error::connection_invalid();
    let reply_error = ReplyError::from(error);
    assert!(matches!(reply_error, ReplyError::Connection(e) if e.kind() == error.kind()));
    assert_eq!(reply_error.to_string(), "failed to receive the reply");
    let source = std::error::Error::source(&reply_error).unwrap();
    assert_eq!(
        source.downcast_ref::<Error>().map(Error::kind),
        Some(ErrorKind::ConnectionInvalid)
    );

    assert_eq!(
        ReplyError::TimedOut.to_string(),
        "timed out waiting for the reply"
    );
    assert!(std::error::Error::source(&ReplyError::TimedOut).is_none());
}
