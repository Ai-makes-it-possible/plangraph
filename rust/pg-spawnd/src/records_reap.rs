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

/// Both of two distinct recorded processes, each known by number and start time, are gone.
/// A native writer is its own supervisor: it has one identity, not two.
#[cfg(unix)]
pub(super) fn both_gone(record: &Value) -> bool {
    let identity = |pid: &str, start: &str| {
        let pid = u32::try_from(record[pid].as_u64()?).ok()?;
        let start = record[start].as_u64().filter(|tick| *tick > 0)?;
        (pid > 0).then_some((pid, start))
    };
    let child = identity("pid", "pid_start");
    let supervisor = identity("supervisor_pid", "supervisor_pid_start");
    record["run_kind"] != "native-codex"
        && child.zip(supervisor).is_some_and(|(child, supervisor)| {
            child.0 != supervisor.0
                && [child, supervisor]
                    .into_iter()
                    .all(|(pid, start)| pg_spawnd::unix_process::pid_gone(pid, Some(start)))
        })
}

/// Windows records carry no POSIX identity proof.
#[cfg(not(unix))]
pub(super) fn both_gone(_: &Value) -> bool {
    false
}

/// Whether the live log was written within the run's stall window, so something may still work.
/// The window is the card's `stall_min`, else the watchdog default of the role.
#[cfg(unix)]
pub(super) fn progressing(record: &Value) -> bool {
    let Some(log) = record["live_log"].as_str() else {
        return false;
    };
    let default = match record["role"].as_str() {
        Some("implement" | "fix") => 25.0,
        _ => 20.0,
    };
    let minutes = record["card"]["stall_min"]
        .as_f64()
        .filter(|minutes| *minutes > 0.0)
        .unwrap_or(default);
    match std::fs::metadata(log).and_then(|metadata| metadata.modified()) {
        Ok(written) => written
            .elapsed()
            .map_or(true, |age| age.as_secs_f64() < minutes * 60.0),
        Err(error) => error.kind() != std::io::ErrorKind::NotFound,
    }
}

/// What a status read shows for a run that was ended because its process is gone. The saved
/// record, `ps`, `wait` and `result` keep the stored verdict.
pub(crate) fn status_view(mut row: Value) -> Value {
    let lost = matches!(
        (row["status"].as_str(), row["reason"].as_str()),
        (Some("stalled"), Some("dead_pid")) | (Some("failed"), Some("orphaned"))
    );
    if lost && crate::run_owner_client::settled(&row) {
        row["status"] = "exited".into();
        row["reason"] = "pid_gone".into();
    }
    row
}
