//! The warn-only changelog and docs step of the push check (D-653): it reports and never refuses.
use pg_worker_core::{host_command, writer_publish};
use std::{
    ffi::OsStr,
    path::Path,
    process::{Command, Stdio},
    time::Duration,
};

/// The time the step may take before it is given up.
const LIMIT: Duration = Duration::from_secs(60);

/// Print what the step finds for the pushed range.
pub(super) fn warn(repo: &Path, base: &str, head: &str) {
    let preparation = std::env::var_os(super::MANAGED_POLICY);
    eprint!(
        "{}",
        report(repo, base, head, preparation.as_deref(), LIMIT)
    );
}

/// The step's text. It runs the policy program the managed hook prepared and verified, so no Cargo
/// build starts inside the push; without that program the step is skipped. Whatever goes wrong
/// (no program, a failed run, the time limit) is a line of text here and never a refusal.
fn report(
    repo: &Path,
    base: &str,
    head: &str,
    preparation: Option<&OsStr>,
    limit: Duration,
) -> String {
    let Some(preparation) = preparation else {
        return "pre-push: changelog and docs check skipped: no prepared policy\n".into();
    };
    match writer_publish::prepared_policy(repo, base, Path::new(preparation)) {
        Ok(policy) => run(&policy, repo, base, head, limit),
        Err(reason) => format!("pre-push: changelog and docs check skipped: {reason}\n"),
    }
}

/// Run the check with `policy` on `base..head` and return its output as text.
fn run(policy: &Path, repo: &Path, base: &str, head: &str, limit: Duration) -> String {
    let mut command = Command::new(policy);
    command
        .current_dir(repo)
        .args(["--check-changelog-docs", "--base", base, "--head", head])
        .arg("--warn-only")
        .stdin(Stdio::null());
    match host_command::capture_with_environment(&mut command, limit) {
        Ok(output) => format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        ),
        Err(error) => format!(
            "pre-push: changelog and docs check gave no result ({error}); it only warns, the push goes on\n"
        ),
    }
}

#[cfg(all(test, unix))]
#[path = "changelog_tests.rs"]
mod tests;
