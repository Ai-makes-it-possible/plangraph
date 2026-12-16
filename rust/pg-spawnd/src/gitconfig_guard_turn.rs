//! Compare the native writer's Git configuration around each actual turn.
use pg_worker_core::{redact::redact, workspace_resolver::git_command};
use std::path::Path;

pub(crate) const FAILURE: &str = "GATEFAIL git config";

/// Updating a repository's included fixture changes the effective setting alone.
#[test]
fn alpha_regression_turn_detects_an_effective_hooks_path_change() {
    let repo = tempfile::tempdir().unwrap();
    let cwd = repo.path();
    assert!(git_command(cwd)
        .args(["init", "-q", "--template="])
        .status()
        .unwrap()
        .success());
    let config = cwd.join(".git/config");
    let base = std::fs::read_to_string(&config).unwrap();
    std::fs::write(
        &config,
        format!("{base}\n[include]\npath = hooks-fixture\n"),
    )
    .unwrap();
    let included = cwd.join(".git/hooks-fixture");
    std::fs::write(&included, "[core]\nhooksPath = before-fixture\n").unwrap();
    let result = guard(cwd, || {
        std::fs::write(&included, "[core]\nhooksPath = after-fixture\n").unwrap();
        Ok(())
    });
    assert!(result.unwrap_err().starts_with(FAILURE));
}

/// Read the effective hooks path without altering the bytes used for comparison.
fn hooks_path(cwd: &Path) -> Result<Option<Vec<u8>>, &'static str> {
    let result = git_command(cwd)
        .args(["config", "--get", "core.hooksPath"])
        .output()
        .map_err(|_| "unreadable")?;
    if result.status.success() {
        return Ok(Some(result.stdout));
    }
    if result.status.code() == Some(1) && result.stderr.is_empty() {
        return Ok(None);
    }
    Err("unreadable")
}

/// Keep the hooks path in a diagnostic bounded and scrubbed.
fn display(value: Option<&[u8]>) -> String {
    value.map_or_else(
        || "unset".into(),
        |bytes| {
            let value = redact(String::from_utf8_lossy(bytes).trim_end_matches('\n'));
            format!("{:?}", value.chars().take(256).collect::<String>())
        },
    )
}

/// Turn a config change into a gate failure before the supervisor can admit the head.
pub(crate) fn guard<T>(
    cwd: &Path,
    execute: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    let snapshot = super::snapshots(cwd).map_err(|error| format!("{FAILURE}: {error}"))?;
    let before = hooks_path(cwd).map_err(|error| format!("{FAILURE}: core.hooksPath {error}"))?;
    let result = execute();
    let after = hooks_path(cwd);
    if snapshot.iter().any(super::Snapshot::changed) || after.as_ref() != Ok(&before) {
        let before = display(before.as_deref());
        let after = after
            .map(|path| display(path.as_deref()))
            .unwrap_or_else(str::to_owned);
        return Err(format!(
            "{FAILURE}: repository configuration changed during writer turn (core.hooksPath {before} -> {after})"
        ));
    }
    result
}
