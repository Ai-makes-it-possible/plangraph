//! Main coverage receipts derived from the completed workflow's job results.
use serde_json::Value;

use super::{args::Args, command, selection::SUITES};

const VERSION: &str = "v1:";

/// The suite codes fit the status description. The run summary spells out each job name.
fn suite_jobs() -> impl Iterator<Item = (&'static str, &'static str)> {
    SUITES
        .into_iter()
        .zip(["py", "pg", "rust", "worker", "spike", "web", "ui"])
        .chain([
            ("helper", "help"),
            ("postgres-fixtures", "pfix"),
            ("rust-lint", "lint"),
            ("rust-cross", "cross"),
            ("rust-test", "test"),
            ("rust-worker-guard", "guard"),
            ("rust-windows", "win"),
            ("rust-windows-core", "wcore"),
        ])
}

/// List all absent or unsuccessful jobs in a baseline that promised the full set.
pub(super) fn problems(needs: &Value) -> impl Iterator<Item = String> + '_ {
    suite_jobs()
        .map(|(job, _)| job)
        .filter(|job| needs[job]["result"] != "success")
        .map(|job| pg_worker_core::ci_docs_only::failure(job, &needs[job]))
}

/// Encode an ordered list of covered suites.
fn suite_list(codes: impl Iterator<Item = &'static str>) -> String {
    format!("{VERSION}{}", codes.collect::<Vec<_>>().join(","))
}

/// Parse positive run coordinates only from a complete, current-format suite receipt.
pub(super) fn full_attempt(text: &str) -> Option<(u64, u64)> {
    let fields: Vec<_> = text.split(' ').collect();
    let ["full", "run", run, "attempt", attempt, "suites", suites] = fields.as_slice() else {
        return None;
    };
    if *suites != suite_list(suite_jobs().map(|(_, code)| code)) {
        return None;
    }
    let run: u64 = run.parse().ok()?;
    let attempt: u64 = attempt.parse().ok()?;
    (run > 0 && attempt > 0).then_some((run, attempt))
}

/// Publish a short status description and a job-by-job account of the coverage.
pub(super) fn record(argv: &[String]) -> Result<(), String> {
    let args = Args::parse(argv, &[], &["needs", "run-id", "attempt"])?;
    let run = args.id("run-id")?;
    let attempt = args.id("attempt")?;
    if run == 0 || attempt == 0 {
        return Err("positive run ID and attempt required".into());
    }
    let needs: Value =
        serde_json::from_str(args.required("needs")?).map_err(|_| "bad needs json")?;
    let mut report = String::from("### Main suite coverage\n\n");
    let mut covered = Vec::new();
    for (job, code) in suite_jobs() {
        let result = match needs[job]["result"].as_str() {
            Some("success") => {
                covered.push(code);
                "success"
            }
            Some("failure") => "failure",
            Some("skipped") => "skipped",
            Some("cancelled") => "cancelled",
            _ => "missing",
        };
        report.push_str(&format!("- {job}: {result}\n"));
    }
    eprint!("{report}");
    if std::env::var_os("GITHUB_STEP_SUMMARY").is_some_and(|path| !path.is_empty()) {
        command::append("GITHUB_STEP_SUMMARY", &report)?;
    }
    let tier = if covered.len() == suite_jobs().count() {
        "full"
    } else {
        "selected"
    };
    let suites = suite_list(covered.into_iter());
    println!("{tier} run {run} attempt {attempt} suites {suites}");
    Ok(())
}
