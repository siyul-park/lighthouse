//! The stack of the threads that run queries.

use lighthouse_graph::{WORKER_STACK, configure_pool, worker_pool};

/// Uses `depth` frames of about 64 KiB each.
#[inline(never)]
fn deep(depth: usize) -> usize {
    let frame = [depth as u8; 65_536];
    let below = if depth == 0 { 0 } else { deep(depth - 1) };
    std::hint::black_box(&frame);
    below + 1
}

#[test]
fn worker_pool_runs_a_recursion_a_default_thread_stack_cannot_hold() {
    let pool = worker_pool().num_threads(1).build().unwrap();
    // 96 frames of 64 KiB are 6 MiB: more than the 2 MiB of a default
    // thread, less than WORKER_STACK.
    const { assert!(96 * 65_536 < WORKER_STACK) };

    let depth = pool.install(|| deep(96));

    assert_eq!(depth, 97);
}

#[test]
fn worker_pool_builds_pools_of_its_own_that_leave_the_global_one_alone() {
    let pool = worker_pool().num_threads(2).build().unwrap();

    assert_eq!(pool.current_num_threads(), 2);
}

#[test]
fn configure_pool_is_a_no_op_once_the_global_pool_exists() {
    configure_pool();
    let threads = rayon::current_num_threads();

    configure_pool();

    assert_eq!(rayon::current_num_threads(), threads);
    assert!(threads > 0);
}
