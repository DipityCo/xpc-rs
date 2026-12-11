//! Encoding tests. They compare each requirement with the dictionary Apple documents and never
//! evaluate one against a peer. `peers` holds the tests that do.

mod peers;

use std::{
    collections::HashSet,
    error::Error,
    ffi::{CStr, CString},
};

use super::{
    Condition, EntitlementCheck, EntitlementQuery, EntitlementType, LightweightRequirement,
    LightweightRequirementError, ValidationCategory,
};
use crate::{
    connection::Requirement,
    low_level::PeerRequirement,
    message::{Array, Dictionary},
    rc::Retained,
};

fn fact(requirement: &LightweightRequirement) -> &Dictionary {
    requirement.as_ref()
}

fn identifier(identifier: &CStr) -> LightweightRequirement {
    LightweightRequirement::builder()
        .signing_identifier(identifier)
        .build()
        .unwrap()
}

/// Returns `{ "$in": values }`.
fn one_of(values: Retained<Array>) -> Retained<Dictionary> {
    Dictionary::builder().insert(c"$in", values).build()
}

/// Returns an `$and-array` or `$or-array` element that holds `dict`.
fn and(dict: &Dictionary) -> Retained<Array> {
    Array::builder().push(c"$and").push(dict).build()
}

/// Returns the `$query` array of `check`.
fn query(check: EntitlementCheck) -> Retained<Array> {
    check.encode().unwrap()
}

fn operation<V: crate::message::ToValue<Error = std::convert::Infallible>>(
    code: i64,
    parameter: V,
) -> Retained<Array> {
    Array::builder().push(code).push(parameter).build()
}

#[test]
fn each_fact_encodes_a_plain_value() {
    let hash = [0xab_u8; 20];
    let requirement = LightweightRequirement::builder()
        .team_identifier(c"8XCUU22SN2")
        .signing_identifier(c"com.example.app")
        .validation_category(ValidationCategory::DeveloperId)
        .cdhash(&hash[..])
        .is_init_proc(false)
        .is_sip_protected(true)
        .on_system_volume(true)
        .on_authorized_authapfs_volume(false)
        .build()
        .unwrap();

    let expected = Dictionary::builder()
        .insert(c"team-identifier", c"8XCUU22SN2")
        .insert(c"signing-identifier", c"com.example.app")
        .insert(c"validation-category", 6_i64)
        .insert(c"cdhash", &hash[..])
        .insert(c"is-init-proc", false)
        .insert(c"is-sip-protected", true)
        .insert(c"on-system-volume", true)
        .insert(c"on-authorized-authapfs-volume", false)
        .build();
    assert_eq!(fact(&requirement), &*expected);

    assert_eq!(
        expected.get_as::<&CStr>(c"team-identifier"),
        Some(c"8XCUU22SN2")
    );
    assert_eq!(expected.get_as::<i64>(c"validation-category"), Some(6));
    assert_eq!(expected.get_as::<&[u8]>(c"cdhash"), Some(&hash[..]));
    assert_eq!(expected.get_as::<bool>(c"is-init-proc"), Some(false));
}

#[test]
fn a_hash_array_converts_into_a_condition() {
    let hash = [7_u8; 20];
    let from_array = LightweightRequirement::builder().cdhash(&hash).build();
    let from_slice = LightweightRequirement::builder().cdhash(&hash[..]).build();
    assert_eq!(from_array, from_slice);
    assert_eq!(
        fact(&from_array.unwrap()).get_as::<&[u8]>(c"cdhash"),
        Some(&hash[..])
    );
}

#[test]
fn owned_strings_and_hashes_convert_into_a_condition() {
    let team = CString::new("8XCUU22SN2").unwrap();
    let identifier = CString::new("com.example.app").unwrap();
    let hash = vec![7_u8; 20];
    let from_owned = LightweightRequirement::builder()
        .team_identifier(&team)
        .signing_identifier(&identifier)
        .cdhash(&hash)
        .build();
    let from_borrowed = LightweightRequirement::builder()
        .team_identifier(c"8XCUU22SN2")
        .signing_identifier(c"com.example.app")
        .cdhash(&hash[..])
        .build();
    assert_eq!(from_owned, from_borrowed);

    let expected = from_owned.unwrap();
    let expected = fact(&expected);
    assert_eq!(expected.len(), 3);
    assert_eq!(expected.get_as::<&CStr>(c"team-identifier"), Some(&*team));
    assert_eq!(
        expected.get_as::<&CStr>(c"signing-identifier"),
        Some(&*identifier)
    );
    assert_eq!(expected.get_as::<&[u8]>(c"cdhash"), Some(&hash[..]));
}

