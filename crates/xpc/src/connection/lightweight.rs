//! Lightweight code requirements built from typed facts and operators.

use std::{
    borrow::Borrow,
    convert::Infallible,
    error::Error,
    ffi::{CStr, CString},
    fmt, slice,
};

use super::Requirement;
use crate::{
    message::{Array, ArrayBuilder, Dictionary, ToValue},
    rc::Retained,
};

/// A lightweight code requirement built from typed facts and operators.
///
/// A [`builder`](Self::builder) sets facts about the peer's code, which must all match.
/// [`all`](Self::all) and [`any`](Self::any) combine requirements, and an [`EntitlementQuery`]
/// checks the peer's entitlements. A `&LightweightRequirement` converts into a [`Requirement`], so
/// a builder's `peer_requirement` takes one directly, and one requirement can serve several
/// connections.
///
/// The methods can't misspell a fact or operator, and
/// [`build`](LightweightRequirementBuilder::build) rejects an empty requirement, condition or
/// value. Other values build, though some never match a peer, such as a hash of the wrong length.
/// The type also can't tell whether the policy is the one intended, such as the right team
/// identifier.
///
/// Apple defines the vocabulary in its [launch constraints
/// documentation](https://developer.apple.com/documentation/security/defining-launch-environment-and-library-constraints)
/// and adds to it between releases. The builder sets the `team-identifier`,
/// `signing-identifier`, `validation-category`, `cdhash`, `is-init-proc`, `is-sip-protected`,
/// `on-system-volume`, `on-authorized-authapfs-volume` and `entitlements` facts. It has no method
/// for `launch-type`, because libxpc rejects that fact in a peer requirement.
/// [`Requirement::lightweight_code`] takes a hand-built dictionary for anything else, such as the
/// `$optional` operator.
///
/// # Examples
///
/// A Developer ID build of one app, or any operating system executable:
///
/// ```
/// use xpc::connection::{LightweightRequirement, Listener, ValidationCategory};
///
/// let ours = LightweightRequirement::builder()
///     .validation_category(ValidationCategory::DeveloperId)
///     .team_identifier(c"8XCUU22SN2")
///     .signing_identifier(c"com.example.app")
///     .build()?;
/// let system = LightweightRequirement::builder()
///     .validation_category(ValidationCategory::OperatingSystem)
///     .build()?;
/// let either = LightweightRequirement::any([ours, system])?;
///
/// let _listener = Listener::anonymous_builder()
///     .peer_requirement(&either)
///     .listen(|_incoming| {})?;
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, Debug, PartialEq)]
pub struct LightweightRequirement {
    dict: Retained<Dictionary>,
}

impl LightweightRequirement {
    /// Returns a builder with no facts.
    #[inline]
    pub fn builder() -> LightweightRequirementBuilder {
        LightweightRequirementBuilder {
            facts: Vec::new(),
            error: None,
        }
    }

    /// Requires the peer to meet every one of `requirements`. Each keeps its own grouping, so
    /// `all([any([a, b]), c])` means "(a or b) and c".
    ///
    /// This encodes as Apple's `$and-array` operator.
    ///
    /// # Errors
    ///
    /// Returns [`LightweightRequirementError::EmptyRequirement`] if `requirements` is empty.
    #[inline]
    pub fn all<I>(requirements: I) -> Result<Self, LightweightRequirementError>
    where
        I: IntoIterator,
        I::Item: Borrow<Self>,
    {
        Self::combine(c"$and-array", subexpressions(requirements))
    }

    /// Requires the peer to meet at least one of `requirements`. Each keeps its own grouping, so
    /// `any([all([a, b]), c])` means "(a and b) or c".
    ///
    /// This encodes as Apple's `$or-array` operator.
    ///
    /// ```
    /// use xpc::connection::LightweightRequirement;
    ///
    /// let helper = LightweightRequirement::builder()
    ///     .signing_identifier(c"com.example.helper")
    ///     .build()?;
    /// let agent = LightweightRequirement::builder()
    ///     .signing_identifier(c"com.example.agent")
    ///     .build()?;
    /// // Borrowed inputs stay usable
    /// let _either = LightweightRequirement::any([&helper, &agent])?;
    /// # Ok::<(), xpc::connection::LightweightRequirementError>(())
    /// ```
    ///
    /// # Errors
    ///
    /// Returns [`LightweightRequirementError::EmptyRequirement`] if `requirements` is empty.
    #[inline]
    pub fn any<I>(requirements: I) -> Result<Self, LightweightRequirementError>
    where
        I: IntoIterator,
        I::Item: Borrow<Self>,
    {
        Self::combine(c"$or-array", subexpressions(requirements))
    }

