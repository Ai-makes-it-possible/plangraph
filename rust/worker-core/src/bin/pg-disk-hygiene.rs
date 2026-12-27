#[cfg(target_os = "linux")]
use pg_worker_core::{
    cargo_build_target,
    disk_hygiene::{Budget, HygieneReport},
    disk_runtime, hygiene_watchdog, sweep_facts, work_disks,
};
#[cfg(target_os = "linux")]
use std::{
    env, io,
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[cfg(target_os = "linux")]
#[path = "pg_disk_hygiene/transient_units.rs"]
mod transient_units;

#[cfg(target_os = "linux")]
#[path = "pg_disk_hygiene/copies.rs"]
mod copies;

#[cfg(target_os = "linux")]
#[path = "pg_disk_hygiene/pressure.rs"]
mod pressure;

#[cfg(any(windows, test))]
#[path = "pg_disk_hygiene/windows.rs"]
mod windows_hygiene;

#[cfg(windows)]
use windows_hygiene::run;

#[cfg(target_os = "linux")]
#[path = "pg_disk_hygiene/linux_pass.rs"]
mod linux_pass;
#[cfg(target_os = "linux")]
use linux_pass::execute_with;
#[cfg(target_os = "linux")]
#[path = "pg_disk_hygiene/release.rs"]
mod release;
#[cfg(all(test, target_os = "linux"))]
use pg_worker_core::{
    cargo_build_target::BuildRoot,
    disk_hygiene::{self, HygieneInventory},
};

#[cfg(target_os = "linux")]
/// Run cleanup with site process evidence, recording a writer settings fault in the outcome.
fn execute(
    args: &[String],
    state: &Path,
    budget: &Budget<'_>,
    started: Duration,
) -> io::Result<HygieneReport> {
    let home = env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("HOME unset"))?;
    let units = sweep_facts::systemd_user_dir()?;
    let (writer_roots, settings_error) =
        pg_worker_core::automatic_reap::hand_writer_roots_for_pass();
    let result = execute_with(
        args,
        release::ReleasePolicy::configured(),
        state,
        &home,
        &units,
        work_disks::configured_mounts(),
        (&writer_roots, settings_error.is_none()),
        budget,
        started,
        disk_runtime::hygiene_cleanup_references,
        disk_runtime::disk_space,
        || {
            let temp = env::temp_dir();
            let tmp = Path::new("/tmp");
            let scratch = std::iter::once(temp.as_path())
                .chain((temp != tmp).then_some(tmp))
                .map(Path::to_path_buf)
                .collect();
            let shm = Some(PathBuf::from("/dev/shm"));
            Ok((
                scratch,
                pg_worker_core::cargo_cache::shared_cache_roots()?,
                shm,
            ))
        },
        cargo_build_target::inventory(),
    );
    let Some(error) = settings_error else {
        return result;
    };
    match result {
        Ok(mut report) => {
            if let Some(other) = report.summary.error.replace(error.to_string()) {
                report.summary.skipped.push(other);
            }
            report.summary.alarm = true;
            Ok(report)
        }
        Err(pass_error) => {
            eprintln!("disk hygiene: {pass_error}");
            Err(error)
        }
    }
}

#[cfg(target_os = "linux")]
/// Dispatch process cleanup independently of any filesystem apply arguments.
fn run() -> io::Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "--reap-ended-processes") {
        if args.as_slice() != ["--reap-ended-processes"] {
            return Err(io::Error::other(
                "--reap-ended-processes accepts no additional arguments",
            ));
        }
        return pg_worker_core::ended_run_processes::run(|row| {
            println!("ended-run-process-reap {row}")
        });
    }
    if env::args().skip(1).eq(["--sample-pressure".to_owned()]) {
        return pressure::tick();
    }
    let mut budget = Budget::new(Instant::now(), &Instant::now);
    let (pass_for, grace) = hygiene_watchdog::times(budget.pass_for);
    budget.pass_for = pass_for;
    let started = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?;
    // Resolve the report destination before parsing/collecting any fallible facts.
    let state = args
        .windows(2)
        .rfind(|a| a[0] == "--state")
        .filter(|a| !a[1].is_empty())
        .map(|a| PathBuf::from(&a[1]))
        .or_else(|| pg_worker_core::cleanup_policy::site_state().ok())
        .ok_or_else(|| io::Error::other("HOME or --state required to write report"))?;
    let apply = args.iter().any(|arg| arg == "--apply")
        && release::ReleasePolicy::configured()
            .permits_delete(&state)
            .unwrap_or(false);
    // Only the unit's own applying run is stopped from outside: no preview, no run by hand.
    if apply && hygiene_watchdog::started_by_unit() {
        let end = budget.start + budget.pass_for;
        hygiene_watchdog::watch(state.clone(), started, end, grace);
    }
    let mut report = execute(&args, &state, &budget, started).unwrap_or_else(|error| {
        let mut report = HygieneReport::new(started, !apply);
        report.summary.alarm = true;
        report.summary.error = Some(error.to_string());
        report
    });
    hygiene_watchdog::stage("transient_units");
    transient_units::cleanup(&mut report.summary, budget.start + budget.pass_for);
    hygiene_watchdog::stage("report");
    hygiene_watchdog::begin_report();
    let (bytes, queued) =
        report.persist(&state, pg_worker_core::host_link::disk_hygiene_alert_host);
    if let Err(error) = &queued {
        eprintln!("ALERT disk hygiene enqueue failed: {error}");
    }
    println!("{}", disk_runtime::hygiene_summary(&state, &bytes?)?);
    queued?;
    if report.summary.error.is_none() {
        if let Some(fault) = &report.process_reader {
            eprintln!("ALERT disk hygiene: {fault}");
        }
    }
    report
        .summary
        .error
        .map_or(Ok(()), |error| Err(io::Error::other(error)))
}
fn main() -> std::process::ExitCode {
    #[cfg(not(any(target_os = "linux", windows)))]
    fn run() -> std::io::Result<()> {
        Err(std::io::Error::other("disk hygiene requires Linux"))
    }
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("ALERT disk hygiene: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
#[path = "pg_disk_hygiene/tests.rs"]
mod pressure_tests;

#[cfg(all(test, target_os = "linux"))]
#[path = "pg_disk_hygiene/protection_tests.rs"]
mod protection_tests;

#[cfg(all(test, target_os = "linux"))]
#[path = "pg_disk_hygiene/review_cache_tests.rs"]
mod review_cache_tests;

#[cfg(all(test, target_os = "linux"))]
#[path = "pg_disk_hygiene/hand_writer_tests.rs"]
mod hand_writer_tests;
#[cfg(all(test, target_os = "linux"))]
#[path = "pg_disk_hygiene/linux_pass_tests.rs"]
mod tests;

#[cfg(all(test, target_os = "linux"))]
#[path = "pg_disk_hygiene/release_tests.rs"]
mod release_tests;

#[cfg(all(test, target_os = "linux"))]
#[path = "pg_disk_hygiene/scan_budget_tests.rs"]
mod scan_budget_tests;

#[cfg(all(test, target_os = "linux"))]
#[path = "pg_disk_hygiene/run_folder_tests.rs"]
mod run_folder_tests;
