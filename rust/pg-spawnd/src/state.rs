//! Shared Python/Rust state location and writer admission lock.
use pg_worker_core::lockfile::{lock_private, LockError, LockGuard};
pub use pg_worker_core::spawn_state::resolve_state;
use std::{path::Path, time::Duration};

/// State-local lock shared by writer registration and drive reservation.
pub const WRITER_ADMISSION_LOCK: &str = "native-writer-admission.lock";

/// Serialize writer admission while the host's policy and inventory are read.
pub fn writer_admission_lock(state: &Path) -> Result<LockGuard, LockError> {
    writer_admission_lock_for(state, Duration::from_secs(120))
}

/// Take the same host lock within the registration's remaining budget.
pub fn writer_admission_lock_for(state: &Path, budget: Duration) -> Result<LockGuard, LockError> {
    lock_private(
        &state.join(WRITER_ADMISSION_LOCK),
        budget.min(Duration::from_secs(120)),
    )
}
