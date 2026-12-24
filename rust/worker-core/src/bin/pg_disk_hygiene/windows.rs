//! Windows maintenance of registered disposable work copies.
use std::{io, path::PathBuf};

/// Require fresh working-directory evidence within the removal budget.
#[cfg(all(windows, target_arch = "x86_64"))]
fn can_remove(path: &std::path::Path, deadline: std::time::Instant) -> io::Result<bool> {
    let busy = pg_worker_core::orphan_keepalives::checkout_in_use(path, deadline)?;
    if std::time::Instant::now() >= deadline {
        return Err(io::ErrorKind::TimedOut.into());
    }
    Ok(!busy)
}

/// Keep checkouts when this target cannot observe Windows process parameters.
#[cfg(all(windows, not(target_arch = "x86_64")))]
fn can_remove(_: &std::path::Path, _: std::time::Instant) -> io::Result<bool> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "Windows process working-directory inventory unavailable on this architecture",
    ))
}

/// Read the Windows maintenance options.
fn options(args: &[String]) -> io::Result<(bool, Option<PathBuf>)> {
    let (mut apply, mut dry_run, mut state) = (false, false, None);
    let mut args = args.iter();
    while let Some(flag) = args.next() {
        match flag.as_str() {
            "--apply" => apply = true,
            "--dry-run" => dry_run = true,
            "--state" => {
                let path = args
                    .next()
                    .filter(|path| !path.is_empty() && !path.starts_with("--"))
                    .ok_or_else(|| io::Error::other("missing --state path"))?;
                state = Some(PathBuf::from(path));
            }
            _ => return Err(io::Error::other("unknown option")),
        }
    }
    if apply && dry_run {
        return Err(io::Error::other("conflicting --apply --dry-run"));
    }
    Ok((apply, state))
}

/// Run the Windows journaled work-copy reaper.
#[cfg(windows)]
pub(super) fn run() -> io::Result<()> {
    use pg_worker_core::{cleanup_policy, disk_hygiene::HygieneReport, disk_runtime, work_copies};
    use std::time::{SystemTime, UNIX_EPOCH};
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(25);
    let started = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?;
    let (apply, state) = options(&std::env::args().skip(1).collect::<Vec<_>>())?;
    let state = state.map_or_else(cleanup_policy::site_state, Ok)?;
    let mut report = HygieneReport::new(started, !apply);
    match work_copies::reap_disposable(
        Some(&state),
        deadline,
        apply,
        |path| can_remove(path, deadline),
        &|| true,
        |_, _| {},
    ) {
        Ok(summary) => report.summary = summary,
        Err(error) => {
            report.summary.alarm = true;
            report.summary.error = Some(error.to_string());
        }
    }
    report.budget_exhausted = report.summary.budget_exhausted;
    report.keep_timed_out();
    let bytes = disk_runtime::write_hygiene_report(&state, &report.report_json()?)?;
    println!("{}", disk_runtime::hygiene_summary(&state, &bytes)?);
    report
        .summary
        .error
        .map_or(Ok(()), |error| Err(io::Error::other(error)))
}

/// A running process with a nested Windows cwd keeps the checkout ineligible.
#[cfg(all(test, windows, target_arch = "x86_64"))]
#[test]
fn windows_hygiene_keeps_a_process_working_directory() {
    const CHILD: &str = "PLANGRAPH_TEST_HYGIENE_CWD_CHILD";
    if std::env::var_os(CHILD).is_some() {
        let cwd = std::env::current_dir().unwrap();
        let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
        assert!(!can_remove(cwd.parent().unwrap(), end).unwrap());
        return;
    }
    let checkout = tempfile::tempdir().unwrap();
    let nested = checkout.path().join("nested");
    std::fs::create_dir(&nested).unwrap();
    let result = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "windows_hygiene::windows_hygiene_keeps_a_process_working_directory",
        ])
        .env(CHILD, "1")
        .current_dir(nested)
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    assert!(String::from_utf8_lossy(&result.stdout).contains("1 passed"));
}

/// Explicit state is retained and unknown or contradictory options refuse maintenance.
#[test]
fn alpha_regression_windows_hygiene_validates_the_requested_state() {
    let parse =
        |args: &[&str]| options(&args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>());
    assert_eq!(
        parse(&["--apply", "--state", "fixture-state"]).unwrap(),
        (true, Some("fixture-state".into()))
    );
    for args in [&["--unknown"][..], &["--state"], &["--apply", "--dry-run"]] {
        assert!(parse(args).is_err(), "{args:?}");
    }
}

/// An inventory that runs out of time is told apart from a busy checkout.
#[cfg(all(test, windows, target_arch = "x86_64"))]
#[test]
fn windows_hygiene_names_an_expired_process_inventory() {
    let checkout = tempfile::tempdir().unwrap();
    let expired = can_remove(checkout.path(), std::time::Instant::now());
    assert_eq!(expired.unwrap_err().kind(), io::ErrorKind::TimedOut);
}
