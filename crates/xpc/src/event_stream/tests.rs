use std::{
    collections::HashMap,
    ffi::{CStr, CString, c_char, c_void},
    sync::{
        Arc, Barrier, LazyLock, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};

use libxpc_sys::{_xpc_event_key_name, dispatch_queue_t, xpc_handler_t, xpc_object_t};

use super::{NAME_KEY, Setter, set_handler};
use crate::{
    low_level::{Event, anonymous_listener, connect_to},
    message::{Dictionary, Int64},
    object::Object,
    rc::Retained,
};

const TIMEOUT: Duration = Duration::from_secs(10);

/// Registers `handler` through `set`. Tests pass only fake setters, which never reach libxpc, so no
/// other handler of `stream` can conflict with it.
fn register<F>(stream: &CStr, handler: F, set: Setter)
where
    F: FnMut(&Dictionary) + Send + 'static,
{
    unsafe { super::register(stream, handler, set) };
}

/// Whether `f` panics.
fn panics(f: impl FnOnce()) -> bool {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).is_err()
}

unsafe extern "C" {
    fn _Block_copy(block: *const c_void) -> *mut c_void;
    fn dispatch_async_f(
        queue: dispatch_queue_t,
        context: *mut c_void,
        work: unsafe extern "C" fn(*mut c_void),
    );
}

/// A copied handler block and the queue it must run on, as libxpc would keep them, and how many
/// times the fake setter received the stream.
#[derive(Clone, Copy)]
struct Captured {
    block: *mut c_void,
    queue: dispatch_queue_t,
    calls: usize,
}

// SAFETY: Both pointers name objects that live for the process and are safe to use from any thread
unsafe impl Send for Captured {}

/// The handlers the fake setter captured, by stream name.
static CAPTURED: LazyLock<Mutex<HashMap<CString, Captured>>> = LazyLock::new(Mutex::default);

/// Keeps the block and queue as `xpc_set_event_stream_handler` does.
unsafe extern "C" fn capture(stream: *const c_char, queue: dispatch_queue_t, block: xpc_handler_t) {
    let stream = unsafe { CStr::from_ptr(stream) }.to_owned();
    let block = unsafe { _Block_copy(block) };
    let mut captured = CAPTURED.lock().unwrap();
    let calls = captured.get(&stream).map_or(0, |captured| captured.calls) + 1;
    captured.insert(
        stream,
        Captured {
            block,
            queue,
            calls,
        },
    );
}

/// A setter that captures the handler for [`deliver`].
fn fake() -> Setter {
    unsafe { Setter::new(capture) }
}

/// How many times the fake setter received `stream`.
fn calls(stream: &CStr) -> usize {
    CAPTURED
        .lock()
        .unwrap()
        .get(stream)
        .map_or(0, |captured| captured.calls)
}

/// Whether the handler that [`capture_and_deliver`] delivered to returned before the setter did.
static DELIVERED_WHILE_SETTING: AtomicBool = AtomicBool::new(false);

/// Captures the handler as [`capture`] does, then delivers one event and waits for the handler to
/// return, as libxpc could with an event it queued before the handler was set. The wait is bounded,
/// so a handler that can't run makes the test fail instead of hang.
unsafe extern "C" fn capture_and_deliver(
    stream: *const c_char,
    queue: dispatch_queue_t,
    block: xpc_handler_t,
) {
    unsafe { capture(stream, queue, block) };
    let (done_tx, done_rx) = mpsc::channel();
    deliver(unsafe { CStr::from_ptr(stream) }, event(c"queued"), done_tx);
    DELIVERED_WHILE_SETTING.store(done_rx.recv_timeout(TIMEOUT).is_ok(), Ordering::SeqCst);
}

/// A stream name no other test uses, which libxpc accepts and never delivers to.
fn unique(name: &str) -> CString {
    CString::new(format!("com.example.xpc-rs.test.{name}")).unwrap()
}

/// Delivers `event` to the captured handler of `stream` on its queue, as libxpc does, and calls
/// `done` after the handler returns.
fn deliver(stream: &CStr, event: Retained<Object>, done: mpsc::Sender<()>) {
    struct Work {
        block: *mut c_void,
        event: Retained<Object>,
        done: mpsc::Sender<()>,
    }

    #[repr(C)]
    struct Header {
        isa: *const c_void,
        flags: i32,
        reserved: i32,
        invoke: unsafe extern "C" fn(*mut c_void, xpc_object_t),
    }

    unsafe extern "C" fn run(context: *mut c_void) {
        let work = unsafe { Box::from_raw(context.cast::<Work>()) };
        let header = work.block.cast::<Header>();
        unsafe { ((*header).invoke)(work.block, work.event.as_ptr()) };
        let _ = work.done.send(());
    }

    let captured = CAPTURED.lock().unwrap()[stream];
    let work = Box::new(Work {
        block: captured.block,
        event,
        done,
    });
    unsafe { dispatch_async_f(captured.queue, Box::into_raw(work).cast(), run) };
}

fn event(name: &CStr) -> Retained<Object> {
    Retained::into_object(Dictionary::builder().insert(NAME_KEY, name).build())
}

