// Cambiado en PelicanoPDF por byneur; el original es de H1st0ry PDF 0.1.8, de felipe9962.
//! Spreading independent jobs over a few threads.

use std::thread;

/// More threads than this gain little on one image.
const MAX_THREADS: usize = 8;

pub(crate) fn available_threads() -> usize {
    thread::available_parallelism().map_or(1, |n| n.get().min(MAX_THREADS))
}

/// Call `job(state, i)` for each `i` in `0..count`, on the calling thread and up to `threads - 1`
/// others, each with its own `state`. Threads that cannot be started are done without.
pub(crate) fn for_each<S>(
    count: usize,
    threads: usize,
    new_state: impl Fn() -> S + Sync,
    job: impl Fn(&mut S, usize) + Sync,
) {
    h1_core::sys::crew(threads, count, new_state, job);
}
