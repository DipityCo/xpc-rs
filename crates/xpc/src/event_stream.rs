//! Launch events, which launchd delivers to the job whose plist lists them.
//!
//! A launchd job lists events under `LaunchEvents` in its plist, grouped by stream. launchd starts
//! the job when one of them fires, if it isn't running, and queues its events until it sets a
//! handler for their stream with [`set_handler`]. Two streams are public:
//!
//! - `com.apple.iokit.matching` fires when an `IORegistry` entry matches the event's dictionary,
//!   such as a USB device appearing. The dictionary must set `IOMatchLaunchStream` to true. Each
//!   event carries `IOMatchLaunchServiceID`, the registry ID of the matched entry.
//! - `com.apple.notifyd.matching` fires when a process posts the event's `Notification` with
//!   `notify_post`.
//!
//! Each event is a [`Dictionary`] whose [`NAME_KEY`] string is the name the plist gave the event.
//!
//! A job that lists `LaunchEvents` must set a handler for each of its streams while it starts up,
//! such as early in `main`. A job that only wants launchd to start it still needs one, and the
//! handler can ignore the events. `xpc_events(3)` calls a missing handler a serious programming
//! error, which can lose events or relaunch the job.
//!
//! `xpc_events(3)` says libraries should never set a handler, because two parts of a process can't
//! share a stream. The executable decides which code sets each stream's handler, usually its own
//! `main`, and a library should set one only when the executable asks it to.
//!
//! libxpc has no call to remove a handler or pause its stream, so a handler lives as long as the
//! process.
//!
//! `xpc_events(3)` says an event is consumed when libxpc delivers it to the handler, before the
//! handler is done with it. An event the handler hasn't finished with is lost if the process exits
//! or crashes. libxpc's header also warns that events may be dropped when the process exits while
//! its handler is running.
//!
//! # Examples
//!
//! A job that launchd starts when a notification posts:
//!
//! ```no_run
//! use std::ffi::CStr;
//!
//! use xpc::event_stream::{self, NAME_KEY};
//!
//! # fn main() {
//! // SAFETY: Nothing else in the process sets a handler for this stream
//! unsafe {
//!     event_stream::set_handler(c"com.apple.notifyd.matching", |event| {
//!         println!("{:?} fired", event.get_as::<&CStr>(NAME_KEY));
//!     });
//! }
//! loop {
//!     std::thread::park();
//! }
//! # }
//! ```
//!
//! Its plist names the event `posted`, and the notification that fires it:
//!
//! ```xml
//! <key>LaunchEvents</key>
//! <dict>
//!     <key>com.apple.notifyd.matching</key>
//!     <dict>
//!         <key>posted</key>
//!         <dict>
//!             <key>Notification</key>
//!             <string>com.example.posted</string>
//!         </dict>
//!     </dict>
//! </dict>
//! ```

use std::{
    collections::BTreeSet,
    ffi::{CStr, CString, c_char},
    sync::{Mutex, PoisonError},
};

use libxpc_sys::{dispatch_queue_t, xpc_handler_t, xpc_set_event_stream_handler};

use crate::{
    block::{Serial, with_stack_block},
    message::{Dictionary, ValueRef, cache_bytes},
    object::Object,
};

#[cfg(feature = "stream")]
pub mod stream;

/// The key of each event's name, a string that the job's plist gave the event.
///
/// This is the value of [`XPC_EVENT_KEY_NAME`](libxpc_sys::_xpc_event_key_name).
#[doc(alias = "XPC_EVENT_KEY_NAME")]
pub const NAME_KEY: &CStr = c"XPCEventName";

/// The streams this copy of the crate has set, or is setting, a handler for. It catches a repeat,
/// which is undefined behavior, before it reaches libxpc.
static STREAMS: Mutex<BTreeSet<CString>> = Mutex::new(BTreeSet::new());

/// The signature of [`xpc_set_event_stream_handler`](libxpc_sys::xpc_set_event_stream_handler).
type SetHandler = unsafe extern "C" fn(*const c_char, dispatch_queue_t, xpc_handler_t);

/// A function that sets an event stream's handler, which is libxpc's or a test's.
#[derive(Clone, Copy)]
struct Setter(SetHandler);

impl Setter {
    const LIBXPC: Self = Self(xpc_set_event_stream_handler);

