//! Cargo runner for standalone worker test binaries in affected CI.
use pg_worker_core::host_command;
use std::{
    io,
    path::Path,
    process::{Command, Stdio},
    time::Duration,
};

pub(super) const ACTION: &str = "worker-test-binary";
const TEST_TIMEOUT: Duration = Duration::from_secs(180);

/// Run the tests selected by Cargo with an independent deadline for each test.
pub(in super::super) fn run(args: &[String]) -> Result<bool, String> {
    run_with_timeout(args, TEST_TIMEOUT, capture).map_err(|error| error.to_string())
}

/// List matching libtest cases in Cargo's working directory and environment.
fn run_with_timeout(
    args: &[String],
    timeout: Duration,
    mut launch: impl FnMut(&mut Command, Duration) -> io::Result<std::process::Output>,
) -> io::Result<bool> {
    let (binary, filters) = args
        .split_first()
        .ok_or_else(|| io::Error::other("missing worker test binary"))?;
    let list = launch(
        Command::new(binary)
            .args(["--list", "--format", "terse"])
            .args(filters),
        timeout,
    )
    .map_err(|error| io::Error::new(error.kind(), format!("list {binary}: {error}")))?;
    if !list.status.success() {
        return Err(io::Error::other(format!(
            "list {binary}: {}",
            String::from_utf8_lossy(&list.stderr)
        )));
    }
    let names = std::str::from_utf8(&list.stdout).map_err(io::Error::other)?;
    let label = Path::new(binary)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(binary);
    let mut failed = false;
    for line in names.lines().filter(|line| !line.is_empty()) {
        let name = line
            .strip_suffix(": test")
            .or_else(|| line.strip_suffix(": benchmark"))
            .ok_or_else(|| {
                io::Error::other(format!("invalid test listing from {label}: {line}"))
            })?;
        let id = format!("{label}::{name}");
        match launch(Command::new(binary).args(["--exact", name]), timeout) {
            Ok(output) => {
                failed |= !output.status.success();
                println!("{id}:");
                print!("{}", String::from_utf8_lossy(&output.stdout));
                eprint!("{}", String::from_utf8_lossy(&output.stderr));
            }
            Err(error) if error.kind() == io::ErrorKind::TimedOut => {
                failed = true;
                // Use the timeout row that the CI log reader already recognizes.
                eprintln!("TIMEOUT [ {}s] {label} {name}", timeout.as_secs());
            }
            Err(error) => return Err(io::Error::new(error.kind(), format!("{id}: {error}"))),
        }
    }
    Ok(failed)
}

/// Capture completed output and terminate the test's process group at its deadline.
fn capture(command: &mut Command, timeout: Duration) -> io::Result<std::process::Output> {
    host_command::capture_with_environment(command.stdin(Stdio::null()), timeout)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROBE: &str = "PG_AFFECTED_WORKER_TIMEOUT_PROBE";

    /// A stuck libtest case terminates, and its selected sibling gets a fresh deadline.
    #[test]
    fn worker_test_binary_times_out_one_case_and_runs_its_sibling() {
        let fixture = tempfile::tempdir().unwrap();
        let binary = std::env::current_exe()
            .unwrap()
            .into_os_string()
            .into_string()
            .unwrap();
        let selection = [binary, "worker_timeout_case_".into()];
        let failed = run_with_timeout(&selection, Duration::from_secs(2), |command, timeout| {
            capture(command.env(PROBE, fixture.path()), timeout)
        })
        .unwrap();
        assert!(failed);
        assert!(fixture.path().join("started").is_file());
        assert!(fixture.path().join("sibling").is_file());
    }

    /// The timeout probe waits only in a subprocess explicitly configured by its parent.
    #[test]
    fn worker_timeout_case_a_waits() {
        if let Some(root) = std::env::var_os(PROBE) {
            std::fs::write(Path::new(&root).join("started"), []).unwrap();
            std::thread::sleep(Duration::from_secs(15));
        }
    }

    /// The runner executes this case after the earlier case expires.
    #[test]
    fn worker_timeout_case_b_finishes() {
        if let Some(root) = std::env::var_os(PROBE) {
            std::fs::write(Path::new(&root).join("sibling"), []).unwrap();
        }
    }
}
