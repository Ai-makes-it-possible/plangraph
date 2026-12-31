//! Replay of one failed `repository-guards` workflow step against the new head.

use super::{one_failed_step, Check};
use pg_worker_core::host_command::capture;
use serde_json::Value;
use std::{path::Path, process::Command, time::Duration};

/// The one command line of the guard step. The replay accepts nothing else.
const COMMAND: &str = "ci repository-guards --base \"$PRECHECK_BASE\" --head \"$PRECHECK_HEAD\"";

/// Accept a job whose only failed step is the guard step, read from the workflow of the FAILED
/// head, and name step, command and that head in the check.
pub(super) fn step(source: &str, job: &Value, name: &str, old_head: &str) -> Option<Check> {
    use saphyr::{LoadableYamlNode, Yaml};
    if !one_failed_step(job) {
        return None;
    }
    let failed = job["steps"]
        .as_array()?
        .iter()
        .find(|step| step["conclusion"] == "failure")?["name"]
        .as_str()?;
    let docs = Yaml::load_from_str(source).ok()?;
    let jobs = docs.first()?.as_mapping_get("jobs")?.as_mapping()?;
    let mut same = jobs
        .values()
        .filter(|candidate| candidate.as_mapping_get("name").and_then(Yaml::as_str) == Some(name));
    let (Some(found), None) = (same.next(), same.next()) else {
        return None;
    };
    let mut matching = found
        .as_mapping_get("steps")?
        .as_sequence()?
        .iter()
        .filter(|step| {
            let run = step.as_mapping_get("run").and_then(Yaml::as_str);
            step.as_mapping_get("name")
                .and_then(Yaml::as_str)
                .map(str::to_owned)
                == Some(failed.to_owned())
                || (step.as_mapping_get("name").is_none()
                    && run.is_some_and(|run| {
                        run.lines()
                            .next()
                            .is_some_and(|line| format!("Run {line}") == failed)
                    }))
        });
    let (Some(step), None) = (matching.next(), matching.next()) else {
        return None;
    };
    let run = step.as_mapping_get("run").and_then(Yaml::as_str)?;
    let mut calls = run
        .lines()
        .filter(|line| line.contains("repository-guards"));
    let (Some(line), None) = (calls.next(), calls.next()) else {
        return None;
    };
    let line = line.trim().strip_prefix("exec ").unwrap_or(line.trim());
    let (_, tail) = line.split_once(" -- ")?;
    (tail == COMMAND).then(|| {
        Check::Guard(vec![
            failed.to_owned(),
            COMMAND.to_owned(),
            old_head.to_owned(),
        ])
    })
}

/// Run the guard of the protected base's program against the new head; exit 0 is required.
pub(super) fn run(
    program: &Path,
    checkout: &Path,
    base: &str,
    head: &str,
    budget: Duration,
) -> Result<(), String> {
    let mut command = Command::new(program);
    command
        .args(["ci", "repository-guards", "--base", base, "--head", head])
        .current_dir(checkout);
    crate::fast_checks::replay::scrub_test_env(&mut command);
    let output = capture(&mut command, budget).map_err(|error| error.to_string())?;
    super::super::super::join_check::check_output(output)
}
