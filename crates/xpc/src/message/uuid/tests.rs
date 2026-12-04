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
fn formatting_passes_on_write_errors() {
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
fn display_is_the_hyphenated_form() {
    let uuid = Uuid::new([
        0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef, 0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd,
        0xef,
    ]);
    assert_eq!(format!("{uuid}"), "01234567-89ab-cdef-0123-456789abcdef");
    assert_eq!(
        format!("{uuid:>38}|{uuid:-<38}|"),
        "  01234567-89ab-cdef-0123-456789abcdef|01234567-89ab-cdef-0123-456789abcdef--|"
    );
}

#[test]
fn bytes_round_trip() {
    let bytes = *b"0123456789abcdef";
    assert_eq!(Uuid::new(bytes).as_bytes(), &bytes);
}