    fn combine(
        operator: &CStr,
        subexpressions: Vec<Retained<Array>>,
    ) -> Result<Self, LightweightRequirementError> {
        if subexpressions.is_empty() {
            return Err(LightweightRequirementError::EmptyRequirement);
        }
        let subexpressions: ArrayBuilder = subexpressions.into_iter().collect();
        let dict = Dictionary::builder()
            .insert(operator, subexpressions.build())
            .build();
        Ok(Self { dict })
    }
}

fn subexpressions<I>(requirements: I) -> Vec<Retained<Array>>
where
    I: IntoIterator,
    I::Item: Borrow<LightweightRequirement>,
{
    requirements
        .into_iter()
        .map(|requirement| subexpression(&requirement.borrow().dict))
        .collect()
}

/// Returns `dict` as an element of `$and-array` or `$or-array`. Apple defines each element as a
/// logical operator followed by a dictionary, and `$and` keeps the dictionary's own meaning.
fn subexpression(dict: &Dictionary) -> Retained<Array> {
    Array::builder().push(c"$and").push(dict).build()
}

impl AsRef<Dictionary> for LightweightRequirement {
    #[inline]
    fn as_ref(&self) -> &Dictionary {
        &self.dict
    }
}

impl<'a> From<&'a LightweightRequirement> for Requirement<'a> {
    #[inline]
    fn from(requirement: &'a LightweightRequirement) -> Self {
        Self::lightweight_code(requirement)
    }
}

/// Builds a [`LightweightRequirement`] from facts about the peer's code.
///
/// The peer must match every fact. Setting a fact again adds a second condition on it and keeps
/// the first, so the peer must match both. A second
/// [`signing_identifier`](Self::signing_identifier) with another value therefore matches no peer.
/// A fact that should accept several values takes a [`Condition::OneOf`].
///
/// Each method copies what it borrows, so the builder holds no borrow.
///
/// ```
/// use xpc::connection::{Condition, LightweightRequirement, ValidationCategory};
///
/// let _requirement = LightweightRequirement::builder()
///     .team_identifier(c"8XCUU22SN2")
///     .validation_category(Condition::OneOf(vec![
///         ValidationCategory::AppStore,
///         ValidationCategory::DeveloperId,
///     ]))
///     .build()?;
/// # Ok::<(), xpc::connection::LightweightRequirementError>(())
/// ```
#[derive(Clone, Debug)]
#[must_use = "a builder does nothing until `build` is called"]
pub struct LightweightRequirementBuilder {
    /// Each fact as its own one-key dictionary, in the order the facts were set.
    facts: Vec<(&'static CStr, Retained<Dictionary>)>,
    error: Option<LightweightRequirementError>,
}

impl LightweightRequirementBuilder {
    /// Requires the team that signed the peer to match `condition`, a team identifier or a
    /// [`Condition::OneOf`] of several. Only code signed for development, `TestFlight`, the App
    /// Store or with Developer ID has a team identifier.
    ///
    /// This sets Apple's `team-identifier` fact. [`build`](Self::build) fails with
    /// [`LightweightRequirementError::EmptyValue`] if a team identifier is empty.
    #[inline]
    pub fn team_identifier<'a>(self, condition: impl Into<Condition<&'a CStr>>) -> Self {
        self.string(c"team-identifier", condition.into())
    }

