//! The process-level runtime of an XPC service.
//!
//! An XPC service, bundled in an app or run by launchd, may exit when it has no work outstanding.
//! libxpc counts that work as transactions, and [`Transaction`] holds one open while the service
//! works.

use libxpc_sys::{xpc_transaction_begin, xpc_transaction_end};

/// Tells the system that the service has work outstanding while the guard lives.
///
/// An XPC service, whether bundled in an app or run by launchd, may exit when the system finds it
/// idle, which means it has no outstanding transactions. Two launchd keys change how that happens:
///
/// - `EnableTransactions` decides how launchd stops the job. When launchd stops an idle job, it
///   sends `SIGKILL` at once. An active one gets `SIGTERM` first, with time to finish.
/// - `EnablePressuredExit`, which implies `EnableTransactions`, lets the system stop an idle job
///   when memory runs low.
///
/// libxpc already opens a transaction for each message it delivers. The transaction ends when the
/// last reference to the message drops, or, if a reply is created, when the reply is sent or
/// dropped. A copy of the message's contents doesn't hold it. So a handler that answers each
/// request needs no guard. Hold one for work outside that pattern, such as messages a service
/// sends on its own, work that continues after the reply, or a task that drops the request early.
///
/// Each guard begins one transaction and ends it on drop, on every path out of the code that holds
/// it. Bind it to a name such as `_busy`, because `let _ = Transaction::begin()` drops the guard,
/// and ends the transaction, in the same statement. Cloning a guard begins another transaction.
///
/// A guard passed to [`mem::forget`] never ends its transaction, so the service never counts as
/// idle again. Avoid it.
///
/// A transaction doesn't track delivery. Dropping a guard after a send means the message was
/// handed to libxpc, not that the peer received it.
///
/// Once a connection's handler receives
/// [`ErrorKind::TerminationImminent`](crate::error::ErrorKind::TerminationImminent), the system
/// is stopping the process, and no new transactions can be opened, so a guard begun then doesn't
/// hold off the exit. Dropping the last guard lets the process exit, so code after that drop may
/// never run. Finish essential work, such as saving state, before dropping it.
///
/// [`mem::forget`]: std::mem::forget
///
/// # Examples
///
/// Each background job holds its own transaction, so the service stays busy until the last one
/// finishes.
///
/// ```
/// use std::thread;
///
/// use xpc::service::Transaction;
///
/// # fn run(_job: usize) {}
/// let busy = Transaction::begin();
/// let workers: Vec<_> = (0..4)
///     .map(|job| {
///         let busy = busy.clone();
///         thread::spawn(move || {
///             run(job);
///             drop(busy);
///         })
///     })
///     .collect();
/// drop(busy);
///
/// for worker in workers {
///     worker.join().unwrap();
/// }
/// // Every guard has dropped, and the service may count as idle again
/// ```
#[doc(alias = "xpc_transaction_end")]
#[derive(Debug)]
#[must_use = "dropping a `Transaction` ends it at once"]
pub struct Transaction(());

impl Transaction {
    /// Begins a transaction, which lasts until the guard drops.
    ///
    /// This corresponds to [`xpc_transaction_begin`](libxpc_sys::xpc_transaction_begin).
    #[doc(alias = "xpc_transaction_begin")]
    #[inline]
    pub fn begin() -> Self {
        // SAFETY: The call takes no arguments and only raises the process's transaction count
        unsafe { xpc_transaction_begin() };
        Self(())
    }
}

impl Clone for Transaction {
    /// Begins another transaction, which the clone ends when it drops.
    #[inline]
    fn clone(&self) -> Self {
        Self::begin()
    }
}

impl Drop for Transaction {
    #[inline]
    fn drop(&mut self) {
        // SAFETY: This guard began exactly one transaction, so ending it keeps the count balanced
        unsafe { xpc_transaction_end() };
    }
}

#[cfg(test)]
mod tests;
