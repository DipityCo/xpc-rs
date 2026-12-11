//! The peer requirements a builder can set. libxpc takes one per connection, before the connection
//! activates, and checks every message the peer sends against it.

use std::ffi::{CStr, CString};

#[cfg(feature = "macos-14-4")]
use super::EntitlementValue;
use crate::low_level::PeerRequirement;
#[cfg(feature = "macos-14-4")]
use crate::message::Dictionary;

/// A requirement that a connection's peer must meet, for a builder's `peer_requirement`, such as
/// [`PeerConnectionBuilder::peer_requirement`](super::PeerConnectionBuilder::peer_requirement).
///
/// libxpc checks every message the peer sends against it. A connection holds one requirement. To
/// require several things, join them with `and` in a [code-signing
/// requirement](Self::code_signing), or with [`all`](super::LightweightRequirement::all) and
/// [`any`](super::LightweightRequirement::any) in a
/// [`LightweightRequirement`](super::LightweightRequirement).
///
/// A `&CStr` or `&CString` converts into a code-signing requirement, and a
/// `&LightweightRequirement` into a lightweight code requirement, so a builder takes either
/// directly.
///
/// libxpc checks code-signing requirements since macOS 12.0, so they need the `macos-12` feature.
/// The other kinds came with macOS 14.4 and need `macos-14-4`.
///
/// Every kind except a code-signing requirement needs this process to have a code signature, even
/// an ad hoc one. In an unsigned process libxpc rejects them, and the builder returns an
/// [`InvalidInput`](std::io::ErrorKind::InvalidInput) error.
///
/// A lightweight requirement is the exception. libxpc checks it against this process when it's
/// set, and rejects it only if the check reaches a signing fact, such as the signing identifier,
/// team, cdhash or validation category. So a requirement made only of process and volume facts
/// works in an unsigned process. One that mixes both kinds can go either way, because the check
/// stops at the first fact this process fails.
///
/// The linker signs Apple silicon binaries ad hoc but leaves Intel binaries unsigned, so an Intel
/// build needs `codesign -s -` or a real signature.
///
/// # Examples
///
#[cfg_attr(feature = "macos-14-4", doc = "```")]
#[cfg_attr(not(feature = "macos-14-4"), doc = "```ignore")]
/// use xpc::connection::{Listener, Requirement};
///
/// // Clients signed by this process's team, whatever their signing identifier
/// let _listener = Listener::anonymous_builder()
///     .peer_requirement(Requirement::team_identity(None))
///     .listen(|_incoming| {})?;
///
/// // The same as `Requirement::code_signing(c"anchor apple")`
/// let _listener = Listener::anonymous_builder()
///     .peer_requirement(c"anchor apple")
///     .listen(|_incoming| {})?;
/// # Ok::<(), std::io::Error>(())
/// ```
#[derive(Clone, Copy, Debug)]
pub struct Requirement<'a>(pub(super) PeerRequirement<'a>);

impl<'a> Requirement<'a> {
    /// Requires the peer to satisfy a code-signing `requirement`, written in Apple's [code signing
    /// requirement
    /// language](https://developer.apple.com/documentation/technotes/tn3127-inside-code-signing-requirements).
    ///
    /// Common requirements:
    ///
    /// | Requirement | Accepts |
    /// |---|---|
    /// | `anchor apple generic and certificate leaf[subject.OU] = "TEAMID"` | Any program your team signed |
    /// | `identifier "com.example.helper" and anchor apple generic and certificate leaf[subject.OU] = "TEAMID"` | One program your team signed |
    /// | `anchor apple` | Apple's own programs |
    ///
    /// `codesign -d -r- <path>` prints a program's designated requirement, which accepts that
    /// program and its future versions.
    ///
    /// This corresponds to
    /// [`xpc_connection_set_peer_code_signing_requirement`](libxpc_sys::xpc_connection_set_peer_code_signing_requirement).
    #[doc(alias = "xpc_connection_set_peer_code_signing_requirement")]
    #[inline]
    pub fn code_signing<T>(requirement: &'a T) -> Self
    where
        T: AsRef<CStr> + ?Sized,
    {
        Self(PeerRequirement::CodeSigning(requirement.as_ref()))
    }
}

#[cfg(feature = "macos-14-4")]
impl<'a> Requirement<'a> {
    /// Requires the peer to be signed with this process's team identifier, and with
    /// `signing_identifier` when there is one.
    ///
    /// libxpc accepts a peer signed for the App Store, beta builds included, or with an Apple
    /// development or Developer ID certificate. It compares the team with this process's own, so this process
    /// must be signed by a team too. A service that should answer only its own team's apps needs
    /// no team ID in its source.
    ///
    /// This corresponds to
    /// [`xpc_connection_set_peer_team_identity_requirement`](libxpc_sys::xpc_connection_set_peer_team_identity_requirement).
    #[doc(alias = "xpc_connection_set_peer_team_identity_requirement")]
    #[inline]
    #[must_use]
    pub fn team_identity(signing_identifier: Option<&'a CStr>) -> Self {
        Self(PeerRequirement::TeamIdentity(signing_identifier))
    }