    /// Requires the peer's signing identifier to match `condition`, an identifier or a
    /// [`Condition::OneOf`] of several. An app's signing identifier is usually its bundle
    /// identifier.
    ///
    /// Any signer can claim an identifier, so pair it with a
    /// [`team_identifier`](Self::team_identifier) to require the publisher. A
    /// [`validation_category`](Self::validation_category) checks how the peer was signed, such as
    /// with any Developer ID, so it doesn't name the publisher.
    ///
    /// This sets Apple's `signing-identifier` fact. [`build`](Self::build) fails with
    /// [`LightweightRequirementError::EmptyValue`] if an identifier is empty.
    #[inline]
    pub fn signing_identifier<'a>(self, condition: impl Into<Condition<&'a CStr>>) -> Self {
        self.string(c"signing-identifier", condition.into())
    }

    fn string(mut self, name: &'static CStr, condition: Condition<&CStr>) -> Self {
        if condition.values().iter().any(|value| value.is_empty()) {
            self.fail(LightweightRequirementError::EmptyValue);
        }
        self.fact(name, condition)
    }

    /// Requires the peer's signature to fall in the category that `condition` names, a
    /// [`ValidationCategory`] or a [`Condition::OneOf`] of several.
    ///
    /// This sets Apple's `validation-category` fact.
    #[inline]
    pub fn validation_category(self, condition: impl Into<Condition<ValidationCategory>>) -> Self {
        self.category(condition.into())
    }

    fn category(self, condition: Condition<ValidationCategory>) -> Self {
        let condition = match condition {
            Condition::Equals(category) => Condition::Equals(category as i64),
            Condition::OneOf(categories) => Condition::OneOf(
                categories
                    .into_iter()
                    .map(|category| category as i64)
                    .collect(),
            ),
        };
        self.fact(c"validation-category", condition)
    }

    /// Requires the peer's code directory hash to match `condition`, a hash or a
    /// [`Condition::OneOf`] of several. One executable can hold several hashes, for different CPU
    /// architectures and hash algorithms, so a list is the usual form.
    ///
    /// The bytes go to libxpc as given. Nothing checks that they have the length of a hash, and a
    /// hash of the wrong length never matches. [`build`](Self::build) fails with
    /// [`LightweightRequirementError::EmptyValue`] if a hash is empty.
    ///
    /// This sets Apple's `cdhash` fact.
    #[inline]
    pub fn cdhash<'a>(self, condition: impl Into<Condition<&'a [u8]>>) -> Self {
        self.data(c"cdhash", condition.into())
    }

    fn data(mut self, name: &'static CStr, condition: Condition<&[u8]>) -> Self {
        if condition.values().iter().any(|value| value.is_empty()) {
            self.fail(LightweightRequirementError::EmptyValue);
        }
        self.fact(name, condition)
    }

    /// Requires the peer to be the operating system's first process, `launchd`, when `value` is
    /// `true`. A `false` value accepts a process that isn't `launchd`. Apple doesn't say whether
    /// `false` also refuses `launchd`, so don't rely on it to keep `launchd` out.
    ///
    /// This sets Apple's `is-init-proc` fact.
    #[inline]
    pub fn is_init_proc(self, value: bool) -> Self {
        self.equals(c"is-init-proc", value)
    }

    /// Requires the peer's executable to be a file that System Integrity Protection protects when
    /// `value` is `true`, and one it doesn't protect when `value` is `false`.
    ///
    /// This sets Apple's `is-sip-protected` fact.
    #[inline]
    pub fn is_sip_protected(self, value: bool) -> Self {
        self.equals(c"is-sip-protected", value)
    }

    /// Requires the peer's executable to be on the system volume when `value` is `true`, and on
    /// another volume, such as the data volume, when `value` is `false`.
    ///
    /// This sets Apple's `on-system-volume` fact.
    #[inline]
    pub fn on_system_volume(self, value: bool) -> Self {
        self.equals(c"on-system-volume", value)
    }

    /// Requires the peer's executable to be on a volume that the system authorizes through
    /// authenticated APFS, such as the system volume, when `value` is `true`, and on another
    /// volume when `value` is `false`.
    ///
    /// This sets Apple's `on-authorized-authapfs-volume` fact.
    #[inline]
    pub fn on_authorized_authapfs_volume(self, value: bool) -> Self {
        self.equals(c"on-authorized-authapfs-volume", value)
    }

    /// Requires the peer's entitlements to pass `check`, an [`EntitlementCheck`] or an
    /// [`EntitlementQuery`]. A query on its own requires only that the entitlement it selects
    /// exists, whatever its value.
    ///
    /// ```
    /// use xpc::connection::{EntitlementQuery, LightweightRequirement};
    ///
    /// // The entitlement exists with any value, `false` included
    /// let _exists = LightweightRequirement::builder()
    ///     .entitlement(EntitlementQuery::key(c"com.example.access"))
    ///     .build()?;
    ///
    /// // The entitlement is the Boolean `true`
    /// let _granted = LightweightRequirement::builder()
    ///     .entitlement(EntitlementQuery::key(c"com.example.access").matches_bool(true))
    ///     .build()?;
    /// # Ok::<(), xpc::connection::LightweightRequirementError>(())
    /// ```
    ///
    /// This sets Apple's `entitlements` fact to a `$query` operator. [`build`](Self::build) fails
    /// with [`LightweightRequirementError::EmptyValue`] if the check holds an empty prefix.
    #[inline]
    pub fn entitlement(self, check: impl Into<EntitlementCheck>) -> Self {
        self.entitlement_check(&check.into())
    }

    fn entitlement_check(mut self, check: &EntitlementCheck) -> Self {
        match check.encode() {
            Ok(query) => {
                let query = Dictionary::builder().insert(c"$query", query).build();
                let fact = Dictionary::builder().insert(c"entitlements", query).build();
                self.facts.push((c"entitlements", fact));
            }
            Err(error) => self.fail(error),
        }
        self
    }

    fn fact<T>(self, name: &'static CStr, condition: Condition<T>) -> Self
    where
        T: ToValue<Error = Infallible>,
    {
        match condition {
            Condition::Equals(value) => self.equals(name, value),
            Condition::OneOf(values) => {
                let values: ArrayBuilder = values.into_iter().collect();
                self.one_of(name, &values.build())
            }
        }
    }

    fn equals<T>(mut self, name: &'static CStr, value: T) -> Self
    where
        T: ToValue<Error = Infallible>,
    {
        let fact = Dictionary::builder().insert(name, value).build();
        self.facts.push((name, fact));
        self
    }

    fn one_of(mut self, name: &'static CStr, values: &Array) -> Self {
        if values.is_empty() {
            self.fail(LightweightRequirementError::EmptyCondition);
        }
        let one_of = Dictionary::builder().insert(c"$in", values).build();
        self.equals(name, one_of)
    }

    fn fail(&mut self, error: LightweightRequirementError) {
        self.error.get_or_insert(error);
    }

    /// Returns the finished requirement.
    ///
    /// # Errors
    ///
    /// Returns the error of the first method call that failed, in call order:
    ///
    /// - [`LightweightRequirementError::EmptyCondition`] if a fact took an empty
    ///   [`Condition::OneOf`]
    /// - [`LightweightRequirementError::EmptyValue`] if a fact took an empty string, hash or prefix
    ///
    /// Returns [`LightweightRequirementError::EmptyRequirement`] if no call failed and no fact was
    /// set.
    pub fn build(self) -> Result<LightweightRequirement, LightweightRequirementError> {
        if let Some(error) = self.error {
            return Err(error);
        }
        if self.facts.is_empty() {
            return Err(LightweightRequirementError::EmptyRequirement);
        }

        // A dictionary holds each key once, so a fact set once sits at the top level, and every
        // condition on a repeated fact becomes its own `$and-array` element
        let mut dict = Dictionary::builder();
        let mut repeated = Vec::new();
        for (name, fact) in &self.facts {
            let count = self.facts.iter().filter(|(other, _)| other == name).count();
            if count == 1 {
                dict = dict.insert(*name, fact.get(name));
            } else {
                repeated.push(subexpression(fact));
            }
        }
        if !repeated.is_empty() {
            let repeated: ArrayBuilder = repeated.into_iter().collect();
            dict = dict.insert(c"$and-array", repeated.build());
        }
        Ok(LightweightRequirement { dict: dict.build() })
    }
}

/// The values that a fact accepts, for the [`LightweightRequirementBuilder`] methods that take
/// one. A plain value converts into [`Equals`](Self::Equals), so those methods take one directly,
/// as well as a `&CString`, a `&Vec<u8>` or a reference to a byte array.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Condition<T> {
    /// Matches when the fact equals the value.
    Equals(T),
    /// Matches when the fact equals any value in the list, which must not be empty. This encodes
    /// as Apple's `$in` operator.
    OneOf(Vec<T>),
}

