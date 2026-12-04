//! Progress reporting for long media-open / container-indexing work.
//!
//! When a project opens on a worker thread, indexing a multi-gigabyte container (such as a long
//! Matroska recording) can take seconds. The caller wraps [`MediaPool::source_for`] in
//! [`with_progress`]; openers that can advance in chunks check [`active`] and call [`report`] as
//! bytes are indexed. The callback travels through a thread-local (like [`crate::cancel`]), so the
//! [`MediaSource`](crate::MediaSource) and [`Opener`](crate::Opener) APIs stay unchanged.

use std::cell::RefCell;
use std::sync::Arc;

type Callback = Arc<dyn Fn(u64, u64) + Send + Sync>;

thread_local! {
    static PROGRESS: RefCell<Option<Callback>> = const { RefCell::new(None) };
}

/// Run `f` with `cb(done, total)` receiving byte-level open progress on this thread, restoring the
/// previous callback however `f` returns (including a panic).
pub fn with_progress<R>(cb: Callback, f: impl FnOnce() -> R) -> R {
    struct Restore(Option<Callback>);
    impl Drop for Restore {
        fn drop(&mut self) {
            PROGRESS.with(|cell| {
                *cell.borrow_mut() = self.0.take();
            });
        }
    }
    let prev = PROGRESS.with(|cell| cell.borrow_mut().replace(cb));
    let _restore = Restore(prev);
    f()
}

/// Whether a caller on this thread is listening for open progress.
pub fn active() -> bool {
    PROGRESS.with(|cell| cell.borrow().is_some())
}

/// Report `(done, total)` progress to the current thread's listener, if any.
pub fn report(done: u64, total: u64) {
    let cb = PROGRESS.with(|cell| cell.borrow().clone());
    if let Some(cb) = cb {
        cb(done, total);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[test]
    fn progress_is_scoped_and_restored_on_panic() {
        assert!(!active());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = seen.clone();
        let cb: Callback = Arc::new(move |d, t| {
            sink.lock().unwrap().push((d, t));
        });
        with_progress(cb, || {
            assert!(active());
            report(10, 100);
            let r = std::panic::catch_unwind(|| {
                let inner: Callback = Arc::new(|_, _| {});
                with_progress(inner, || panic!("boom"));
            });
            assert!(r.is_err());
            assert!(active());
            report(100, 100);
        });
        assert!(!active());
        assert_eq!(*seen.lock().unwrap(), vec![(10, 100), (100, 100)]);
    }
}
