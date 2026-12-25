//! Name suite jobs left outside a pull request's selection.
use std::env;

use super::command::append;

/// Job name, the outputs of which any one starts it, and whether it also needs a full run.
const JOBS: [(&str, &[&str], bool); 13] = [
    (
        "Fleet projection helper (one release build)",
        &["pytest", "pytest-postgres"],
        true,
    ),
    ("Python tests, general", &["pytest"], false),
    ("UI tests in headless Chromium", &["browser"], false),
    (
        "Build PostgreSQL integration fixtures",
        &["pytest-postgres"],
        false,
    ),
    (
        "Python tests, Postgres keeper: contract and storage",
        &["pytest-postgres"],
        false,
    ),
    (
        "Rust workspace on Linux: fmt, clippy, tests",
        &["rust"],
        false,
    ),
    ("Rust lint: fmt and clippy", &["rust"], false),
    ("Rust cross check and doc tests", &["rust"], false),
    ("Rust workspace tests", &["rust"], true),
    ("Rust worker crate", &["rust-worker"], false),
    (
        "Rust worker admission-policy guard tests",
        &["rust-worker"],
        true,
    ),
    ("Rust replay spike tests", &["rust-spike"], false),
    (
        "Keeper report parity on PostgreSQL",
        &["pytest-postgres", "rust"],
        false,
    ),
];

/// One summary line per suite job that the selection in `report` leaves out.
fn lines(report: &str) -> String {
    let set = |key: &str| {
        report
            .lines()
            .any(|line| line.split_once('=') == Some((key, "true")))
    };
    JOBS.iter()
        .filter(|(_, outputs, full_only)| {
            !outputs.iter().any(|key| set(key)) || (*full_only && !set("full"))
        })
        .map(|(name, ..)| format!("- outside this PR selection: {name}\n"))
        .collect()
}

/// Append those lines to the run summary; a run that reuses an earlier result skips nothing new.
pub(super) fn summarize(report: &str) -> Result<(), String> {
    if env::var_os("GITHUB_STEP_SUMMARY").is_none_or(|path| path.is_empty())
        || report.lines().any(|line| line.starts_with("duplicate="))
    {
        return Ok(());
    }
    append("GITHUB_STEP_SUMMARY", &lines(report))
}
