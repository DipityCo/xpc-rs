#[cfg(debug_assertions)]
use std::sync::atomic::{AtomicBool, Ordering};
use std::{
    cell::{Cell, UnsafeCell},
    ffi::{CStr, c_char, c_int, c_ulong, c_void},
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

/// Builds a stack block of type `void (^)(xpc_object_t)` that calls `handler`, and passes the
/// block to `call` to hand to libxpc.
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
    (Stack::<ObjectBlock, F, C, R>::WITH)(handler, call)
}

/// Builds a stack block of type `bool (^)(const char *, xpc_object_t)` that calls `handler` and
/// returns its result, as [`with_stack_block`] does. `xpc_dictionary_apply` takes this type, and
/// false stops it.
///
/// # Safety
///
/// `call` must hand the block only to code that calls it on this thread, one call at a time, while
/// everything `handler` borrows is alive. The block must not be called after this function returns,
/// and a copy must be released on this thread while those borrows are alive, because the release
/// drops `handler`. `xpc_dictionary_apply` calls the block only before it returns, and never
/// copies it.
#[inline]
pub(crate) unsafe fn with_stack_applier_block<F, C, R>(handler: F, call: C) -> R
where
    F: FnMut(&CStr, &Object) -> bool,
    C: FnOnce(*mut c_void) -> R,
{
    let handler = UnsafeCell::new(handler);
    // SAFETY: The caller guarantees that no two calls overlap
    let call_handler = move |key: &CStr, value: &Object| unsafe { (*handler.get())(key, value) };
    (Stack::<ApplierBlock, _, C, R>::WITH)(call_handler, call)
}

/// Builds a stack block of type `void (^)(void)` that calls `handler`, as [`with_stack_block`]
/// does.
#[inline]
pub(crate) fn with_stack_void_block<F, C, R>(handler: F, call: C) -> R
where
    F: Fn(),
    C: FnOnce(*mut c_void) -> R,
{
    (Stack::<VoidBlock, F, C, R>::WITH)(handler, call)
}

/// A block type, which decides how libxpc calls a handler of type `F`.
trait Signature<F>: Sized {
    /// The type of the block's invoke function.
    type Invoke: Copy;
    /// The block type as clang encodes it for C.
    const ENCODING: &'static CStr;
    const INVOKE: Self::Invoke;
}

/// `void (^)(xpc_object_t)`, the type of event and reply handlers.
enum ObjectBlock {}

/// `bool (^)(const char *, xpc_object_t)`, the type of `xpc_dictionary_applier_t`.
enum ApplierBlock {}

/// `void (^)(void)`, the type of `dispatch_block_t`.
enum VoidBlock {}

impl<F: Fn(&Object)> Signature<F> for ObjectBlock {
    type Invoke = unsafe extern "C" fn(*const Block<Self, F>, xpc_object_t);
    const ENCODING: &'static CStr = c"v16@?0^v8";
    const INVOKE: Self::Invoke = invoke::<F>;
}

impl<F: Fn(&CStr, &Object) -> bool> Signature<F> for ApplierBlock {
    type Invoke = unsafe extern "C" fn(*const Block<Self, F>, *const c_char, xpc_object_t) -> bool;
    const ENCODING: &'static CStr = c"B24@?0r*8^v16";
    const INVOKE: Self::Invoke = invoke_applier::<F>;
}

impl<F: Fn()> Signature<F> for VoidBlock {
    type Invoke = unsafe extern "C" fn(*const Block<Self, F>);
    const ENCODING: &'static CStr = c"v8@?0";
    const INVOKE: Self::Invoke = invoke_void::<F>;
}

/// Boxes the handler when its alignment exceeds `MALLOC_ALIGN`, and decides this at compile time.
/// Coverage scores each instantiation separately, so a runtime branch would leave one arm unrun in
/// every instantiation.
struct Stack<S, F, C, R>(PhantomData<(S, F, C, R)>);

impl<S, F, C, R> Stack<S, F, C, R>
where
    S: Signature<F> + Signature<Box<F>>,
    C: FnOnce(*mut c_void) -> R,
{
    const WITH: fn(F, C) -> R = if mem::align_of::<F>() > MALLOC_ALIGN {
        Self::boxed
    } else {
        with_block::<S, F, C, R>
    };

    fn boxed(handler: F, call: C) -> R {
        with_block::<S, Box<F>, C, R>(Box::new(handler), call)
    }
}

