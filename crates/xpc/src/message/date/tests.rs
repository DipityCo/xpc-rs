use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::Date;

#[test]
fn conversions() {
    assert_eq!(Date::from_unix_nanos(-1_500).unix_nanos(), -1_500);

    let before = UNIX_EPOCH - Duration::from_secs(86_400);
    let date = Date::from_system_time(before).unwrap();
    assert_eq!(date.unix_nanos(), -86_400_000_000_000);
    assert_eq!(date.to_system_time(), before);

    let after = UNIX_EPOCH + Duration::new(1_700_000_000, 123);
    assert_eq!(
        Date::from_system_time(after).unwrap().to_system_time(),
        after
    );
    assert!(Date::from_system_time(UNIX_EPOCH + Duration::from_secs(300 * 365 * 86_400)).is_none());
    assert!(Date::from_system_time(UNIX_EPOCH - Duration::from_secs(300 * 365 * 86_400)).is_none());
    assert!(Date::from_system_time(UNIX_EPOCH - Duration::from_secs(600 * 365 * 86_400)).is_none());

    for extreme in [i64::MIN, i64::MAX] {
        let time = Date::from_unix_nanos(extreme).to_system_time();
        assert_eq!(Date::from_system_time(time).unwrap().unix_nanos(), extreme);
    }

    let skew = SystemTime::now().duration_since(Date::now().to_system_time());
    assert!(skew.unwrap_or_default() < Duration::from_secs(5));
}