impl<T> Condition<T> {
    fn values(&self) -> &[T] {
        match self {
            Self::Equals(value) => slice::from_ref(value),
            Self::OneOf(values) => values,
        }
    }
}

impl<T> From<T> for Condition<T> {
    #[inline]
    fn from(value: T) -> Self {
        Self::Equals(value)
    }
}

impl<'a> From<&'a CString> for Condition<&'a CStr> {
    #[inline]
    fn from(value: &'a CString) -> Self {
        Self::Equals(value)
    }
}

impl<'a, const N: usize> From<&'a [u8; N]> for Condition<&'a [u8]> {
    #[inline]
    fn from(value: &'a [u8; N]) -> Self {
        Self::Equals(value)
    }
}

impl<'a> From<&'a Vec<u8>> for Condition<&'a [u8]> {
    #[inline]
    fn from(value: &'a Vec<u8>) -> Self {
        Self::Equals(value)
    }
}

/// How a peer's code was signed, for
/// [`validation_category`](LightweightRequirementBuilder::validation_category).
///
/// Apple documents these categories. It also says its categories 7 to 9 don't belong in a
/// requirement, so they have no variants.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ValidationCategory {
    /// An operating system executable.
    OperatingSystem = 1,
    /// An executable distributed through `TestFlight`.
    TestFlight = 2,
    /// An executable signed by a development identity.
    Development = 3,
    /// An executable distributed through the App Store.
    AppStore = 4,
    /// An executable distributed with an enterprise provisioning profile, or by ad hoc
    /// distribution.
    Enterprise = 5,
    /// An executable signed with Developer ID.
    DeveloperId = 6,
    /// An executable signed with an identity that matches no other category. This is Apple's
    /// category 10 alone. It doesn't stand for the categories this enum has no variant for.
    Other = 10,
}