#[repr(C)]
struct Block<S: Signature<F>, F> {
    isa: *const c_void,
    flags: c_int,
    reserved: c_int,
    invoke: S::Invoke,
    descriptor: *const c_void,
    /// Records that `_Block_copy` has moved `handler` out of this stack block.
    moved: Cell<bool>,
    handler: ManuallyDrop<F>,
    signature: PhantomData<S>,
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

impl<S: Signature<F>, F> Block<S, F> {
    const DESCRIPTOR: &'static Descriptor = &Descriptor {
        reserved: 0,
        size: mem::size_of::<Self>() as c_ulong,
        signature: S::ENCODING.as_ptr(),
    };

    const DROP_DESCRIPTOR: &'static DropDescriptor = &DropDescriptor {
        reserved: 0,
        size: mem::size_of::<Self>() as c_ulong,
        copy: copy::<S, F>,
        dispose: dispose::<S, F>,
        signature: S::ENCODING.as_ptr(),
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

fn with_block<S, F, C, R>(handler: F, call: C) -> R
where
    S: Signature<F>,
    C: FnOnce(*mut c_void) -> R,
{
    let (flags, descriptor) = Block::<S, F>::HEADER;
    let mut block = Block::<S, F> {
        isa: (&raw const _NSConcreteStackBlock).cast(),
        flags,
        reserved: 0,
        invoke: S::INVOKE,
        descriptor,
        moved: Cell::new(false),
        handler: ManuallyDrop::new(handler),
        signature: PhantomData,
    };

    let result = call(ptr::from_mut(&mut block).cast());

    if !block.moved.get() {
        // SAFETY: Either no copy took the handler, or it has no drop glue and dropping it does
        // nothing. The stack block is never used again.
        unsafe { ManuallyDrop::drop(&mut block.handler) };
    }
    result
}

unsafe extern "C" fn invoke<F: Fn(&Object)>(
    block: *const Block<ObjectBlock, F>,
    event: xpc_object_t,
) {
    // SAFETY: libxpc calls a live copy of the block
    let handler = unsafe { &*(*block).handler };
    // SAFETY: libxpc keeps the event alive for the call
    abort_on_panic(|| handler(unsafe { Object::from_ptr(event) }));
}

unsafe extern "C" fn invoke_applier<F: Fn(&CStr, &Object) -> bool>(
    block: *const Block<ApplierBlock, F>,
    key: *const c_char,
    value: xpc_object_t,
) -> bool {
    // SAFETY: libxpc calls a live copy of the block
    let handler = unsafe { &*(*block).handler };
    // SAFETY: libxpc passes a C string and a value that stay alive for the call
    let (key, value) = unsafe { (CStr::from_ptr(key), Object::from_ptr(value)) };
    let mut more = false;
    abort_on_panic(|| more = handler(key, value));
    more
}

unsafe extern "C" fn invoke_void<F: Fn()>(block: *const Block<VoidBlock, F>) {
    // SAFETY: libxpc calls a live copy of the block
    let handler = unsafe { &*(*block).handler };
    abort_on_panic(handler);
}

/// Marks the stack block as moved, and aborts on a second copy, which would give the handler two
/// owners. `_Block_copy` has already moved the bytes, so the handler belongs to the copy.
unsafe extern "C" fn copy<S: Signature<F>, F>(_dst: *mut c_void, src: *const c_void) {
    // SAFETY: `src` is the stack block being copied, which outlives the copy
    let moved = unsafe { &(*src.cast::<Block<S, F>>()).moved };

    if moved.replace(true) {
        abort();
    }
}

unsafe extern "C" fn dispose<S: Signature<F>, F>(block: *mut c_void) {
    // SAFETY: libclosure disposes a heap copy once, after its last use
    let handler = unsafe { &mut (*block.cast::<Block<S, F>>()).handler };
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

/// Lets an event handler block run a `FnMut`. Debug builds panic if two calls overlap, which
/// aborts the process.
pub(crate) struct Serial<F> {
    handler: UnsafeCell<F>,
    #[cfg(debug_assertions)]
    running: AtomicBool,
}

impl<F: FnMut(&Object)> Serial<F> {
    #[inline]
    pub(crate) fn new(handler: F) -> Self {
        Self {
            handler: UnsafeCell::new(handler),
            #[cfg(debug_assertions)]
            running: AtomicBool::new(false),
        }
    }

    /// # Safety
    ///
    /// No other call may run at the same time.
    #[inline]
    pub(crate) unsafe fn call(&self, event: &Object) {
        #[cfg(debug_assertions)]
        assert!(
            !self.running.swap(true, Ordering::Acquire),
            "an event handler ran while another call to it was running"
        );
        // SAFETY: The caller guarantees this is the only access
        unsafe { (*self.handler.get())(event) };
        #[cfg(debug_assertions)]
        self.running.store(false, Ordering::Release);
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
