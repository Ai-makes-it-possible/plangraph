//! Cargo runner for standalone worker test binaries in affected CI.
use pg_worker_core::host_command;
use std::{
    io::{self, Write},
    path::Path,
    process::{Command, Output, Stdio},
    time::{Duration, Instant},
};

pub(super) const ACTION: &str = "worker-test-binary";
const LIST_TIMEOUT: Duration = Duration::from_secs(30);
// Allow three times the hosted runtime measured for unrestricted_policy_is_test_only.
const HOSTED_SLOWEST_TEST_SECONDS: u64 = 111;
const TEST_TIMEOUT: Duration = Duration::from_secs(3 * HOSTED_SLOWEST_TEST_SECONDS);
const TEST_TIMEOUT_OVERRIDES: &[(&str, &str, Duration)] = &[
    // This harness runs multiple nested admission checks and compilation probes.
    (
        "admission_policy_guard_probes",
        "admission_guard_rejects_bypass_probes",
        Duration::from_secs(600),
    ),
];
const OUTPUT_LIMIT: usize = 1024 * 1024;
const PREVIEW: usize = 8 * 1024;

/// Run the tests selected by Cargo with an independent deadline for each test.
pub(in super::super) fn run(args: &[String]) -> Result<bool, String> {
    run_with_timeout(args, test_deadline, &mut io::stdout().lock(), capture)
        .map_err(|error| error.to_string())
}

/// Match an override by Cargo target and exact libtest name, independent of its artifact hash.
fn test_deadline(binary: &str, name: &str) -> Duration {
    let target = binary
        .rsplit_once('-')
        .filter(|(_, hash)| hash.len() == 16 && hash.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .map_or(binary, |(target, _)| target);
    TEST_TIMEOUT_OVERRIDES
        .iter()
        .find(|(listed_target, listed_name, _)| *listed_target == target && *listed_name == name)
        .map_or(TEST_TIMEOUT, |(_, _, deadline)| *deadline)
}

/// Accept selection options and retain the ones that still govern an exact execution.
fn execution_modes(filters: &[String]) -> io::Result<Vec<&str>> {
    let mut modes = Vec::new();
    let mut filters = filters.iter().map(String::as_str);
    while let Some(filter) = filters.next() {
        match filter {
            "--ignored" | "--include-ignored" => modes.push(filter),
            "--exact" => (),
            "--skip" => {
                filters
                    .next()
                    .filter(|value| !value.starts_with('-'))
                    .ok_or_else(|| io::Error::other("--skip requires a test name"))?;
            }
            flag if flag.starts_with("--skip=") => (),
            flag if flag.starts_with('-') => {
                return Err(io::Error::other(format!(
                    "unsupported worker libtest option: {flag}"
                )));
            }
            _ => (),
        }
    }
    Ok(modes)
}

#[derive(PartialEq, Eq)]
enum Case {
    Passed,
    Failed,
    Ignored,
}

impl Case {
    /// Emit the standard name and outcome consumed by the replay readers.
    fn label(&self) -> &'static str {
        match self {
            Self::Passed => "ok",
            Self::Failed => "FAILED",
            Self::Ignored => "ignored",
        }
    }
}

