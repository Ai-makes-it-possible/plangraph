//! Admit one scoped pass at a time, and say why a pass did not run or failed.
use super::{Object, Path, Python, Result};
use pg_worker_core::{lockfile, run::record_io};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;

#[cfg(test)]
#[path = "admission_tests.rs"]
mod tests;

/// One scoped control request.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Request {
    pub(super) apply: bool,
    pub(super) require_seats: Option<bool>,
    #[serde(default)]
    pub(super) full: bool,
    #[serde(default)]
    pub(super) since: BTreeMap<String, String>,
    /// The timer's apply: a running background refresh takes its tick.
    #[serde(default)]
    pub(super) scheduled: bool,
}

/// The pass lock that a second applying request cannot take.
pub(super) fn lock_pass(path: &Path) -> Result<lockfile::LockGuard> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    record_io::ensure_private_dir(parent)
        .map_err(|error| format!("create cursor directory: {error}"))?;
    let name = path
        .file_name()
        .ok_or("invalid cursor path")?
        .to_string_lossy();
    lockfile::try_lock(&parent.join(format!("{name}.pass.lock")))
        .map_err(|error| format!("lock merge close pass: {error}"))?
        .ok_or_else(|| "merge close pass already running".into())
}

/// A failed pass says whether applying had begun; only a failure before that changed nothing.
pub(super) fn failed(error: &str, apply_started: bool) -> Value {
    json!({
        "scan": "failed", "within_budget": false, "generation": null,
        "phase": if apply_started { "apply" } else { "refresh" }, "apply_started": apply_started,
        "reason": pg_worker_core::redact::redact(error),
    })
}

/// The pending reply when the background refresh is building an index as the timer's apply starts.
pub(super) fn refreshing(py: &Python, server: &Object<'_>) -> Result<Option<Value>> {
    let refresh = server.attr("merge_refresh")?;
    let lock = refresh.attr("_lock")?;
    let (state, generation) = py.with(&lock, |_| {
        Ok((
            py.decode(&refresh.attr("state")?)?,
            refresh.attr("_generation")?.decode_json::<u64>()?,
        ))
    })?;
    Ok((state == "running").then(|| {
        json!({"scan": "pending", "phase": "refresh", "reason": "merge_index_running",
               "generation": generation, "apply_started": false})
    }))
}
