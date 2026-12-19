//! Test failures reported by Cargo and pytest.

use std::io::{self, BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Command, ExitStatus, Stdio};

/// The observations from Cargo's streamed libtest output, grouped by test binary.
#[derive(Default)]
pub(crate) struct RustFailures {
    pub(crate) positive: bool,
    pub(crate) groups: Vec<Vec<String>>,
    pending: Vec<String>,
}

impl RustFailures {
    /// Record live libtest results, retaining failure names after each binary finishes.
    pub(crate) fn observe(&mut self, line: &str) {
        let line = line.trim();
        if let Some(name) = line
            .strip_prefix("test ")
            .and_then(|line| line.strip_suffix(" ... FAILED"))
        {
            self.pending.push(name.to_owned());
        }
        if let Some(result) = line.strip_prefix("test result: ") {
            if let Some(passed) = result
                .strip_prefix("ok. ")
                .and_then(|value| value.split_once(" passed;"))
            {
                self.positive |= passed.0.parse::<u64>().is_ok_and(|count| count > 0);
            }
            if result.starts_with("FAILED.") {
                self.groups.push(std::mem::take(&mut self.pending));
            }
        }
    }
}

/// Decode Cargo's replay hint to the package and binary kind and name.
pub(crate) fn cargo_target(line: &str) -> Option<String> {
    let line = line.trim();
    let line = line
        .strip_prefix("error: test failed, to rerun pass ")
        .unwrap_or(line)
        .trim_start_matches("- ");
    let hint = line.strip_prefix('`')?.strip_suffix('`')?;
    let mut parts = hint.split_whitespace().peekable();
    let mut package = None;
    let mut target = None;
    while let Some(arg) = parts.next() {
        match arg {
            "-p" | "--package" => package = parts.next(),
            "--lib" => target = Some("lib".to_owned()),
            "--test" | "--bin" => target = Some(format!("{}/{}", &arg[2..], parts.next()?)),
            _ => {}
        }
    }
    Some(
        format!("{}/{}", package.unwrap_or(""), target?)
            .trim_start_matches('/')
            .into(),
    )
}

/// Use the checkout toolchain, retain failures, and require a named pass for an exact retry.
pub(super) fn pytest(command: &mut Command, failures: &mut Vec<String>) -> io::Result<ExitStatus> {
    let checkout = command.get_current_dir().unwrap_or_else(|| Path::new("."));
    // Rustup cannot discover the checkout pin after a fixture changes into its own repository.
    if let Some(channel) =
        pg_worker_core::env_check::pinned_channel(checkout).map_err(io::Error::other)?
    {
        command.env("RUSTUP_TOOLCHAIN", channel);
    }
    let mut args = command.get_args();
    let selected = args
        .any(|arg| arg == super::retry::PYTEST_REPLAY_REPORT)
        .then(|| {
            args.last()
                .and_then(|arg| arg.to_str())
                .filter(|node| super::replay::valid_node(node))
                .map(str::to_owned)
        })
        .flatten();
    let mut child = pg_worker_core::stall::spawn_retrying(command.stdout(Stdio::piped()))?;
    let mut stdout = BufReader::new(child.stdout.take().expect("piped pytest stdout"));
    let mut line = Vec::new();
    let mut found = Vec::new();
    let mut selected_passed = false;
    while stdout.read_until(b'\n', &mut line)? != 0 {
        let _ = io::stdout().write_all(&line);
        let text = String::from_utf8_lossy(&line);
        let trimmed = text.trim();
        if let Some(node) = trimmed.strip_prefix("PASSED ") {
            selected_passed |= selected.as_deref() == Some(node);
        }
        // A timeout has no replay: a second run would meet the same hang without the watchdog.
        let (prefix, node) = if let Some(node) = trimmed.strip_prefix("TIMED OUT: ") {
            ("pytest-timeout", Some(node))
        } else {
            ("pytest", trimmed.strip_prefix("FAILED "))
        };
        if let Some(node) = node {
            let node = node.split_once(" - ").map_or(node, |(node, _)| node);
            if node.contains("::") {
                let row = format!("{prefix} {node}");
                if !found.contains(&row) {
                    found.push(row);
                }
            }
        }
        line.clear();
    }
    let status = child.wait()?;
    if !status.success() {
        failures.extend(found);
    } else if let Some(node) = selected.filter(|_| !selected_passed) {
        eprintln!("fast-checks: pytest did not report a passing result for {node}");
        return Ok(zero_test_status());
    }
    Ok(status)
}

