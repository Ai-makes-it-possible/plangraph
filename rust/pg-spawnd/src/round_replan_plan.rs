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

/// Persist an attempt before calling the planner, including attempts interrupted by a restart.
pub(super) fn attempt(
    path: &Path,
    job: &mut Value,
    ports: &dyn super::Ports,
) -> Result<(), ToolError> {
    let attempts = job["plan_attempts"].as_u64().unwrap_or(0);
    let error = if attempts >= MAX_ATTEMPTS {
        parameter("the last planning attempt ended without a saved plan")
    } else {
        job["plan_attempts"] = json!(attempts + 1);
        super::save(path, job)?;
        match super::plan_step(job, ports) {
            Ok(()) => return super::save(path, job),
            Err(error) if attempts + 1 < MAX_ATTEMPTS => return Err(error),
            Err(error) => error,
        }
    };
    job["plan_exhausted"] = json!(true);
    Err(parameter(format!(
        "{EXHAUSTED}: {MAX_ATTEMPTS} attempts: {}",
        error.into_error_data().message
    )))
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
