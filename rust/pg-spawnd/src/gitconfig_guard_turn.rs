//! Compare the native writer's Git configuration around each actual turn.
use pg_worker_core::{redact::redact, workspace_resolver::git_command};
use std::path::Path;

pub(crate) const FAILURE: &str = "GATEFAIL git config";

/// Read only the effective hooks path and keep the reported value bounded and scrubbed.
fn hooks_path(cwd: &Path) -> Result<String, String> {
    let result = git_command(cwd)
        .args(["config", "--get", "core.hooksPath"])
        .output()
        .map_err(|_| "unreadable")?;
    if result.status.success() {
        let value = redact(String::from_utf8_lossy(&result.stdout).trim_end_matches('\n'));
        return Ok(format!("{:?}", value.chars().take(256).collect::<String>()));
    }
    if result.status.code() == Some(1) && result.stderr.is_empty() {
        return Ok("unset".into());
    }
    Err("unreadable".into())
}

/// Turn a config change into a gate failure before the supervisor can admit the head.
pub(crate) fn guard<T>(
    cwd: &Path,
    execute: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    let snapshot = super::snapshots(cwd).map_err(|error| format!("{FAILURE}: {error}"))?;
    let before = hooks_path(cwd).map_err(|error| format!("{FAILURE}: core.hooksPath {error}"))?;
    let result = execute();
    if snapshot.iter().any(super::Snapshot::changed) {
        let after = hooks_path(cwd).unwrap_or_else(|error| error);
        return Err(format!(
            "{FAILURE}: repository configuration changed during writer turn (core.hooksPath {before} -> {after})"
        ));
    }
    result
}