#[test]
fn the_name_key_is_libxpcs() {
    assert_eq!(unsafe { CStr::from_ptr(_xpc_event_key_name) }, NAME_KEY);
}

#[test]
fn libxpc_takes_a_handler() {
    // The stream name is unique to the test, so nothing else sets its handler
    unsafe { set_handler(unique("one-handler"), |_| {}) };
}

#[test]
#[should_panic(expected = "\"com.example.xpc-rs.test.repeat-handler\" is already set")]
fn a_repeat_panics() {
    let stream = unique("repeat-handler");
    // The stream name is unique to the test, and the repeat panics before it reaches libxpc
    unsafe { set_handler(&stream, |_| {}) };
    unsafe { set_handler(&stream, |_| {}) };
}

#[test]
fn a_repeat_never_reaches_the_setter() {
    let stream = unique("repeat-setter");
    register(&stream, |_| {}, fake());
    let first = CAPTURED.lock().unwrap()[stream.as_c_str()].block;

    assert!(panics(|| register(&stream, |_| {}, fake())));
    assert_eq!(CAPTURED.lock().unwrap()[stream.as_c_str()].block, first);
    assert_eq!(calls(&stream), 1);
}

#[test]
fn concurrent_registrations_reach_the_setter_once() {
    const THREADS: usize = 8;

    let stream = unique("concurrent-registrations");
    let barrier = Arc::new(Barrier::new(THREADS));
    let (tx, rx) = mpsc::channel();
    for _ in 0..THREADS {
        let (stream, barrier, tx) = (stream.clone(), barrier.clone(), tx.clone());
        thread::spawn(move || {
            barrier.wait();
            let _ = tx.send(panics(|| register(&stream, |_| {}, fake())));
        });
    }
    let panicked = (0..THREADS)
        .filter(|_| rx.recv_timeout(TIMEOUT).unwrap())
        .count();

    assert_eq!(panicked, THREADS - 1);
    assert_eq!(calls(&stream), 1);
}

#[test]
fn handlers_of_different_streams_run_concurrently() {
    let (blocked, other) = (unique("concurrent-blocked"), unique("concurrent-other"));
    let (other_ran_tx, other_ran_rx) = mpsc::channel();
    let (saw_other_tx, saw_other_rx) = mpsc::channel();
    register(
        &blocked,
        move |_| {
            let _ = saw_other_tx.send(other_ran_rx.recv_timeout(TIMEOUT).is_ok());
        },
        fake(),
    );
    register(
        &other,
        move |_| {
            let _ = other_ran_tx.send(());
        },
        fake(),
    );

    let (done_tx, done_rx) = mpsc::channel();
    deliver(&blocked, event(c"blocked"), done_tx.clone());
    deliver(&other, event(c"other"), done_tx);
    // Longer than the handler's own wait, so a handler that waited in vain reports it
    assert!(saw_other_rx.recv_timeout(TIMEOUT * 2).unwrap());
    done_rx.recv_timeout(TIMEOUT).unwrap();
    done_rx.recv_timeout(TIMEOUT).unwrap();
}

#[test]
fn a_handler_registers_another_stream() {
    let (outer, inner) = (unique("reentrant-outer"), unique("reentrant-inner"));
    let (tx, rx) = mpsc::channel();
    let inner2 = inner.clone();
    register(
        &outer,
        move |_| {
            register(&inner2, |_| {}, fake());
            let _ = tx.send(());
        },
        unsafe { Setter::new(capture_and_deliver) },
    );

    // The handler ran while the setter waited, so registration doesn't hold the lock across it
    assert!(DELIVERED_WHILE_SETTING.load(Ordering::SeqCst));
    rx.recv_timeout(TIMEOUT).unwrap();
    assert_eq!(calls(&inner), 1);
}

#[test]
fn a_handler_runs_one_event_at_a_time() {
    const THREADS: usize = 8;
    const EACH: usize = 25;

    let stream = unique("serial");
    let running = Arc::new(AtomicUsize::new(0));
    let most = Arc::new(AtomicUsize::new(0));
    let mut calls = 0;
    let (calls_tx, calls_rx) = mpsc::channel();
    let (running2, most2) = (running.clone(), most.clone());
    register(
        &stream,
        move |_| {
            most2.fetch_max(
                running2.fetch_add(1, Ordering::SeqCst) + 1,
                Ordering::SeqCst,
            );
            thread::sleep(Duration::from_micros(200));
            calls += 1;
            let _ = calls_tx.send(calls);
            running2.fetch_sub(1, Ordering::SeqCst);
        },
        fake(),
    );

    let (done_tx, done_rx) = mpsc::channel();
    thread::scope(|scope| {
        for _ in 0..THREADS {
            let done_tx = done_tx.clone();
            let stream = &stream;
            scope.spawn(move || {
                for _ in 0..EACH {
                    deliver(stream, event(c"posted"), done_tx.clone());
                }
            });
        }
    });
    for _ in 0..THREADS * EACH {
        done_rx.recv_timeout(TIMEOUT).unwrap();
    }

    let last = calls_rx.try_iter().last();
    assert_eq!(last, Some(THREADS * EACH));
    assert_eq!(most.load(Ordering::SeqCst), 1);
}