/// The selecting part of an entitlement query. It walks from the peer's entitlements to one value,
/// which an [`EntitlementCheck`] then tests.
///
/// A query starts at a [`key`](Self::key) of the entitlements, and
/// [`select_key`](Self::select_key) steps further into a dictionary value. A method that tests the value ends the query and returns an
/// [`EntitlementCheck`]. A query converts into a check without one, and that check passes when
/// every selection finds its target, whatever the value there. So a query on its own checks that
/// an entitlement exists, even with the value `false`.
///
/// A selection that finds nothing fails the check, which denies the peer.
///
/// ```
/// use xpc::connection::{EntitlementQuery, LightweightRequirement};
///
/// // A string inside a dictionary entitlement
/// let check = EntitlementQuery::key(c"com.example.config")
///     .select_key(c"mode")
///     .matches_string(c"read");
/// let _requirement = LightweightRequirement::builder().entitlement(check).build()?;
/// # Ok::<(), xpc::connection::LightweightRequirementError>(())
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
#[must_use = "a query does nothing until a requirement builder takes it"]
pub struct EntitlementQuery {
    operations: Vec<Operation>,
}

/// One step of an entitlement query, which Apple encodes as an operation code and a parameter.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Operation {
    code: i64,
    parameter: Parameter,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Parameter {
    String(CString),
    Int(i64),
    Bool(bool),
}

impl EntitlementQuery {
    /// Starts a query at the entitlement named `key`.
    #[inline]
    pub fn key(key: &CStr) -> Self {
        Self {
            operations: Vec::new(),
        }
        .select_key(key)
    }

    /// Selects the value for `key` in the selected dictionary. The check fails if the selected
    /// value isn't a dictionary or has no such key.
    #[inline]
    pub fn select_key(self, key: &CStr) -> Self {
        self.then(1, Parameter::String(key.to_owned()))
    }

    /// Requires the selected value to be a string equal to `value`.
    #[inline]
    pub fn matches_string(self, value: &CStr) -> EntitlementCheck {
        self.check(3, Parameter::String(value.to_owned()))
    }

    /// Requires the selected value to be a string that starts with `prefix`.
    #[inline]
    pub fn matches_prefix(self, prefix: &CStr) -> EntitlementCheck {
        self.check(4, Parameter::String(prefix.to_owned()))
    }

    /// Requires the selected value to be a Boolean equal to `value`.
    #[inline]
    pub fn matches_bool(self, value: bool) -> EntitlementCheck {
        self.check(5, Parameter::Bool(value))
    }

    /// Requires the selected value to be an integer equal to `value`.
    #[inline]
    pub fn matches_int(self, value: i64) -> EntitlementCheck {
        self.check(7, Parameter::Int(value))
    }