#[test]
fn each_fact_encodes_a_list_as_in() {
    let (first, second) = ([1_u8; 20], [2_u8; 20]);
    let requirement = LightweightRequirement::builder()
        .team_identifier(Condition::OneOf(vec![c"AAAAAAAAAA", c"BBBBBBBBBB"]))
        .signing_identifier(Condition::OneOf(vec![c"com.example.a", c"com.example.b"]))
        .validation_category(Condition::OneOf(vec![
            ValidationCategory::AppStore,
            ValidationCategory::DeveloperId,
        ]))
        .cdhash(Condition::OneOf(vec![&first[..], &second[..]]))
        .build()
        .unwrap();

    let teams = Array::builder()
        .push(c"AAAAAAAAAA")
        .push(c"BBBBBBBBBB")
        .build();
    let identifiers = Array::builder()
        .push(c"com.example.a")
        .push(c"com.example.b")
        .build();
    let categories = Array::builder().push(4_i64).push(6_i64).build();
    let hashes = Array::builder().push(&first[..]).push(&second[..]).build();
    let expected = Dictionary::builder()
        .insert(c"team-identifier", one_of(teams))
        .insert(c"signing-identifier", one_of(identifiers))
        .insert(c"validation-category", one_of(categories))
        .insert(c"cdhash", one_of(hashes))
        .build();
    assert_eq!(fact(&requirement), &*expected);
}

#[test]
fn validation_categories_have_apples_values() {
    let categories = [
        (ValidationCategory::OperatingSystem, 1),
        (ValidationCategory::TestFlight, 2),
        (ValidationCategory::Development, 3),
        (ValidationCategory::AppStore, 4),
        (ValidationCategory::Enterprise, 5),
        (ValidationCategory::DeveloperId, 6),
        (ValidationCategory::Other, 10),
    ];
    for (category, value) in categories {
        let requirement = LightweightRequirement::builder()
            .validation_category(category)
            .build()
            .unwrap();
        assert_eq!(
            fact(&requirement).get_as::<i64>(c"validation-category"),
            Some(value),
            "{category:?}"
        );
        assert_eq!(fact(&requirement).len(), 1);
    }
    let distinct: HashSet<_> = categories.iter().map(|(category, _)| *category).collect();
    assert_eq!(distinct.len(), categories.len());
}

#[test]
fn the_issues_example_encodes_as_an_or_array() {
    let ours = LightweightRequirement::builder()
        .validation_category(ValidationCategory::DeveloperId)
        .team_identifier(c"8XCUU22SN2")
        .signing_identifier(c"com.example.app")
        .build()
        .unwrap();
    let system = LightweightRequirement::builder()
        .validation_category(ValidationCategory::OperatingSystem)
        .build()
        .unwrap();
    let either = LightweightRequirement::any([ours, system]).unwrap();

    let ours = Dictionary::builder()
        .insert(c"validation-category", 6_i64)
        .insert(c"team-identifier", c"8XCUU22SN2")
        .insert(c"signing-identifier", c"com.example.app")
        .build();
    let system = Dictionary::builder()
        .insert(c"validation-category", 1_i64)
        .build();
    let expected = Dictionary::builder()
        .insert(
            c"$or-array",
            Array::builder().push(and(&ours)).push(and(&system)).build(),
        )
        .build();
    assert_eq!(fact(&either), &*expected);
}

