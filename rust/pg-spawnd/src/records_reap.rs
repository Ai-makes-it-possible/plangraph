//! Preserve live child and confinement evidence during local orphan recovery.
use serde_json::Value;

/// Only a local, unconstrained run with no retained survivor is eligible for PID reaping.
#[cfg(unix)]
pub(super) fn eligible(record: &Value) -> bool {
    !pg_worker_core::run::review_signal::is_origin_copy(record)
        && record["external_owner"].is_null()
        && record["proc"].is_null()
        && (record["survivors"].is_null()
            || record["survivors"].as_array().is_some_and(Vec::is_empty))
        && !record["attempts"].as_array().is_some_and(|attempts| {
            attempts
                .iter()
                .any(|attempt| attempt["status"] == "running" && !attempt["proc"].is_null())
        })
}
