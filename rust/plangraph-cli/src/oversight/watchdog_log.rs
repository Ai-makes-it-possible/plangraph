//! Keep the stall watchdog's observation and delivery in its existing tick and log transitions.
use super::journal::{changes, Rows};
use crate::atomic;
use serde_json::Value;
use std::{collections::BTreeMap, path::Path, process::Command, time::Duration};

/// Run one bounded tick, preserving its status and diagnostics.
pub(super) fn tick(
    home: &Path,
    env: &BTreeMap<String, String>,
    args: &[String],
) -> Result<(), String> {
    let [python] = args else {
        return Err("usage: plangraph oversight watchdog-tick PYTHON".into());
    };
    let state = env
        .get("PLANGRAPH_SPAWN_STATE")
        .map_or_else(|| crate::paths::state(home), std::path::PathBuf::from);
    let directory = state.join("watchdog");
    super::inbox::private_dirs(&directory)?;
    let checkpoint = directory.join("journal.json");
    let _lock = atomic::lock(&checkpoint).map_err(|error| error.to_string())?;
    let old = super::inbox::read_json::<Rows>(&checkpoint).unwrap_or_else(|error| {
        eprintln!("stall watchdog journal state: {error}");
        None
    });
    let mut cmd = Command::new(python);
    cmd.envs(env)
        .args(["-m", "plangraph.spawner.stall_watchdog", "tick"]);
    let output = pg_worker_core::host_command::capture(&mut cmd, Duration::from_secs(110))
        .map_err(|error| format!("stall watchdog: {error}"))?;
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !stderr.is_empty() {
        eprint!("{stderr}");
    }
    let (new, complete) = observation(&String::from_utf8_lossy(&output.stdout), |line| {
        println!("{line}");
    });
    let success = output.status.success() && complete;
    let mut old = old.unwrap_or_default();
    for line in changes(&old, &new, success) {
        println!("{line}");
    }
    if success {
        super::inbox::write_json(&checkpoint, &new)?;
        Ok(())
    } else {
        old.extend(new);
        super::inbox::write_json(&checkpoint, &old)?;
        Err(format!(
            "stall watchdog output incomplete (status {})",
            output.status
        ))
    }
}

/// Identify a stall by its rule and work. Changing elapsed times do not change the finding.
fn observation(output: &str, mut log: impl FnMut(&str)) -> (Rows, bool) {
    let mut rows = Rows::new();
    let mut complete = !output.is_empty();
    for line in output.lines() {
        if line == "watchdog ok" {
            continue;
        }
        let Some(json) = line
            .strip_prefix("! stall ")
            .filter(|line| line.starts_with('{'))
        else {
            log(line);
            continue;
        };
        let Some(mut row) = serde_json::from_str::<Value>(json)
            .ok()
            .filter(|row| row["rule"].is_string())
        else {
            log(line);
            complete = false;
            continue;
        };
        let key = ["rule", "run_id", "item_key", "host", "pid"].map(|field| row[field].clone());
        if let Some(object) = row.as_object_mut() {
            for field in ["age", "seconds_silent", "noticed_at"] {
                object.remove(field);
            }
        }
        let safe = pg_worker_core::redact::redact(&format!("! stall {row}"));
        rows.insert(serde_json::json!(key).to_string(), safe);
    }
    (rows, complete)
}

#[cfg(test)]
#[test]
fn watchdog_passes_errors_through_and_counts_the_same_stall() {
    let first = "! stall {\"rule\":\"idle\",\"run_id\":\"fixture-run\",\"age\":100}\n";
    let second = "! stall {\"rule\":\"idle\",\"run_id\":\"fixture-run\",\"age\":220}\n! stall watchdog error delivery-failed\n";
    let (old, _) = observation(first, |_| panic!("unexpected extra output"));
    let mut diagnostic = Vec::new();
    let (new, complete) = observation(second, |line| diagnostic.push(line.to_owned()));
    assert!(complete);
    assert_eq!(diagnostic, ["! stall watchdog error delivery-failed"]);
    assert_eq!(changes(&old, &new, true), ["FINDINGS unchanged=1"]);
    let (ended, complete) = observation("watchdog ok\n", |_| ());
    assert!(complete);
    assert!(changes(&old, &ended, true)[0].starts_with("FINDING ended "));
}