#[test]
fn combinations_keep_each_inputs_grouping() {
    let (a, b, c) = (
        identifier(c"com.example.a"),
        identifier(c"com.example.b"),
        identifier(c"com.example.c"),
    );
    let fact_of = |identifier: &CStr| {
        Dictionary::builder()
            .insert(c"signing-identifier", identifier)
            .build()
    };
    let (dict_a, dict_b, dict_c) = (
        fact_of(c"com.example.a"),
        fact_of(c"com.example.b"),
        fact_of(c"com.example.c"),
    );

    // (a and b) or c
    let both = LightweightRequirement::all([&a, &b]).unwrap();
    let nested = LightweightRequirement::any([&both, &c]).unwrap();
    let expected_both = Dictionary::builder()
        .insert(
            c"$and-array",
            Array::builder()
                .push(and(&dict_a))
                .push(and(&dict_b))
                .build(),
        )
        .build();
    assert_eq!(fact(&both), &*expected_both);
    let expected = Dictionary::builder()
        .insert(
            c"$or-array",
            Array::builder()
                .push(and(&expected_both))
                .push(and(&dict_c))
                .build(),
        )
        .build();
    assert_eq!(fact(&nested), &*expected);

    // (a or b) and c
    let either = LightweightRequirement::any([&a, &b]).unwrap();
    let nested = LightweightRequirement::all([&either, &c]).unwrap();
    let expected_either = Dictionary::builder()
        .insert(
            c"$or-array",
            Array::builder()
                .push(and(&dict_a))
                .push(and(&dict_b))
                .build(),
        )
        .build();
    let expected = Dictionary::builder()
        .insert(
            c"$and-array",
            Array::builder()
                .push(and(&expected_either))
                .push(and(&dict_c))
                .build(),
        )
        .build();
    assert_eq!(fact(&nested), &*expected);

    // One input still gets its own element
    let single = LightweightRequirement::any([a.clone()]).unwrap();
    let expected = Dictionary::builder()
        .insert(c"$or-array", Array::builder().push(and(&dict_a)).build())
        .build();
    assert_eq!(fact(&single), &*expected);

    // Owned and borrowed inputs encode alike
    assert_eq!(
        LightweightRequirement::all([a.clone(), b.clone()]).unwrap(),
        both
    );
    assert_ne!(both, either);
}

#[test]
fn a_repeated_fact_keeps_every_condition() {
    let requirement = LightweightRequirement::builder()
        .validation_category(ValidationCategory::DeveloperId)
        .team_identifier(c"A")
        .team_identifier(c"B")
        .build()
        .unwrap();

    let team = |team: &CStr| {
        Dictionary::builder()
            .insert(c"team-identifier", team)
            .build()
    };
    let expected = Dictionary::builder()
        .insert(c"validation-category", 6_i64)
        .insert(
            c"$and-array",
            Array::builder()
                .push(and(&team(c"A")))
                .push(and(&team(c"B")))
                .build(),
        )
        .build();
    assert_eq!(fact(&requirement), &*expected);
    assert!(!fact(&requirement).contains_key(c"team-identifier"));
}

#[test]
fn several_repeated_facts_share_one_and_array_in_call_order() {
    let requirement = LightweightRequirement::builder()
        .signing_identifier(c"com.example.a")
        .is_init_proc(false)
        .team_identifier(c"A")
        .signing_identifier(Condition::OneOf(vec![c"com.example.a", c"com.example.b"]))
        .team_identifier(c"B")
        .signing_identifier(c"com.example.c")
        .build()
        .unwrap();

    let identifiers = Array::builder()
        .push(c"com.example.a")
        .push(c"com.example.b")
        .build();
    let elements = Array::builder()
        .push(and(&Dictionary::builder()
            .insert(c"signing-identifier", c"com.example.a")
            .build()))
        .push(and(&Dictionary::builder()
            .insert(c"team-identifier", c"A")
            .build()))
        .push(and(&Dictionary::builder()
            .insert(c"signing-identifier", one_of(identifiers))
            .build()))
        .push(and(&Dictionary::builder()
            .insert(c"team-identifier", c"B")
            .build()))
        .push(and(&Dictionary::builder()
            .insert(c"signing-identifier", c"com.example.c")
            .build()))
        .build();
    let expected = Dictionary::builder()
        .insert(c"is-init-proc", false)
        .insert(c"$and-array", elements)
        .build();
    assert_eq!(fact(&requirement), &*expected);
}

#[test]
fn each_query_operation_encodes_its_code_and_parameter() {
    let key = || EntitlementQuery::key(c"com.example.key");
    let select = operation(1, c"com.example.key");

    let cases = [
        (key().matches_string(c"read"), operation(3, c"read")),
        (key().matches_prefix(c"re"), operation(4, c"re")),
        (key().matches_bool(true), operation(5, true)),
        (key().matches_bool(false), operation(5, false)),
        (key().allows_string(c"read"), operation(6, c"read")),
        (key().matches_int(-7), operation(7, -7_i64)),
        (key().allows_prefix(c"re"), operation(8, c"re")),
        (key().allows_int(9), operation(10, 9_i64)),
        (
            key().is_type(EntitlementType::Dictionary),
            operation(11, 1_i64),
        ),
        (key().is_type(EntitlementType::Array), operation(11, 2_i64)),
        (
            key().is_type(EntitlementType::Integer),
            operation(11, 3_i64),
        ),
        (key().is_type(EntitlementType::String), operation(11, 4_i64)),
        (key().is_type(EntitlementType::Bool), operation(11, 5_i64)),
    ];
    for (check, expected) in cases {
        let expected = Array::builder().push(&select).push(expected).build();
        assert_eq!(query(check.clone()), expected, "{check:?}");
    }

    let types: HashSet<_> = [
        EntitlementType::Dictionary,
        EntitlementType::Array,
        EntitlementType::Integer,
        EntitlementType::String,
        EntitlementType::Bool,
    ]
    .into();
    assert_eq!(types.len(), 5);
}