    /// Requires the selected value to be a string equal to `value`, or a list of strings with an
    /// element equal to `value`.
    #[inline]
    pub fn allows_string(self, value: &CStr) -> EntitlementCheck {
        self.check(6, Parameter::String(value.to_owned()))
    }

    /// Requires the selected value to be a string that starts with `prefix`, or a list of strings
    /// with an element that starts with `prefix`.
    ///
    /// This is Apple's "string prefix value allowed" operation, code 8. Apple documents that a
    /// list passes only when an element equals `prefix`, but libxpc on macOS 26 matches list
    /// elements by prefix. A release that follows the documentation accepts fewer peers, never
    /// more.
    #[inline]
    pub fn allows_prefix(self, prefix: &CStr) -> EntitlementCheck {
        self.check(8, Parameter::String(prefix.to_owned()))
    }

    /// Requires the selected value to be an integer equal to `value`, or a list of integers with
    /// an element equal to `value`.
    #[inline]
    pub fn allows_int(self, value: i64) -> EntitlementCheck {
        self.check(10, Parameter::Int(value))
    }

    /// Requires the selected value to have the type `ty`.
    #[inline]
    pub fn is_type(self, ty: EntitlementType) -> EntitlementCheck {
        self.check(11, Parameter::Int(ty as i64))
    }

    fn then(mut self, code: i64, parameter: Parameter) -> Self {
        self.operations.push(Operation { code, parameter });
        self
    }

    fn check(self, code: i64, parameter: Parameter) -> EntitlementCheck {
        self.then(code, parameter).into()
    }
}

/// A finished entitlement query, for
/// [`LightweightRequirementBuilder::entitlement`].
///
/// An [`EntitlementQuery`] method that tests the selected value returns one. A query also converts
/// into one that checks only that the selected entitlement exists.
#[derive(Clone, Debug, PartialEq, Eq)]
#[must_use = "a check does nothing until a requirement builder takes it"]
pub struct EntitlementCheck {
    operations: Vec<Operation>,
}

impl EntitlementCheck {
    /// Returns the value of Apple's `$query` operator, an array with one `[code, parameter]`
    /// array for each operation.
    fn encode(&self) -> Result<Retained<Array>, LightweightRequirementError> {
        let mut query = Array::builder();
        for Operation { code, parameter } in &self.operations {
            // An empty prefix matches every string, so it fails closed like an empty identifier
            if matches!(code, 4 | 8)
                && matches!(parameter, Parameter::String(value) if value.is_empty())
            {
                return Err(LightweightRequirementError::EmptyValue);
            }
            let operation = Array::builder().push(*code);
            let operation = match parameter {
                Parameter::String(value) => operation.push(value),
                Parameter::Int(value) => operation.push(*value),
                Parameter::Bool(value) => operation.push(*value),
            };
            query = query.push(operation.build());
        }
        Ok(query.build())
    }
}

impl From<EntitlementQuery> for EntitlementCheck {
    #[inline]
    fn from(query: EntitlementQuery) -> Self {
        Self {
            operations: query.operations,
        }
    }
}

/// The type of an entitlement's value, for [`EntitlementQuery::is_type`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum EntitlementType {
    /// A dictionary.
    Dictionary = 1,
    /// An array.
    Array = 2,
    /// An integer.
    Integer = 3,
    /// A string.
    String = 4,
    /// A Boolean.
    Bool = 5,
}

/// Why a [`LightweightRequirement`] couldn't be built.
///
/// libxpc can still reject a requirement that builds. The connection builder reports that as an
/// [`io::Error`](std::io::Error).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum LightweightRequirementError {
    /// A builder had no facts, or [`all`](LightweightRequirement::all) or
    /// [`any`](LightweightRequirement::any) had no requirements.
    EmptyRequirement,
    /// A fact took an empty [`Condition::OneOf`].
    EmptyCondition,
    /// A team identifier, signing identifier, code directory hash or entitlement prefix was empty.
    EmptyValue,
}

impl fmt::Display for LightweightRequirementError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::EmptyRequirement => "the requirement has no facts or requirements",
            Self::EmptyCondition => "a fact has an empty list of accepted values",
            Self::EmptyValue => "a fact has an empty string, hash or prefix as a value",
        })
    }
}

impl Error for LightweightRequirementError {}

#[cfg(test)]
mod tests;
