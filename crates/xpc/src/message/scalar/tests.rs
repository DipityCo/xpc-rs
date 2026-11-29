use super::{Bool, Double, Int64, Null, Uint64};

#[test]
fn values_round_trip() {
    assert!(Bool::new(true).value());
    assert!(!Bool::new(false).value());
    assert_eq!(Int64::new(i64::MIN).value(), i64::MIN);
    assert_eq!(Int64::new(i64::MAX).value(), i64::MAX);
    assert_eq!(Uint64::new(u64::MAX).value(), u64::MAX);
    assert_eq!(Double::new(-1.5).value().to_bits(), (-1.5_f64).to_bits());
    assert!(Double::new(f64::NAN).value().is_nan());
    assert_eq!(
        Double::new(f64::INFINITY).value().to_bits(),
        f64::INFINITY.to_bits()
    );
    assert_eq!(Null::new().as_object().type_name(), c"null");
}
