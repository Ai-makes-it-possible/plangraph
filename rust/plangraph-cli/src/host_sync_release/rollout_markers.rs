//! Failed health cycles and operator overrides in the shared rollout store.
use super::{cycle_lock, Config};
use crate::atomic;
use pg_worker_core::redact::redact;
use std::{fs, io, path::Path};

pub(super) const SCHEMA_HOLD: &str = "held for Keeper schema change";

/// Record a failure under the fleet lock, returning whether this head is now fenced.
pub(super) fn record_failure(
    shared: &Path,
    sha: &str,
    error: &str,
    unit_base: Option<&str>,
) -> Result<bool, String> {
    let pending = shared.join(format!("{sha}.pending"));
    let mut error = redact(error);
    if let Some(base) = unit_base {
        error.push_str(&format!("\n{}{base}", super::RECEIPTED_BASE_PREFIX));
    }
    let (path, reason, fenced) = match read_marker(&pending)? {
        Some(first) => (
            shared.join(format!("{sha}.bad")),
            format!("first cycle: {first}\nsecond cycle: {error}"),
            true,
        ),
        None => (pending, error, false),
    };
    atomic::write(&path, reason.as_bytes()).map_err(|error| error.to_string())?;
    Ok(fenced)
}

/// Retire a pending failure after a healthy activation or after publishing a fence.
pub(super) fn clear_pending(shared: &Path, sha: &str) -> Result<(), String> {
    remove_marker(&shared.join(format!("{sha}.pending")))
}

/// Clear the requested health markers after recording the operator's reason under the fleet lock.
pub(super) fn clear(config: &Config, repo: &Path, sha: &str, reason: &str) -> Result<(), String> {
    config.validate()?;
    let configured = config.repo.canonicalize().map_err(|e| e.to_string())?;
    if repo.canonicalize().map_err(|e| e.to_string())? != configured {
        return Err("REPO does not match the configured rollout checkout".into());
    }
    let shared = config.shared()?;
    if !shared.is_dir() {
        return Err("the repository has no shared rollout state".into());
    }
    let Some(_fleet) = cycle_lock(&shared.join("rollout"))? else {
        return Err("another fleet rollout is running".into());
    };
    let mut markers = Vec::new();
    for suffix in ["pending", "bad"] {
        let path = shared.join(format!("{sha}.{suffix}"));
        if read_marker(&path)?.is_some_and(|value| value != SCHEMA_HOLD) {
            markers.push(suffix);
        }
    }
    if markers.is_empty() {
        return Err("the head has no bad or pending health marker".into());
    }
    let now = chrono::Utc::now();
    let audit = serde_json::json!({
        "head": sha,
        "host": config.host,
        "requested_at": now.to_rfc3339(),
        "reason": redact(reason),
        "markers": markers,
    });
    let audit_path = shared.join(format!(
        "{sha}.clear-{}.json",
        now.format("%Y%m%dT%H%M%S%.9fZ")
    ));
    atomic::write(&audit_path, audit.to_string().as_bytes()).map_err(|e| e.to_string())?;
    for suffix in markers {
        remove_marker(&shared.join(format!("{sha}.{suffix}")))?;
    }
    Ok(())
}

/// Read a marker without accepting links or treating a store error as absence.
fn read_marker(path: &Path) -> Result<Option<String>, String> {
    atomic::regular(path).map_err(|e| e.to_string())?;
    match fs::read_to_string(path) {
        Ok(marker) => Ok(Some(marker)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

/// Remove a marker, accepting prior removal when recovering an interrupted activation.
fn remove_marker(path: &Path) -> Result<(), String> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.to_string()),
    }
}
