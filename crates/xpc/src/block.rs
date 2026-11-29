use std::{
    cell::Cell,
    ffi::{c_char, c_int, c_ulong, c_void},
    marker::PhantomData,
    mem::{self, ManuallyDrop},
    panic::{self, AssertUnwindSafe},
    process, ptr, thread,
};

use libxpc_sys::{_NSConcreteStackBlock, xpc_object_t};

use crate::object::Object;

const BLOCK_HAS_COPY_DISPOSE: c_int = 1 << 25;
const BLOCK_HAS_SIGNATURE: c_int = 1 << 30;

/// `_Block_copy` moves a block into memory from `malloc`, which guarantees this alignment.
const MALLOC_ALIGN: usize = 16;

/// Encodes the block type `void (^)(xpc_object_t)` as clang does for C.
const SIGNATURE: &std::ffi::CStr = c"v16@?0^v8";

/// Builds a stack block that calls `handler`, and passes the block to `call` to hand to libxpc.
///
/// When libxpc copies the block with `_Block_copy`, the heap copy takes `handler` and runs it on
/// libxpc's threads. A panic in `handler` or its drop aborts the process. If libxpc never copies
/// the block, `handler` is dropped here.
#[inline]
pub(crate) fn with_stack_block<F, C, R>(handler: F, call: C) -> R
where
    F: Fn(&Object),
    C: FnOnce(*mut c_void) -> R,
{
    (Stack::<F, C, R>::WITH)(handler, call)
}

/// Boxes the handler when its alignment exceeds `MALLOC_ALIGN`, and decides this at compile time.
/// Coverage scores each instantiation separately, so a runtime branch would leave one arm unrun in
/// every instantiation.
struct Stack<F, C, R>(PhantomData<(F, C, R)>);

impl<F, C, R> Stack<F, C, R>
where
    F: Fn(&Object),
    C: FnOnce(*mut c_void) -> R,
{
    const WITH: fn(F, C) -> R = if mem::align_of::<F>() > MALLOC_ALIGN {
        Self::boxed
    } else {
        with_block::<F, C, R>
    };

    fn boxed(handler: F, call: C) -> R {
        with_block(Box::new(handler), call)
    }
}

#[repr(C)]
struct Block<F> {
    isa: *const c_void,
    flags: c_int,
    reserved: c_int,
    invoke: unsafe extern "C" fn(*const Block<F>, xpc_object_t),
    descriptor: *const c_void,
    /// Records that `_Block_copy` has moved `handler` out of this stack block.
    moved: Cell<bool>,
    handler: ManuallyDrop<F>,
}

#[repr(C)]
struct Descriptor {
    reserved: c_ulong,
    size: c_ulong,
    signature: *const c_char,
}

#[repr(C)]
struct DropDescriptor {
    reserved: c_ulong,
    size: c_ulong,
    copy: unsafe extern "C" fn(*mut c_void, *const c_void),
    dispose: unsafe extern "C" fn(*mut c_void),
    signature: *const c_char,
}

impl<F: Fn(&Object)> Block<F> {
    const DESCRIPTOR: &'static Descriptor = &Descriptor {
        reserved: 0,
        size: mem::size_of::<Self>() as c_ulong,
        signature: SIGNATURE.as_ptr(),
    };

    const DROP_DESCRIPTOR: &'static DropDescriptor = &DropDescriptor {
        reserved: 0,
        size: mem::size_of::<Self>() as c_ulong,
        copy: copy::<F>,
        dispose: dispose::<F>,
        signature: SIGNATURE.as_ptr(),
    };

    /// The block's flags and descriptor. A handler without drop glue needs no copy or dispose
    /// helpers, because the memmove in `_Block_copy` moves it completely.
    const HEADER: (c_int, *const c_void) = if mem::needs_drop::<F>() {
        let descriptor = ptr::from_ref(Self::DROP_DESCRIPTOR);
        (
            BLOCK_HAS_SIGNATURE | BLOCK_HAS_COPY_DISPOSE,
            descriptor.cast(),
        )
    } else {
        (BLOCK_HAS_SIGNATURE, ptr::from_ref(Self::DESCRIPTOR).cast())
    };
}

fn with_block<F, C, R>(handler: F, call: C) -> R
where
    F: Fn(&Object),
    C: FnOnce(*mut c_void) -> R,
{
    let (flags, descriptor) = Block::<F>::HEADER;
    let mut block = Block {
        isa: (&raw const _NSConcreteStackBlock).cast(),
        flags,
        reserved: 0,
        invoke: invoke::<F>,
        descriptor,
        moved: Cell::new(false),
        handler: ManuallyDrop::new(handler),
    };

    let result = call(ptr::from_mut(&mut block).cast());

    if !block.moved.get() {
        // SAFETY: Either no copy took the handler, or it has no drop glue and dropping it does
        // nothing. The stack block is never used again.
        unsafe { ManuallyDrop::drop(&mut block.handler) };
    }
    result
}

unsafe extern "C" fn invoke<F: Fn(&Object)>(block: *const Block<F>, event: xpc_object_t) {
    // SAFETY: libxpc calls a live copy of the block
    let handler = unsafe { &*(*block).handler };
    // SAFETY: libxpc keeps the event alive for the call
    abort_on_panic(|| handler(unsafe { Object::from_ptr(event) }));
}

/// Marks the stack block as moved, and aborts on a second copy, which would give the handler two
/// owners. `_Block_copy` has already moved the bytes, so the handler belongs to the copy.
unsafe extern "C" fn copy<F>(_dst: *mut c_void, src: *const c_void) {
    // SAFETY: `src` is the stack block being copied, which outlives the copy
    let moved = unsafe { &(*src.cast::<Block<F>>()).moved };

    if moved.replace(true) {
        abort();
    }
}

unsafe extern "C" fn dispose<F>(block: *mut c_void) {
    // SAFETY: libclosure disposes a heap copy once, after its last use
    let handler = unsafe { &mut (*block.cast::<Block<F>>()).handler };
    // SAFETY: The copy owns the handler, and nothing uses it after this
    abort_on_panic(|| unsafe { ManuallyDrop::drop(handler) });
}

/// Runs `f` and aborts the process if `f` panics. Unwinding into libxpc's C frames is undefined
/// behavior, and the unwinder's search of those frames for a catch handler can crash before any
/// abort.
#[inline]
fn abort_on_panic(f: impl FnOnce()) {
    abort_if_panicked(&panic::catch_unwind(AssertUnwindSafe(f)));
}

#[inline]
fn abort_if_panicked(result: &thread::Result<()>) {
    if result.is_err() {
        abort();
    }
}

/// Aborts the process. A coverage build first saves its profile, which an abort would discard.
pub(crate) fn abort() -> ! {
    #[cfg(coverage)]
    {
        unsafe extern "C" {
            fn __llvm_profile_write_file() -> c_int;
        }
        // SAFETY: Every coverage build links the profiler runtime that defines this
        unsafe { __llvm_profile_write_file() };
    }
    process::abort()
}

#[cfg(test)]
#[expect(
    clippy::undocumented_unsafe_blocks,
    reason = "tests call unsafe internals on inputs they build"
)]
mod tests;