/// Fail a test step whose process succeeded without producing the required evidence.
#[cfg(unix)]
pub(super) fn zero_test_status() -> ExitStatus {
    use std::os::unix::process::ExitStatusExt;
    ExitStatus::from_raw(1 << 8)
}

/// Fail a test step whose process succeeded without producing the required evidence.
#[cfg(windows)]
pub(super) fn zero_test_status() -> ExitStatus {
    use std::os::windows::process::ExitStatusExt;
    ExitStatus::from_raw(1)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// Cargo launched by pytest from a temporary repository still uses the checked-out pin.
    #[test]
    fn pytest_inherits_the_checkout_toolchain_pin() {
        let checkout = tempfile::tempdir().unwrap();
        std::fs::write(
            checkout.path().join("rust-toolchain.toml"),
            "[toolchain]\nchannel = \"1.2.3\"\n",
        )
        .unwrap();
        let fixture = tempfile::tempdir().unwrap();
        let mut command = Command::new("sh");
        command
            .current_dir(checkout.path())
            .env("RUSTUP_TOOLCHAIN", "stable")
            .arg("-c")
            .arg("cd \"$1\" && test \"$RUSTUP_TOOLCHAIN\" = 1.2.3")
            .arg("fixture")
            .arg(fixture.path());
        assert!(pytest(&mut command, &mut Vec::new()).unwrap().success());
    }

    /// A named retry needs a passing report for its own node before it clears a failure.
    #[test]
    fn named_pytest_retry_requires_the_selected_pass() {
        let node = "tests/test_fixture.py::test_selected";
        for (report, code, expected) in [
            ("1 skipped", "0", false),
            ("PASSED tests/test_fixture.py::test_sibling", "0", false),
            ("fixture could not compile", "1", false),
            ("PASSED tests/test_fixture.py::test_selected", "0", true),
        ] {
            let mut command = Command::new("sh");
            command.args([
                "-c",
                "printf '%s\\n' \"$1\"; exit \"$2\"",
                "pytest",
                report,
                code,
                super::super::retry::PYTEST_REPLAY_REPORT,
                "--",
                node,
            ]);
            let status = pytest(&mut command, &mut Vec::new()).unwrap();
            assert_eq!(status.success(), expected, "{report}");
        }
    }

    /// An ordinary targeted invocation uses pytest's exit status without a passed report.
    #[test]
    fn ordinary_named_pytest_can_pass_without_a_passed_summary() {
        let mut command = Command::new("sh");
        command.args([
            "-c",
            "printf '1 passed, 1 skipped\\n'",
            "pytest",
            "--",
            "t.py::b",
        ]);
        assert!(pytest(&mut command, &mut Vec::new()).unwrap().success());
    }

    /// A timed-out node is recorded under its own prefix, which the replay never accepts.
    #[test]
    fn pytest_timeouts_are_recorded_apart_from_failures() {
        let mut command = Command::new("sh");
        command.args([
            "-c",
            "printf 'FAILED t.py::a - x\\nTIMED OUT: t.py::b\\n'; exit 1",
        ]);
        let mut failures = Vec::new();
        pytest(&mut command, &mut failures).unwrap();
        assert_eq!(failures, ["pytest t.py::a", "pytest-timeout t.py::b"]);
    }
}
