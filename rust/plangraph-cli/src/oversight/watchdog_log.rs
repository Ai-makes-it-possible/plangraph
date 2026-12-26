//! Keep the stall watchdog's observation and delivery in its existing tick and log transitions.
use super::journal::{changes, Rows};
use crate::atomic;
use serde_json::Value;
use std::{collections::BTreeMap, path::Path, process::Command};

/// Run one tick with the subprocess limits of the watchdog and preserve its exit status.
pub(super) fn tick(
    home: &Path,
    env: &BTreeMap<String, String>,
    args: &[String],
) -> Result<i32, String> {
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
    // The Python tick permits 120 s for round-watch plus 20 s for each outbox
    // delivery, in addition to probes. The queue has no fixed length.
    let output = cmd
        .output()
        .map_err(|error| format!("stall watchdog: {error}"))?;
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !stderr.is_empty() {
        eprint!("{stderr}");
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let (mut current, complete) = observation(&stdout, |line| println!("{line}"));
    let status = output.status.code().unwrap_or(1);
    let reported_error = stdout
        .lines()
        .find_map(|line| line.strip_prefix("! stall watchdog error "));
    if !complete || (status != 0 && reported_error.is_none()) {
        let error = format!(
            "stall watchdog output incomplete (status {})",
            output.status
        );
        if status == 0 {
            return Err(error);
        }
        eprintln!("{error}");
        return Ok(status);
    }

    let old = old.unwrap_or_default();
    let claims_read = !stdout.contains("! stall watchdog warning keeper skipped")
        && reported_error.is_none_or(|error| error.starts_with("delivery-"));
    let round_read = !current.keys().any(|key| {
        key.starts_with("[\"round-watch-unavailable\",")
            || key.starts_with("[\"round-watch-failed\",")
    });
    let samples =
        super::inbox::read_json::<Value>(&directory.join("stuck-samples.json")).unwrap_or_default();
    for (key, row) in &old {
        if !current.contains_key(key) && held(key, samples.as_ref(), claims_read, round_read) {
            current.insert(key.clone(), row.clone());
        }
    }
    for line in changes(&old, &current, true) {
        println!("{line}");
    }
    super::inbox::write_json(&checkpoint, &current)?;
    Ok(status)
}

/// A skipped source or a rate-limited process sample cannot establish recovery.
fn held(key: &str, samples: Option<&Value>, claims_read: bool, round_read: bool) -> bool {
    let Ok(key) = serde_json::from_str::<Vec<Value>>(key) else {
        return false;
    };
    let Some(rule) = key.first().and_then(Value::as_str) else {
        return false;
    };
    if matches!(rule, "idle-claim" | "invalid-claim-session") {
        return !claims_read;
    }
    if rule.starts_with("round-") && key.len() > 5 {
        return !round_read;
    }
    if matches!(
        rule,
        "stuck-watch-idle" | "stuck-watch-reap" | "stuck-watch-report"
    ) {
        return key.get(1).and_then(Value::as_str).is_some_and(|run| {
            samples.is_none_or(|samples| samples[run]["condition"][0].as_str() == Some(rule))
        });
    }
    false
}

/// Identify a stall by its rule and work. Changing elapsed times do not change the finding.
fn observation(output: &str, mut log: impl FnMut(&str)) -> (Rows, bool) {
    let mut rows = Rows::new();
    let mut complete = true;
    let mut saw_status = false;
    for line in output.lines() {
        if line == "watchdog ok" {
            saw_status = true;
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
        saw_status = true;
        let mut key = Vec::from(
            ["rule", "run_id", "item_key", "host", "pid"].map(|field| row[field].clone()),
        );
        if ["session", "task", "round"]
            .iter()
            .any(|field| !row[*field].is_null())
        {
            key.extend(["session", "task", "round"].map(|field| row[field].clone()));
        }
        if let Some(object) = row.as_object_mut() {
            for field in ["age", "seconds_silent", "noticed_at"] {
                object.remove(field);
            }
        }
        let safe = pg_worker_core::redact::redact(&format!("! stall {row}"));
        rows.insert(serde_json::json!(key).to_string(), safe);
    }
    (rows, complete && saw_status)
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

/// Run the same wrapper as the unit against a child that changes coverage across ticks.
#[cfg(unix)]
#[test]
fn tick_keeps_skipped_checks_and_preserves_child_status() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path();
    let cmd = root.join("python");
    let env = BTreeMap::from([(
        "PLANGRAPH_SPAWN_STATE".into(),
        root.to_string_lossy().into(),
    )]);
    let args = [cmd.to_string_lossy().into_owned()];
    let journal = root.join("watchdog/journal.json");
    let samples = root.join("watchdog/stuck-samples.json");
    let run = |script: &str| {
        pg_worker_core::executable_test_support::write_executable(&cmd, script);
        tick(root, &env, &args).unwrap()
    };
    assert_eq!(
        run(r#"#!/bin/sh
printf '%s\n' '! stall {"rule":"round-wait","session":"one","task":"first"}'
printf '%s\n' '! stall {"rule":"round-wait","session":"two","task":"second"}'
printf '%s\n' '! stall {"rule":"idle-claim","item_key":"fixture"}'
printf '%s\n' '! stall {"rule":"stuck-watch-idle","run_id":"work"}'
"#),
        0
    );
    let state = || super::inbox::read_json::<Rows>(&journal).unwrap().unwrap();
    assert_eq!(state().len(), 4);
    std::fs::write(
        &samples,
        r#"{"work":{"condition":["stuck-watch-idle","idle"]}}"#,
    )
    .unwrap();
    let prior_rounds: BTreeMap<_, _> = state()
        .into_iter()
        .filter(|(_, row)| row.contains("round-wait"))
        .collect();
    for rule in ["round-watch-unavailable", "round-watch-failed"] {
        let script = format!("#!/bin/sh\nprintf '%s\\n' '! stall {{\"rule\":\"{rule}\"}}' '! stall watchdog warning keeper skipped Unreachable'\n");
        assert_eq!(run(&script), 0);
        let held = state();
        assert!(prior_rounds
            .iter()
            .all(|(key, row)| held.get(key) == Some(row)));
        assert!(held.values().any(|row| row.contains(rule)));
        assert_eq!(held.len(), 5, "{held:?}");
    }
    assert_eq!(run("#!/bin/sh\nprintf '%s\\n' 'watchdog ok' '! stall watchdog warning keeper skipped Unreachable' '! stall watchdog error delivery-Timeout'\nexit 7\n"), 7);
    let held = state();
    assert_eq!(held.len(), 2, "{held:?}");
    assert!(held.values().any(|row| row.contains("idle-claim")));
    assert!(held.values().any(|row| row.contains("stuck-watch-idle")));
    assert_eq!(run("#!/bin/sh\necho 'partial output'\nexit 9\n"), 9);
    assert_eq!(state(), held);
    std::fs::write(&samples, "{}").unwrap();
    assert_eq!(run("#!/bin/sh\necho 'watchdog ok'\n"), 0);
    assert!(state().is_empty());
}