#[test]
fn a_query_encodes_its_operations_in_order() {
    let check = EntitlementQuery::key(c"com.example.config")
        .select_key(c"permissions")
        .select_key(c"network")
        .matches_string(c"read");

    let expected = Array::builder()
        .push(operation(1, c"com.example.config"))
        .push(operation(1, c"permissions"))
        .push(operation(1, c"network"))
        .push(operation(3, c"read"))
        .build();
    assert_eq!(query(check), expected);
}

#[test]
fn an_existence_check_and_a_value_check_encode_differently() {
    let access = EntitlementQuery::key(c"com.example.access");
    let exists = access.clone().exists();
    let granted = access.matches_bool(true);

    let select = operation(1, c"com.example.access");
    assert_eq!(
        query(exists.clone()),
        Array::builder().push(&select).build()
    );
    assert_eq!(
        query(granted.clone()),
        Array::builder()
            .push(&select)
            .push(operation(5, true))
            .build()
    );
    assert_ne!(exists, granted);
    assert_ne!(exists, EntitlementQuery::key(c"com.example.other").exists());
}

#[test]
fn the_builder_encodes_a_check_under_the_entitlements_fact() {
    let requirement = LightweightRequirement::builder()
        .entitlement(EntitlementQuery::key(c"com.example.helper-access").matches_bool(true))
        .build()
        .unwrap();

    let steps = Array::builder()
        .push(operation(1, c"com.example.helper-access"))
        .push(operation(5, true))
        .build();
    let expected = Dictionary::builder()
        .insert(
            c"entitlements",
            Dictionary::builder().insert(c"$query", steps).build(),
        )
        .build();
    assert_eq!(fact(&requirement), &*expected);

    let exists = LightweightRequirement::builder()
        .entitlement(EntitlementQuery::key(c"com.example.helper-access").exists())
        .build()
        .unwrap();
    let steps = Array::builder()
        .push(operation(1, c"com.example.helper-access"))
        .build();
    let expected = Dictionary::builder()
        .insert(
            c"entitlements",
            Dictionary::builder().insert(c"$query", steps).build(),
        )
        .build();
    assert_eq!(fact(&exists), &*expected);
}

#[test]
fn two_checks_in_one_builder_keep_both_queries() {
    let requirement = LightweightRequirement::builder()
        .entitlement(EntitlementQuery::key(c"com.example.first").exists())
        .entitlement(EntitlementQuery::key(c"com.example.second").matches_int(2))
        .build()
        .unwrap();

    let entitlements = |steps: Retained<Array>| {
        Dictionary::builder()
            .insert(
                c"entitlements",
                Dictionary::builder().insert(c"$query", steps).build(),
            )
            .build()
    };
    let first = Array::builder()
        .push(operation(1, c"com.example.first"))
        .build();
    let second = Array::builder()
        .push(operation(1, c"com.example.second"))
        .push(operation(7, 2_i64))
        .build();
    let expected = Dictionary::builder()
        .insert(
            c"$and-array",
            Array::builder()
                .push(and(&entitlements(first)))
                .push(and(&entitlements(second)))
                .build(),
        )
        .build();
    assert_eq!(fact(&requirement), &*expected);
}

#[test]
fn empty_requirements_fail_at_construction() {
    let none: [LightweightRequirement; 0] = [];
    assert_eq!(
        LightweightRequirement::builder().build(),
        Err(LightweightRequirementError::EmptyRequirement)
    );
    assert_eq!(
        LightweightRequirement::all(&none),
        Err(LightweightRequirementError::EmptyRequirement)
    );
    assert_eq!(
        LightweightRequirement::any(none),
        Err(LightweightRequirementError::EmptyRequirement)
    );
}

#[test]
fn an_empty_list_fails_at_build() {
    let builder = LightweightRequirement::builder;
    for requirement in [
        builder().team_identifier(Condition::OneOf(vec![])).build(),
        builder()
            .signing_identifier(Condition::OneOf(vec![]))
            .build(),
        builder()
            .validation_category(Condition::OneOf(vec![]))
            .build(),
        builder().cdhash(Condition::OneOf(vec![])).build(),
        // Another fact doesn't hide the empty list
        builder()
            .is_init_proc(false)
            .team_identifier(Condition::OneOf(vec![]))
            .signing_identifier(c"com.example.app")
            .build(),
    ] {
        assert_eq!(
            requirement,
            Err(LightweightRequirementError::EmptyCondition)
        );
    }
}

