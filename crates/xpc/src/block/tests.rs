use std::{
    ffi::{CStr, c_char, c_void},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use super::{with_stack_applier_block, with_stack_block, with_stack_void_block};
use crate::{
    message::Int64,
    object::Object,
    tests::{SIGABRT, in_child, signal_from_child},
};

unsafe extern "C" {
    fn _Block_copy(block: *const c_void) -> *mut c_void;
    fn _Block_release(block: *const c_void);
    fn _Block_signature(block: *const c_void) -> *const c_char;
}

struct CountDrops(Arc<AtomicUsize>);

impl Drop for CountDrops {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

unsafe fn call(block: *mut c_void, event: &Object) {
    #[repr(C)]
    struct Header {
        isa: *const c_void,
        flags: i32,
        reserved: i32,
        invoke: unsafe extern "C" fn(*mut c_void, *mut c_void),
    }
    let header = block.cast::<Header>();
    unsafe { ((*header).invoke)(block, event.as_ptr()) };
}

#[test]
fn the_copy_owns_the_handler() {
    let drops = Arc::new(AtomicUsize::new(0));
    let calls = Arc::new(AtomicUsize::new(0));
    let guard = CountDrops(drops.clone());
    let counter = calls.clone();
    let event = Int64::new(1);

    let copy = with_stack_block(
        move |_: &Object| {
            let _ = &guard;
            counter.fetch_add(1, Ordering::SeqCst);
        },
        |block| unsafe { _Block_copy(block) },
    );
    assert_eq!(drops.load(Ordering::SeqCst), 0);

    unsafe {
        call(copy, event.as_object());
        call(copy, event.as_object());
        let again = _Block_copy(copy);
        _Block_release(copy);
        assert_eq!(drops.load(Ordering::SeqCst), 0);
        _Block_release(again);
    }
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert_eq!(drops.load(Ordering::SeqCst), 1);
}

#[test]
fn copying_one_stack_block_twice_aborts() {
    if !in_child() {
        let signal = signal_from_child("block::tests::copying_one_stack_block_twice_aborts");
        assert_eq!(signal, Some(SIGABRT));
        return;
    }

    let guard = CountDrops(Arc::new(AtomicUsize::new(0)));
    with_stack_block(
        move |_: &Object| {
            let _ = &guard;
        },
        |block| unsafe {
            _Block_copy(block);
            _Block_copy(block);
        },
    );
}

fn counting(drops: &Arc<AtomicUsize>) -> impl Fn(&Object) + use<> {
    let guard = CountDrops(drops.clone());
    move |_: &Object| {
        let _ = &guard;
    }
}

#[test]
fn the_handler_drops_once_whether_or_not_it_is_copied() {
    let drops = Arc::new(AtomicUsize::new(0));
    let copy: fn(*mut c_void) -> *mut c_void = |block| unsafe { _Block_copy(block) };
    let keep: fn(*mut c_void) -> *mut c_void = |_| std::ptr::null_mut();

    let copied = with_stack_block(counting(&drops), copy);
    assert_eq!(drops.load(Ordering::SeqCst), 0);
    unsafe { _Block_release(copied) };
    assert_eq!(drops.load(Ordering::SeqCst), 1);

    let _ = with_stack_block(counting(&drops), keep);
    assert_eq!(drops.load(Ordering::SeqCst), 2);
}

#[test]
fn over_aligned_handlers_are_boxed() {
    #[repr(align(64))]
    struct Aligned(u8);

    let aligned = Aligned(7);
    let event = Int64::new(1);
    let seen = Arc::new(AtomicUsize::new(0));
    let counter = seen.clone();
    let copy = with_stack_block(
        move |_: &Object| {
            // Naming the whole value makes the closure capture it, not just its `u8` field
            let aligned = &aligned;
            counter.store(usize::from(aligned.0), Ordering::SeqCst);
        },
        |block| unsafe { _Block_copy(block) },
    );
    unsafe {
        call(copy, event.as_object());
        _Block_release(copy);
    }
    assert_eq!(seen.load(Ordering::SeqCst), 7);
}

#[test]
fn blocks_carry_clang_encodings() {
    let encoding = |block: *mut c_void| unsafe { CStr::from_ptr(_Block_signature(block)) };
    assert_eq!(with_stack_block(|_: &Object| {}, encoding), c"v16@?0^v8");
    assert_eq!(
        unsafe { with_stack_applier_block(|_: &CStr, _: &Object| true, encoding) },
        c"B24@?0r*8^v16"
    );
    assert_eq!(with_stack_void_block(|| {}, encoding), c"v8@?0");
}

#[test]
fn a_copied_applier_passes_each_entry_and_continues() {
    #[repr(C)]
    struct Header {
        isa: *const c_void,
        flags: i32,
        reserved: i32,
        invoke: unsafe extern "C" fn(*mut c_void, *const c_char, *mut c_void) -> bool,
    }

    #[repr(align(64))]
    struct Aligned(u8);

    let drops = Arc::new(AtomicUsize::new(0));
    let seen = Arc::new(AtomicUsize::new(0));
    let guard = CountDrops(drops.clone());
    let aligned = Aligned(7);
    let counter = seen.clone();
    let value = Int64::new(5);

    let copy = unsafe {
        with_stack_applier_block(
            move |key: &CStr, value: &Object| {
                let _ = &guard;
                let aligned = &aligned;
                assert_eq!(key, c"key");
                let n = value.downcast_ref::<Int64>().unwrap().value();
                counter.fetch_add(
                    usize::from(aligned.0) * usize::try_from(n).unwrap(),
                    Ordering::SeqCst,
                );
                true
            },
            |block| _Block_copy(block),
        )
    };
    unsafe {
        let header = copy.cast::<Header>();
        assert!(((*header).invoke)(copy, c"key".as_ptr(), value.as_ptr()));
        _Block_release(copy);
    }
    assert_eq!(seen.load(Ordering::SeqCst), 35);
    assert_eq!(drops.load(Ordering::SeqCst), 1);
}

#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "an event handler ran while another call to it was running")]
#[expect(
    clippy::undocumented_unsafe_blocks,
    reason = "the test breaks `Serial::call`'s contract on purpose"
)]
fn overlapping_handler_calls_panic_in_debug_builds() {
    use std::{cell::Cell, rc::Rc};

    use super::Serial;

    type Handler = Box<dyn FnMut(&Object)>;

    let this: Rc<Cell<*const Serial<Handler>>> = Rc::new(Cell::new(std::ptr::null()));
    let inner = this.clone();
    let serial = Serial::new(
        Box::new(move |event: &Object| unsafe { (*inner.get()).call(event) }) as Handler,
    );
    this.set(&raw const serial);
    unsafe { serial.call(Int64::new(1).as_object()) };
}
