//! Running blocking work from async code.
//!
//! The Marlin driver's `prepare_job` reads the whole job file and its
//! `start_job` opens it; the gate's G-code scan reads the cached file too.
//! These are plain blocking file reads. On the bridge's multi-threaded
//! runtime they run through [`tokio::task::block_in_place`], so the worker
//! thread hands its other tasks to the rest of the pool while it reads. On a
//! current-thread runtime (the tests, on paused time) there is no other
//! worker to hand them to, so the work runs inline: the files there are a few
//! kilobytes.

use std::future::Future;

use tokio::runtime::{Handle, RuntimeFlavor};

fn multi_thread() -> Option<Handle> {
    Handle::try_current()
        .ok()
        .filter(|h| h.runtime_flavor() == RuntimeFlavor::MultiThread)
}

/// Run `f`, which may block on file I/O.
pub(crate) fn blocking<R>(f: impl FnOnce() -> R) -> R {
    match multi_thread() {
        Some(_) => tokio::task::block_in_place(f),
        None => f(),
    }
}

/// Await `fut`, which may block on file I/O while it is polled.
pub(crate) async fn blocking_async<F: Future>(fut: F) -> F::Output {
    match multi_thread() {
        Some(handle) => tokio::task::block_in_place(|| handle.block_on(fut)),
        None => fut.await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn runs_on_a_multi_thread_runtime() {
        assert_eq!(blocking(|| 1 + 1), 2);
        assert_eq!(blocking_async(async { 3 }).await, 3);
    }

    #[tokio::test]
    async fn runs_inline_on_a_current_thread_runtime() {
        assert_eq!(blocking(|| 1 + 1), 2);
        assert_eq!(blocking_async(async { 3 }).await, 3);
    }
}
