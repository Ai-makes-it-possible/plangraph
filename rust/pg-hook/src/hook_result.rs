//! Publish the commit-message hook result for the native supervisor.

use std::path::Path;

/// Leave the latest rejecting hook's words for the supervisor, or clear them on commit-msg success.
pub fn record_hook_result(refusal: Option<&str>) -> std::io::Result<()> {
    let Some(path) = std::env::var_os(pg_worker_core::writer_publish::COMMIT_REFUSAL) else {
        return Ok(());
    };
    let path = Path::new(&path);
    if let Some(refusal) = refusal {
        let refusal = pg_worker_core::redact::redact(refusal);
        pg_worker_core::run::record_io::atomic_write_private(path, &serde_json::to_vec(&refusal)?)
    } else {
        match std::fs::remove_file(path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }
}
