//! Read the selected steps and affected-test coverage from a fast-check plan.

use super::test_python;
use std::path::Path;

/// How often a plan runs the bare-Python guard: as its own step, plus once inside the affected
/// tests when their selection holds it.
pub(super) fn guard_runs(root: &Path, plan: &str, changed: &str) -> usize {
    let own =
        plan.contains("rust-test-env: python3 -m pytest -q tests/test_spawner_import_guard.py");
    let selection = test_python::command()
        .current_dir(root)
        .args([
            "tools/affected_tests.py",
            "--base",
            "origin/main",
            "--local",
            "--files-only",
        ])
        .args(["--changed", changed])
        .output()
        .unwrap();
    let selected = String::from_utf8_lossy(&selection.stdout)
        .lines()
        .next()
        .unwrap_or_default()
        .contains("\"tests/test_spawner_import_guard.py\"");
    usize::from(own) + usize::from(plan.contains("affected-tests:") && selected)
}

/// The command of the plan step `label`.
pub(super) fn plan_line<'a>(plan: &'a str, label: &str) -> &'a str {
    plan.lines()
        .find_map(|line| line.strip_prefix(&format!("{label}: ")))
        .unwrap_or_else(|| panic!("no {label} step: {plan}"))
}
