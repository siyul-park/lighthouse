//! The stack of the threads that run queries.
//!
//! The expressions of a rule recurse deeply, in a debug build more than in a
//! release one, so every thread that runs them has the stack of the main
//! thread of a process: [`WORKER_STACK`]. A process sets it once with
//! [`configure_pool`], for the global pool that its parallel iterators and
//! fan-outs use when no pool of its own is entered; the pools it makes take it
//! with [`worker_pool`].

/// The stack of a worker that runs queries.
pub const WORKER_STACK: usize = 8 << 20;

/// A builder of a pool of workers that have [`WORKER_STACK`].
pub fn worker_pool() -> rayon::ThreadPoolBuilder {
    rayon::ThreadPoolBuilder::new().stack_size(WORKER_STACK)
}

/// Gives the global pool [`WORKER_STACK`]. Call it first in a process, before
/// anything uses the pool: it does nothing when the pool exists already.
pub fn configure_pool() {
    let _ = worker_pool()
        .thread_name(|n| format!("lighthouse-global-{n}"))
        .build_global();
}