    /// Requires the peer to be part of macOS and signed by Apple, with `signing_identifier` when
    /// there is one. It suits a client that should talk only to a system service.
    ///
    /// This corresponds to
    /// [`xpc_connection_set_peer_platform_identity_requirement`](libxpc_sys::xpc_connection_set_peer_platform_identity_requirement).
    #[doc(alias = "xpc_connection_set_peer_platform_identity_requirement")]
    #[inline]
    #[must_use]
    pub fn platform_identity(signing_identifier: Option<&'a CStr>) -> Self {
        Self(PeerRequirement::PlatformIdentity(signing_identifier))
    }

    /// Requires the peer to hold the `entitlement` entitlement, whatever its value.
    ///
    /// This corresponds to
    /// [`xpc_connection_set_peer_entitlement_exists_requirement`](libxpc_sys::xpc_connection_set_peer_entitlement_exists_requirement).
    #[doc(alias = "xpc_connection_set_peer_entitlement_exists_requirement")]
    #[inline]
    pub fn entitlement<T>(entitlement: &'a T) -> Self
    where
        T: AsRef<CStr> + ?Sized,
    {
        Self(PeerRequirement::Entitlement(entitlement.as_ref()))
    }

    /// Requires the peer's `entitlement` entitlement to equal `value`, a
    /// [`Bool`](crate::message::Bool), a [`String`](crate::message::String) or an
    /// [`Int64`](crate::message::Int64).
    ///
    /// ```
    /// use xpc::{connection::Requirement, message::Bool};
    ///
    /// let admin = Bool::new(true);
    /// let _requirement = Requirement::entitlement_value(c"com.example.admin", &admin);
    /// ```
    ///
    /// This corresponds to
    /// [`xpc_connection_set_peer_entitlement_matches_value_requirement`](libxpc_sys::xpc_connection_set_peer_entitlement_matches_value_requirement).
    #[doc(alias = "xpc_connection_set_peer_entitlement_matches_value_requirement")]
    #[inline]
    pub fn entitlement_value<T, V>(entitlement: &'a T, value: &'a V) -> Self
    where
        T: AsRef<CStr> + ?Sized,
        V: EntitlementValue + ?Sized,
    {
        Self(PeerRequirement::EntitlementValue(
            entitlement.as_ref(),
            value.as_object(),
        ))
    }

    /// Requires the peer to satisfy a lightweight code requirement, a dictionary of facts such as
    /// `team-identifier` and `signing-identifier` that operators such as `$or` and `$and` combine.
    /// Apple's [launch constraints
    /// documentation](https://developer.apple.com/documentation/security/defining_launch_environment_and_library_constraints)
    /// lists the facts and operators.
    ///
    /// A [`LightweightRequirement`](super::LightweightRequirement) builds the dictionary from
    /// typed facts, and a reference to one converts into a `Requirement`, as in
    /// `.peer_requirement(&typed)`. This constructor takes a dictionary built by hand, for the
    /// facts and operators that type doesn't cover.
    ///
    /// ```
    /// use xpc::{connection::{Listener, Requirement}, message::Dictionary};
    ///
    /// // A program signed by team 8XCUU22SN2, or one that is part of macOS
    /// let either = Dictionary::builder()
    ///     .insert(c"team-identifier", c"8XCUU22SN2")
    ///     .insert(c"validation-category", 1)
    ///     .build();
    /// let lwcr = Dictionary::builder().insert(c"$or", &either).build();
    ///
    /// let _listener = Listener::anonymous_builder()
    ///     .peer_requirement(Requirement::lightweight_code(&lwcr))
    ///     .listen(|_incoming| {})?;
    /// # Ok::<(), std::io::Error>(())
    /// ```
    ///
    /// This corresponds to
    /// [`xpc_connection_set_peer_lightweight_code_requirement`](libxpc_sys::xpc_connection_set_peer_lightweight_code_requirement).
    #[doc(alias = "xpc_connection_set_peer_lightweight_code_requirement")]
    #[inline]
    pub fn lightweight_code<T>(requirement: &'a T) -> Self
    where
        T: AsRef<Dictionary> + ?Sized,
    {
        Self(PeerRequirement::Lightweight(requirement.as_ref()))
    }
}

impl<'a> From<&'a CStr> for Requirement<'a> {
    #[inline]
    fn from(requirement: &'a CStr) -> Self {
        Self::code_signing(requirement)
    }
}

impl<'a> From<&'a CString> for Requirement<'a> {
    #[inline]
    fn from(requirement: &'a CString) -> Self {
        Self::code_signing(requirement)
    }
}