/// Produce one libtest summary for the Cargo target and keep every case's outcome.
fn run_with_timeout(
    args: &[String],
    deadline_for: impl Fn(&str, &str) -> Duration,
    log: &mut impl Write,
    mut launch: impl FnMut(&mut Command, Duration) -> io::Result<Output>,
) -> io::Result<bool> {
    let (binary, filters) = args
        .split_first()
        .ok_or_else(|| io::Error::other("missing worker test binary"))?;
    let modes = execution_modes(filters)?;
    let list = launch(
        Command::new(binary)
            .args(["--list", "--format", "terse", "--color", "never"])
            .args(filters),
        LIST_TIMEOUT,
    )
    .map_err(|error| io::Error::new(error.kind(), format!("list {binary}: {error}")))?;
    if !list.status.success() || over_limit(&list) {
        return Err(io::Error::other(format!(
            "list {binary} failed or exceeded the output limit: {}",
            preview(&list.stderr),
        )));
    }
    let label = Path::new(binary)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(binary);
    let names = std::str::from_utf8(&list.stdout).map_err(io::Error::other)?;
    let names = names
        .lines()
        .filter(|line| !line.is_empty())
        .map(|line| {
            line.strip_suffix(": test")
                .or_else(|| line.strip_suffix(": benchmark"))
                .ok_or_else(|| {
                    io::Error::other(format!("invalid test listing from {label}: {line}"))
                })
        })
        .collect::<io::Result<Vec<_>>>()?;
    writeln!(log, "running {} tests", names.len())?;
    let (mut passed, mut failed, mut ignored) = (0, 0, 0);
    for name in names {
        let timeout = deadline_for(label, name);
        let started = Instant::now();
        let output = launch(
            Command::new(binary)
                .args(["--exact", name, "--color", "never"])
                .args(&modes),
            timeout,
        );
        let case = report_case(log, label, name, timeout, started.elapsed(), output)?;
        writeln!(log, "test {name} ... {}", case.label())?;
        log.flush()?;
        match case {
            Case::Passed => passed += 1,
            Case::Failed => failed += 1,
            Case::Ignored => ignored += 1,
        }
    }
    let verdict = if failed == 0 { "ok" } else { "FAILED" };
    writeln!(log, "test result: {verdict}. {passed} passed; {failed} failed; {ignored} ignored; 0 measured; 0 filtered out")?;
    Ok(failed != 0)
}

/// Preserve case diagnostics without feeding their nested libtest rows to the replay readers.
fn report_case(
    log: &mut impl Write,
    binary: &str,
    name: &str,
    timeout: Duration,
    elapsed: Duration,
    output: io::Result<Output>,
) -> io::Result<Case> {
    let output = match output {
        Ok(output) => output,
        Err(error) if error.kind() == io::ErrorKind::TimedOut => {
            // Cargo's hint identifies the target for replay. A hashed filename is not a package ID.
            writeln!(
                log,
                "worker test timed out after {:.3}s: {binary}::{name} (deadline {timeout:?})",
                elapsed.as_secs_f64()
            )?;
            return Ok(Case::Failed);
        }
        Err(error) => {
            writeln!(log, "worker test could not run: {binary}::{name}: {error}")?;
            return Ok(Case::Failed);
        }
    };
    let oversized = over_limit(&output);
    if output.status.success() && !oversized {
        let stdout = String::from_utf8_lossy(&output.stdout);
        if let Some(summary) = stdout
            .lines()
            .rev()
            .find_map(|line| line.strip_prefix("test result: ok. "))
        {
            if summary.starts_with("1 passed; 0 failed; 0 ignored;") {
                return Ok(Case::Passed);
            }
            if summary.starts_with("0 passed; 0 failed; 1 ignored;") {
                return Ok(Case::Ignored);
            }
        }
    }
    if oversized {
        writeln!(
            log,
            "worker test exceeded the {OUTPUT_LIMIT}-byte output limit: {binary}::{name}"
        )?;
    } else {
        writeln!(
            log,
            "worker test failed or lacked a single-case result: {binary}::{name} ({})",
            output.status
        )?;
    }
    for (stream, bytes) in [("stdout", &output.stdout), ("stderr", &output.stderr)] {
        let text = if oversized {
            preview(bytes)
        } else {
            String::from_utf8_lossy(bytes)
        };
        for line in text.lines() {
            writeln!(log, "  | {stream}: {line}")?;
        }
    }
    Ok(Case::Failed)
}

/// Detect an overflow using the extra byte retained by the capture.
fn over_limit(output: &Output) -> bool {
    output.stdout.len() > OUTPUT_LIMIT || output.stderr.len() > OUTPUT_LIMIT
}

/// Keep the opening diagnostics from an oversized stream.
fn preview(bytes: &[u8]) -> std::borrow::Cow<'_, str> {
    String::from_utf8_lossy(&bytes[..bytes.len().min(PREVIEW)])
}

/// Capture a bounded prefix of each stream and terminate the test's process group at its deadline.
fn capture(command: &mut Command, timeout: Duration) -> io::Result<Output> {
    host_command::capture_with_output_prefix(
        command.stdin(Stdio::null()),
        timeout,
        OUTPUT_LIMIT + 1,
    )
}

#[cfg(test)]
#[path = "worker_test_binary_tests.rs"]
mod tests;
