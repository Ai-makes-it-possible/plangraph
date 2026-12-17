//! Read the fleet collector and merge its observations for the Rust CLI.
use serde_json::Value;
use std::{io::Write, path::Path, time::Duration};

/// Read the collector's run rows, retaining any per-host diagnostics.
fn query(state: &Path, scope: Option<&str>, timeout: Duration) -> Result<Value, String> {
    let argv = ["ps"].into_iter().chain(scope).map(str::to_owned).collect();
    let listing = crate::placement::run(state, argv, timeout, false)
        .map_err(|error| error.into_error_data().message.into_owned())?;
    serde_json::from_str(&listing).map_err(|_| "invalid run listing".into())
}

/// Extend the local MCP roster with a bounded fleet query when inventory is configured.
pub(crate) fn list_fleet_runs(state: &Path) -> Vec<Value> {
    let mut local = crate::records::list_runs(state);
    if std::fs::symlink_metadata(crate::doctor_sources::inventory_path())
        .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
    {
        return local;
    }
    match query(state, Some("--all-hosts"), Duration::from_secs(45))
        .map(|mut listing| listing["runs"].take())
    {
        Ok(Value::Array(rows)) => {
            let remote: Vec<_> = rows
                .into_iter()
                .filter(|row| row["host"].as_str().is_some_and(|host| !host.is_empty()))
                .filter(|row| {
                    row["run_id"]
                        .as_str()
                        .is_some_and(pg_worker_core::run::record::valid_run_id)
                        || row["status"] == "unknown"
                })
                .collect();
            if !remote.is_empty() {
                local.extend(remote);
                pg_worker_core::run::roster::deduplicate(&mut local);
            }
        }
        _ => local.push(serde_json::json!({
            "host": "remote-query", "status": "unknown", "reason": "host query failed"
        })),
    }
    local
}

/// List each run once. Keep the collector's SSH bounds and host diagnostics.
pub(crate) fn execute(args: &[String], out: &mut dyn Write) -> Result<(), String> {
    const USAGE: &str = "usage: pg-spawnd ps [--state PATH] [--local | --all-hosts]";
    let mut args = args.iter().map(String::as_str);
    let mut state = None;
    let mut scope = None;
    while let Some(flag) = args.next() {
        match flag {
            "--state" if state.is_none() => state = Some(args.next().ok_or(USAGE)?),
            "--local" | "--all-hosts" if scope.is_none() => scope = Some(flag),
            "--help" | "-h" => return writeln!(out, "{USAGE}").map_err(|e| e.to_string()),
            _ => return Err(USAGE.into()),
        }
    }
    let state = crate::state::resolve_state(state, |key| std::env::var_os(key))?;
    let mut result = query(&state, scope, Duration::from_secs(60))?;
    let rows = result["runs"].as_array_mut().ok_or("ps missing runs")?;
    pg_worker_core::run::roster::deduplicate(rows);
    writeln!(out, "{result}").map_err(|error| error.to_string())
}

/// Run a local MCP fixture with an empty per-process fleet inventory.
#[cfg(all(test, target_os = "linux"))]
pub(crate) fn ran_with_empty_inventory() -> bool {
    const MARKER: &str = "PG_TEST_EMPTY_PS_INVENTORY";
    if std::env::var_os(MARKER).is_some() {
        return false;
    }
    let config = tempfile::tempdir().unwrap();
    let thread = std::thread::current();
    let result = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", thread.name().unwrap(), "--nocapture"])
        .env("XDG_CONFIG_HOME", config.path())
        .env(MARKER, "1")
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    true
}
