use super::Uuid;

/// Counts its writes, and fails once it has accepted `ok` of them.
struct FailAfter {
    ok: usize,
    writes: usize,
}

impl std::fmt::Write for FailAfter {
    fn write_str(&mut self, _: &str) -> std::fmt::Result {
        if self.writes == self.ok {
            return Err(std::fmt::Error);
        }
        self.writes += 1;
        Ok(())
    }
}

#[test]
fn debug_passes_on_write_errors() {
    use std::fmt::Write;

    let uuid = Uuid::new([0xab; 16]);
    let mut counter = FailAfter {
        ok: usize::MAX,
        writes: 0,
    };
    write!(counter, "{uuid:?}").unwrap();
    for ok in 0..counter.writes {
        assert!(write!(FailAfter { ok, writes: 0 }, "{uuid:?}").is_err());
    }
}

#[test]
fn bytes_round_trip() {
    let bytes = *b"0123456789abcdef";
    assert_eq!(Uuid::new(bytes).as_bytes(), &bytes);
}
