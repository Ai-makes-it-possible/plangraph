//! Run the changelog advisory and its preparation checks under a single deadline.
use super::MANAGED_POLICY;
use pg_worker_core::{host_command, writer_publish};
use std::{
    io::{self, Write},
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

// Leave time for an older hook's 60-second outer timeout to receive the warning.
const DOCS_LIMIT: Duration = Duration::from_secs(55);

/// Bind the prepared policy to this advisory call, or run the wrapper supplied by the caller.
pub(super) fn run(python: &str, wrapper: &str, base: &str, head: &str) -> i32 {
    let deadline = Instant::now() + DOCS_LIMIT;
    let mut command = if std::env::var_os(MANAGED_POLICY).is_some() {
        let mut command = Command::new("plangraph");
        command.args(["pre-push-open-pr", "--prepared-changelog-docs", base, head]);
        command
    } else {
        let mut command = Command::new(python);
        command.arg(wrapper).args(docs_flags(base, head));
        command
    };
    warn_changelog_docs(&mut command, deadline)
}

/// A child verifies its preparation record before running the protected policy.
pub(super) fn run_prepared(base: &str, head: &str) -> i32 {
    match prepared_command(base, head).and_then(launch) {
        Ok(code) => code,
        Err(reason) => {
            eprintln!("warning: check-changelog-docs: {reason}");
            1
        }
    }
}

/// Select only the executable verified against this repository and protected base.
fn prepared_command(base: &str, head: &str) -> Result<Command, String> {
    let repo = std::env::current_dir().map_err(|error| error.to_string())?;
    let pin = writer_publish::resolve_protected_base(&repo)?;
    let record = std::env::var_os(MANAGED_POLICY).ok_or("missing protected policy record")?;
    let policy = writer_publish::prepared_policy_executable(&repo, &pin, Path::new(&record))?;
    let mut command = Command::new(policy);
    command
        .arg("--check-changelog-docs")
        .args(docs_flags(base, head))
        .env("GIT_NO_REPLACE_OBJECTS", "1");
    Ok(command)
}

/// Relay the checker's status within the same process group as the bounded child.
fn launch(mut command: Command) -> Result<i32, String> {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        Err(command.exec().to_string())
    }
    #[cfg(not(unix))]
    command
        .status()
        .map(|status| status.code().unwrap_or(1))
        .map_err(|error| error.to_string())
}

/// Supply the same pushed range and advisory flag to either checker.
fn docs_flags<'a>(base: &'a str, head: &'a str) -> [&'a str; 5] {
    ["--base", base, "--head", head, "--warn-only"]
}

/// Show advisory diagnostics on stderr and report deadline expiry as a warning.
fn warn_changelog_docs(command: &mut Command, deadline: Instant) -> i32 {
    match host_command::capture_with_environment_until(command.stdin(Stdio::null()), deadline) {
        Ok(output) => {
            let mut stderr = io::stderr().lock();
            let _ = stderr.write_all(&output.stdout);
            let _ = stderr.write_all(&output.stderr);
            if !output.status.success() {
                let _ = writeln!(
                    stderr,
                    "warning: check-changelog-docs exited with {}",
                    output.status
                );
            }
        }
        Err(error) => eprintln!("warning: check-changelog-docs: {error}"),
    }
    0
}

#[cfg(test)]
mod changelog_tests {
    use super::*;

    /// The older Python hook must receive the Rust warning before its subprocess expires.
    #[test]
    fn changelog_deadline_precedes_legacy_timeout() {
        assert!(DOCS_LIMIT < Duration::from_secs(60));
    }
}
