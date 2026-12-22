//! Deferred fetches as other requests see them: running, or finished at some point.
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicU64, Ordering},
        Mutex,
    },
};

/// Repository -> (fetches on their way, when the last one finished).
static FETCHES: Mutex<Option<HashMap<String, (usize, u64)>>> = Mutex::new(None);
static CLOCK: AtomicU64 = AtomicU64::new(1);

/// A moment on the clock of finished fetches.
pub(super) fn now() -> u64 {
    CLOCK.load(Ordering::SeqCst)
}

fn change(repository: &str, work: impl FnOnce(&mut (usize, u64))) {
    if let Ok(mut all) = FETCHES.lock() {
        work(
            all.get_or_insert_default()
                .entry(repository.to_owned())
                .or_default(),
        );
    }
}

/// One deferred fetch of a repository, from the unwind that asked for it until it is dropped.
pub(in super::super) struct FetchRunning(String);

impl FetchRunning {
    pub(super) fn new(repository: &str) -> Self {
        change(repository, |entry| entry.0 += 1);
        Self(repository.to_owned())
    }
}

impl Drop for FetchRunning {
    fn drop(&mut self) {
        let finished = CLOCK.fetch_add(1, Ordering::SeqCst);
        change(&self.0, |entry| {
            entry.0 = entry.0.saturating_sub(1);
            entry.1 = finished;
        });
    }
}

/// Whether a deferred fetch of `repository` is on its way, or finished since `born`.
pub(in super::super) fn fetch_elsewhere(repository: &str, born: u64) -> bool {
    FETCHES.lock().is_ok_and(|all| {
        all.as_ref()
            .and_then(|all| all.get(repository))
            .is_some_and(|(running, finished)| *running > 0 || *finished >= born)
    })
}
