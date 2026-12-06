use std::{mem, panic, thread};

use libxpc_sys::xpc_transaction_end;

use super::Transaction;
use crate::tests::{in_child, signal_from_child};

const SIGILL: i32 = 4;
const SIGTRAP: i32 = 5;

/// libxpc traps an end with no transaction open, as `SIGTRAP` on Apple silicon and `SIGILL` on
/// Intel. It doesn't expose the count, so each child ends one more transaction than it began, and
/// a trap shows the count was back at zero.
fn traps(test: &str) -> bool {
    matches!(signal_from_child(test), Some(SIGTRAP | SIGILL))
}

fn end_one_more() {
    // SAFETY: The call takes no arguments. An unmatched end traps, which the parent expects
    unsafe { xpc_transaction_end() };
}

#[test]
fn a_transaction_is_free_to_hold() {
    assert_eq!(mem::size_of::<Transaction>(), 0);
}

#[test]
fn guards_also_run_in_the_test_process() {
    // A child that traps never writes its coverage data
    let busy = Transaction::begin();
    drop(busy.clone());
}

#[test]
fn an_unmatched_end_traps() {
    if !in_child() {
        assert!(traps("service::tests::an_unmatched_end_traps"));
        return;
    }
    end_one_more();
}

#[test]
fn a_guard_holds_its_transaction() {
    if !in_child() {
        assert!(!traps("service::tests::a_guard_holds_its_transaction"));
        return;
    }
    mem::forget(Transaction::begin());
    end_one_more();
}

#[test]
fn nested_and_cloned_guards_end_their_own() {
    if !in_child() {
        assert!(traps(
            "service::tests::nested_and_cloned_guards_end_their_own"
        ));
        return;
    }
    let outer = Transaction::begin();
    let inner = Transaction::begin();
    let clone = inner.clone();
    drop(outer);
    drop(clone);
    drop(inner);
    end_one_more();
}

#[test]
fn a_guard_ends_on_every_way_out() {
    fn fails() -> Result<(), ()> {
        let _busy = Transaction::begin();
        Err(())?;
        Ok(())
    }

    if !in_child() {
        assert!(traps("service::tests::a_guard_ends_on_every_way_out"));
        return;
    }
    assert!(fails().is_err());
    let unwound = panic::catch_unwind(|| {
        let _busy = Transaction::begin();
        panic!("unwinds past the guard");
    });
    assert!(unwound.is_err());
    end_one_more();
}

#[test]
fn a_guard_ends_on_another_thread() {
    if !in_child() {
        assert!(traps("service::tests::a_guard_ends_on_another_thread"));
        return;
    }
    let busy = Transaction::begin();
    thread::spawn(move || drop(busy)).join().unwrap();
    end_one_more();
}
