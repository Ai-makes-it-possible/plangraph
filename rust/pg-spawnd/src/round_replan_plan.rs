//! Select the planning leg and group the counted files into bounded slices.
use super::{FileChange, Leg};
use crate::{errors::ToolError, placement::parameter};
use serde_json::{json, Value};
use std::{
    io::{self, Write},
    path::Path,
};

pub(super) const MAX_ATTEMPTS: u64 = 3;
pub(super) const EXHAUSTED: &str = "replan_plan_exhausted";
const MAX_EXPIRED_POLLS: u64 = 3;

/// Durable progress of one submission, charged only on evidence of a started planner.
pub(crate) struct Attempt<'a> {
    path: &'a Path,
    pub(super) job: &'a mut Value,
}

impl Attempt<'_> {
    /// Persist the intent before asking the adapter to launch a detached process.
    pub(crate) fn begin_submission(&mut self) -> Result<(), ToolError> {
        self.job["plan_submission_pending"] = json!(true);
        super::save(self.path, self.job).inspect_err(|_| {
            self.job["plan_submission_pending"] = Value::Null;
        })
    }

    /// A confirmed prelaunch failure leaves this job eligible for another submission.
    pub(crate) fn refused_submission(&mut self) -> Result<(), ToolError> {
        self.job["plan_submission_pending"] = Value::Null;
        super::save(self.path, self.job)
    }

    /// Reattach to the same run and leg after a transport failure or supervisor restart.
    pub(crate) fn submitted(&self) -> Option<(&str, &str, f64)> {
        let run = &self.job["plan_run"];
        Some((
            run["id"].as_str()?,
            run["leg"].as_str()?,
            run["deadline"].as_f64()?,
        ))
    }

    /// Save the submission before waiting for its launch or completion.
    pub(crate) fn bind(&mut self, id: &str, leg: &str, deadline: f64) -> Result<(), ToolError> {
        self.job["plan_run"] = json!({"id":id,"leg":leg,"deadline":deadline,"counted":false});
        self.job["plan_submission_pending"] = Value::Null;
        super::save(self.path, self.job)
    }

    /// Charge a started planner once, even if several receipts arrive for the run.
    pub(crate) fn started(&mut self) -> Result<(), ToolError> {
        if self.job["plan_run"]["counted"] != true {
            self.job["plan_attempts"] = json!(count(self.job) + 1);
            self.job["plan_run"]["counted"] = json!(true);
            super::save(self.path, self.job)?;
        }
        Ok(())
    }

    /// A settled run can no longer deliver a plan on a subsequent poll.
    pub(crate) fn settled(&mut self) {
        self.job["plan_run"] = Value::Null;
    }

    /// Charge a failed confirmation at the planner boundary after its deadline.
    pub(crate) fn confirm_poll<T>(&mut self, result: Result<T, ToolError>) -> Result<T, ToolError> {
        result.inspect_err(|_| {
            let run = &mut self.job["plan_run"];
            if run["deadline"]
                .as_f64()
                .is_some_and(|deadline| deadline <= pg_worker_core::run::finalize::now())
            {
                let failures = run["expired_polls"].as_u64().unwrap_or(0);
                run["expired_polls"] = json!(failures.saturating_add(1));
            }
        })
    }
}

/// Read the charged count, including jobs created before it was added.
fn count(job: &Value) -> u64 {
    job["plan_attempts"].as_u64().unwrap_or(0)
}

/// Retry an unstarted planner on the next pass and stop after three actual starts.
pub(super) fn attempt(
    path: &Path,
    job: &mut Value,
    ports: &dyn super::Ports,
) -> Result<(), ToolError> {
    let attempts = count(job);
    let already_started = job["plan_run"]["counted"] == true;
    if job["plan_submission_pending"] == true {
        return block_unconfirmed(path, job, ports, "spawn receipt was lost after submission");
    }
    if job["plan_run"].is_object() && (Attempt { path, job }).submitted().is_none() {
        return block_unconfirmed(path, job, ports, "invalid saved planner submission");
    }
    let error = if attempts >= MAX_ATTEMPTS && job["plan_run"].is_null() {
        parameter("the last planning attempt ended without a saved plan")
    } else {
        match super::plan_step(&mut Attempt { path, job }, ports) {
            Ok(()) => return super::save(path, job),
            Err(error) if job["plan_submission_pending"] == true => {
                return block_unconfirmed(path, job, ports, &error.into_error_data().message);
            }
            Err(error) if job["plan_run"].is_object() => {
                if job["plan_run"]["expired_polls"].as_u64().unwrap_or(0) >= MAX_EXPIRED_POLLS {
                    return block_unconfirmed(path, job, ports, &error.into_error_data().message);
                }
                return Err(error);
            }
            Err(error) if count(job) < MAX_ATTEMPTS => {
                if !already_started && count(job) == attempts && job["plan_notice"].is_null() {
                    super::report::save_prelaunch_notice(path, job, &error)?;
                    super::report::try_prelaunch_notice(path, job, ports);
                }
                return Err(error);
            }
            Err(error) => error,
        }
    };
    job["plan_exhausted"] = json!(true);
    Err(parameter(format!(
        "{EXHAUSTED}: {MAX_ATTEMPTS} attempts: {}",
        error.into_error_data().message
    )))
}