/// Sends `message` to a peer that echoes it, and returns the echo, a received message, which is how
/// libxpc delivers launch events.
fn received(message: Retained<Dictionary>) -> Retained<Dictionary> {
    let listener = anonymous_listener().activate(|_, event| {
        if let Event::Peer(peer) = event {
            let _ = peer.activate(|conn, event| {
                if let Event::Message(message) = event {
                    conn.send_message(message);
                }
            });
        }
    });
    let (tx, rx) = mpsc::channel();
    let client = connect_to(&listener).activate(move |_, event| {
        if let Event::Message(message) = event {
            let _ = tx.send(message.to_owned());
        }
    });
    client.send_message(message);
    let received = rx.recv_timeout(TIMEOUT).unwrap();
    client.cancel();
    listener.cancel();
    received
}

#[test]
fn a_handler_receives_dictionaries_received_or_not() {
    let stream = unique("dictionaries");
    let (tx, rx) = mpsc::channel();
    register(
        &stream,
        move |event: &Dictionary| {
            let name = event.get_as::<&CStr>(NAME_KEY).map(CStr::to_owned);
            let data = event.get_as::<&[u8]>(c"data").map(<[u8]>::to_vec);
            let _ = tx.send((name, event.is_received(), data));
        },
        fake(),
    );

    let with_data = |name: &CStr| {
        Dictionary::builder()
            .insert(NAME_KEY, name)
            .insert(c"data", &b"bytes"[..])
            .build()
    };
    let (done_tx, done_rx) = mpsc::channel();
    deliver(
        &stream,
        Retained::into_object(Int64::new(1)),
        done_tx.clone(),
    );
    deliver(
        &stream,
        Retained::into_object(with_data(c"built")),
        done_tx.clone(),
    );
    let echoed = received(with_data(c"received"));
    deliver(&stream, Retained::into_object(echoed), done_tx);
    for _ in 0..3 {
        done_rx.recv_timeout(TIMEOUT).unwrap();
    }

    let bytes = Some(b"bytes".to_vec());
    assert_eq!(
        rx.try_iter().collect::<Vec<_>>(),
        [
            (Some(c"built".to_owned()), false, bytes.clone()),
            (Some(c"received".to_owned()), true, bytes),
        ]
    );
}

#[cfg(feature = "stream")]
mod stream {
    use futures::{StreamExt, executor::block_on};

    use super::*;
    use crate::event_stream::stream::{Events, events};

    /// Returns `stream`'s events through `set`, which must be a fake setter, as for [`register`].
    fn events_with(stream: &CStr, set: Setter) -> Events {
        unsafe { crate::event_stream::stream::events_with(stream, set) }
    }

    /// Runs `f` on another thread and returns its result, or panics if it takes longer than
    /// [`TIMEOUT`], so a regression fails the test instead of hanging it.
    fn within<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let _ = tx.send(f());
        });
        rx.recv_timeout(TIMEOUT).unwrap()
    }

    #[test]
    fn events_arrive_in_order() {
        let stream = unique("stream-order");
        let events = events_with(&stream, fake());

        let (done_tx, _done_rx) = mpsc::channel();
        for name in [c"first", c"second", c"third"] {
            deliver(&stream, event(name), done_tx.clone());
        }

        let names: Vec<_> = within(move || block_on(events.take(3).collect::<Vec<_>>()))
            .iter()
            .map(|event| event.get_as::<&CStr>(NAME_KEY).unwrap().to_owned())
            .collect();
        assert_eq!(names, [c"first", c"second", c"third"]);
    }

    #[test]
    fn events_after_the_stream_drops_are_discarded() {
        let stream = unique("stream-dropped");
        drop(events_with(&stream, fake()));

        let (done_tx, done_rx) = mpsc::channel();
        deliver(&stream, event(c"late"), done_tx);
        done_rx.recv_timeout(TIMEOUT).unwrap();
    }

    #[test]
    fn handlers_and_streams_share_the_repeat_check() {
        let first = unique("handler-then-stream");
        register(&first, |_| {}, fake());
        assert!(panics(|| drop(events_with(&first, fake()))));
        assert_eq!(calls(&first), 1);

        // A dropped stream keeps its handler, so its name stays taken
        let second = unique("stream-then-handler");
        drop(events_with(&second, fake()));
        assert!(panics(|| drop(events_with(&second, fake()))));
        assert!(panics(|| register(&second, |_| {}, fake())));
        assert_eq!(calls(&second), 1);
    }

    #[test]
    fn libxpc_takes_a_stream() {
        // The stream name is unique to the test, so nothing else sets its handler
        let _events = unsafe { events(unique("stream-one-handler")) };
    }

    #[test]
    #[should_panic(expected = "\"com.example.xpc-rs.test.stream-repeat\" is already set")]
    fn a_repeated_stream_panics() {
        let stream = unique("stream-repeat");
        // The stream name is unique to the test, and the repeat panics before it reaches libxpc
        let _events = unsafe { events(&stream) };
        let _events = unsafe { events(&stream) };
    }
}