#[test]
fn an_empty_string_or_hash_fails_at_build() {
    let builder = LightweightRequirement::builder;
    let empty = CString::default();
    for requirement in [
        builder().team_identifier(c"").build(),
        builder().team_identifier(&empty).build(),
        builder()
            .team_identifier(Condition::OneOf(vec![c"8XCUU22SN2", c""]))
            .build(),
        builder().signing_identifier(c"").build(),
        builder()
            .signing_identifier(Condition::OneOf(vec![c"", c"com.example.app"]))
            .build(),
        builder().cdhash(&[]).build(),
        builder().cdhash(&Vec::new()).build(),
        builder()
            .cdhash(Condition::OneOf(vec![&[1_u8; 20][..], &[]]))
            .build(),
        // Another fact doesn't hide the empty value
        builder()
            .is_init_proc(false)
            .team_identifier(c"")
            .signing_identifier(c"com.example.app")
            .build(),
    ] {
        assert_eq!(requirement, Err(LightweightRequirementError::EmptyValue));
    }
}

#[test]
fn an_empty_prefix_fails_at_build() {
    let key = || EntitlementQuery::key(c"com.example.role");
    for check in [key().matches_prefix(c""), key().allows_prefix(c"")] {
        assert_eq!(
            LightweightRequirement::builder().entitlement(check).build(),
            Err(LightweightRequirementError::EmptyValue)
        );
    }
}

#[test]
fn build_reports_the_first_error() {
    let empty_prefix = EntitlementQuery::key(c"com.example.role").matches_prefix(c"");
    assert_eq!(
        LightweightRequirement::builder()
            .team_identifier(Condition::OneOf(vec![]))
            .entitlement(empty_prefix.clone())
            .build(),
        Err(LightweightRequirementError::EmptyCondition)
    );
    assert_eq!(
        LightweightRequirement::builder()
            .entitlement(empty_prefix)
            .team_identifier(Condition::OneOf(vec![]))
            .build(),
        Err(LightweightRequirementError::EmptyValue)
    );
    assert_eq!(
        LightweightRequirement::builder()
            .signing_identifier(c"")
            .team_identifier(Condition::OneOf(vec![]))
            .build(),
        Err(LightweightRequirementError::EmptyValue)
    );
    assert_eq!(
        LightweightRequirement::builder()
            .team_identifier(Condition::OneOf(vec![]))
            .signing_identifier(c"")
            .build(),
        Err(LightweightRequirementError::EmptyCondition)
    );
}

#[test]
fn errors_describe_themselves() {
    let errors = [
        LightweightRequirementError::EmptyRequirement,
        LightweightRequirementError::EmptyCondition,
        LightweightRequirementError::EmptyValue,
    ];
    let messages: HashSet<_> = errors.iter().map(ToString::to_string).collect();
    assert_eq!(messages.len(), errors.len());
    for error in errors {
        let error: Box<dyn Error> = Box::new(error);
        assert!(error.source().is_none());
        assert_ne!(format!("{error:?}"), "");
    }
}

#[test]
fn a_requirement_converts_into_a_peer_requirement() {
    let requirement = identifier(c"com.example.app");
    let Requirement(PeerRequirement::Lightweight(dict)) = Requirement::from(&requirement) else {
        panic!("a typed requirement is a lightweight code requirement");
    };
    assert!(std::ptr::eq(dict, fact(&requirement)));
}

#[test]
fn builders_and_conditions_clone_and_print() {
    let builder = LightweightRequirement::builder().team_identifier(c"A");
    let copy = builder.clone().team_identifier(c"B").build().unwrap();
    let original = builder.build().unwrap();
    assert_eq!(
        fact(&original).get_as::<&CStr>(c"team-identifier"),
        Some(c"A")
    );
    assert!(fact(&copy).contains_key(c"$and-array"));
    assert!(format!("{original:?}").contains("team-identifier"));
    assert!(format!("{:?}", LightweightRequirement::builder()).contains("facts"));

    let condition = Condition::from(c"A");
    assert_eq!(condition.clone(), Condition::Equals(c"A"));
    assert_ne!(condition, Condition::OneOf(vec![c"A"]));
    assert!(format!("{condition:?}").contains("Equals"));
    assert!(format!("{:?}", EntitlementQuery::key(c"k")).contains("operations"));
}