/// Keep the unresolved receipt and report the stop without submitting a second planner.
fn block_unconfirmed(
    path: &Path,
    job: &mut Value,
    ports: &dyn super::Ports,
    detail: &str,
) -> Result<(), ToolError> {
    let reason = format!("replan_planner_unconfirmed: {detail}");
    job["plan_exhausted"] = json!(true);
    job["error"] = json!(reason);
    super::report::save_block_notice(path, job, &reason)?;
    super::report::try_block_notice(path, job, ports);
    Err(parameter(reason))
}

/// Atomically publish a new private job without overwriting a saved attempt count.
pub(super) fn create_job(path: &Path, job: &Value) -> io::Result<bool> {
    let mut file = tempfile::NamedTempFile::new_in(path.parent().expect("job directory"))?;
    file.write_all(job.to_string().as_bytes())?;
    file.as_file().sync_all()?;
    match file.persist_noclobber(path) {
        Ok(_) => Ok(true),
        Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => Ok(false),
        Err(error) => Err(error.error),
    }
}

/// The strongest available planning leg; the name decides a tie so the choice is stable.
pub(crate) fn strongest_leg(legs: &[Leg]) -> Option<&Leg> {
    legs.iter()
        .filter(|l| l.planning && l.available)
        .max_by(|a, b| {
            a.intelligence
                .total_cmp(&b.intelligence)
                .then_with(|| b.name.cmp(&a.name))
        })
}

fn generated(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    name == "Cargo.lock"
        || name.ends_with(".lock")
        || name.contains(".generated.")
        || name.contains("_generated.")
        || path.split('/').any(|part| part == "generated")
}

/// Changed files that count toward the slice size.
pub(crate) fn counted(files: &[FileChange]) -> Vec<FileChange> {
    let mut kept: Vec<_> = files
        .iter()
        .filter(|f| !generated(&f.path))
        .cloned()
        .collect();
    kept.sort_by(|a, b| a.path.cmp(&b.path));
    kept
}

/// Greedy grouping by path order: a group closes before it would pass `target` lines; a file
/// above the target stands alone.
#[cfg(test)]
pub(crate) fn group_files(files: &[FileChange], target: u64) -> Vec<Vec<String>> {
    let (mut groups, mut current, mut lines) = (vec![], vec![], 0u64);
    for file in files {
        if !current.is_empty() && lines + file.lines > target {
            groups.push(std::mem::take(&mut current));
            lines = 0;
        }
        current.push(file.path.clone());
        lines += file.lines;
    }
    if !current.is_empty() {
        groups.push(current);
    }
    groups
}

/// Identify shared test entry points whose changes must land in their own slices.
pub(crate) fn shared_test_runner(path: &str) -> bool {
    matches!(
        path,
        ".github/workflows/tests.yml"
            | "pyproject.toml"
            | "rust/.config/nextest.toml"
            | "tests/conftest.py"
            | "rust/plangraph-cli/src/ci_select/entry.rs"
    ) || matches!(
        path.strip_prefix("tools/")
            .and_then(|name| name.strip_suffix(".py")),
        Some("affected_tests" | "pgtest" | "preflight")
    )
}

/// The current selectors are isolated whenever they change.
#[test]
fn alpha_regression_current_shared_test_runners_get_isolated_slices() {
    assert!(shared_test_runner(
        "rust/plangraph-cli/src/ci_select/entry.rs"
    ));
    assert!(shared_test_runner("tools/pgtest.py"));
}