    /// # Safety
    ///
    /// `set` must behave as
    /// [`xpc_set_event_stream_handler`](libxpc_sys::xpc_set_event_stream_handler) does. It may copy
    /// the block, and may call the copy only on the queue it receives.
    #[cfg(test)]
    unsafe fn new(set: SetHandler) -> Self {
        Self(set)
    }
}

unsafe extern "C" {
    fn dispatch_queue_create(label: *const c_char, attr: *mut std::ffi::c_void)
    -> dispatch_queue_t;
}

/// Sets the handler for the launch events of `stream`, such as `com.apple.iokit.matching`, for
/// the rest of the process.
///
/// libxpc calls `handler` with each event, one at a time, on a queue of the stream's own. The
/// handler borrows the event for the call, and [`to_owned`](ToOwned::to_owned) keeps it longer.
/// Handlers of different streams run in parallel. A panic in the handler aborts the process.
///
/// Call it while the job starts up, once for each stream that the job's plist lists under
/// `LaunchEvents`. The [module docs](self) say which code should call it.
///
/// This corresponds to [`xpc_set_event_stream_handler`](libxpc_sys::xpc_set_event_stream_handler).
///
/// # Safety
///
/// Nothing else in the process may set a handler for `stream`, before, during or after this call.
/// That includes another call to this function or `stream::events`, another version or copy of
/// this crate, and code that calls libxpc directly. libxpc treats a second handler for a stream as
/// undefined behavior, and a handler can't be removed to make room for another.
///
/// # Panics
///
/// Panics if this function or `stream::events` in this copy of the crate already set a handler for
/// `stream`. The check can't see handlers set any other way.
// This could become safe if a second handler is shown to only leak on every supported macOS
// release. On macOS 26, libxpc sets up a second listener that launchd never delivers to, and
// releases neither handler. That has only been shown by experiment, on macOS 26.
#[doc(alias = "xpc_set_event_stream_handler")]
pub unsafe fn set_handler<T, F>(stream: T, handler: F)
where
    T: AsRef<CStr>,
    F: FnMut(&Dictionary) + Send + 'static,
{
    // SAFETY: The caller guarantees that nothing else sets a handler for `stream`
    unsafe { register(stream.as_ref(), handler, Setter::LIBXPC) };
}

/// Passes `handler` to `set` with a serial queue of the stream's own, as [`set_handler`] describes.
///
/// # Safety
///
/// If `set` reaches libxpc, nothing else in the process may set a handler for `stream`, as
/// [`set_handler`] describes.
unsafe fn register<F>(stream: &CStr, mut handler: F, set: Setter)
where
    F: FnMut(&Dictionary) + Send + 'static,
{
    reserve(stream);

    // SAFETY: The label is a C string, and a null attribute makes a serial queue. The queue is
    // never released, because the handler lives as long as the process.
    let queue =
        unsafe { dispatch_queue_create(c"xpc.event-stream".as_ptr(), std::ptr::null_mut()) };
    let handler = Serial::new(move |event: &Object| {
        if let Some(event) = event.downcast_ref::<Dictionary>() {
            // libxpc delivers events as received messages, whose lookups read their data's bytes.
            // Any other event has its bytes read here, before `handler` can share it with another
            // thread.
            if !event.is_received() {
                cache_bytes(ValueRef::from(event.as_object()));
            }
            handler(event);
        }
    });
    // SAFETY: The block runs only on `queue`, which is serial, so no two calls overlap
    let call = move |event: &Object| unsafe { handler.call(event) };
    with_stack_block(call, |block| {
        // SAFETY: `stream` is a C string and `queue` a live queue. `set` behaves as libxpc does, so
        // it copies the block and calls the copy only on `queue`.
        unsafe { (set.0)(stream.as_ptr(), queue, block) }
    });
}

/// Records that `stream` has a handler, or panics if it already had one.
///
/// The lock is released before the caller reaches libxpc, so a handler that sets another stream's
/// handler never waits on a registration in progress.
fn reserve(stream: &CStr) {
    let reserved = STREAMS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(stream.to_owned());
    assert!(
        reserved,
        "a handler for event stream {stream:?} is already set"
    );
}

#[cfg(test)]
#[expect(
    clippy::undocumented_unsafe_blocks,
    reason = "tests call unsafe internals on inputs they build"
)]
mod tests;
