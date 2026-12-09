//! Values a peer's entitlement can be compared with.

use crate::{
    message::{AsValue, Bool, Int64, String},
    rc::{Retained, XpcObject},
};

/// A value that [`Requirement::entitlement_value`](super::Requirement::entitlement_value)
/// compares an entitlement with. libxpc accepts a [`Bool`], a [`String`](crate::message::String)
/// or an [`Int64`], and so does this trait.
///
/// It's sealed, so only those types and their [`Retained`] forms implement it.
pub trait EntitlementValue: AsValue + sealed::Sealed {}

mod sealed {
    pub trait Sealed {}
}

macro_rules! entitlement_values {
    ($($ty:ty),*) => {
        $(
            impl sealed::Sealed for $ty {}
            impl EntitlementValue for $ty {}
        )*
    };
}

entitlement_values!(Bool, String, Int64);

impl<T: EntitlementValue + XpcObject> sealed::Sealed for Retained<T> {}
impl<T: EntitlementValue + XpcObject> EntitlementValue for Retained<T> {}
