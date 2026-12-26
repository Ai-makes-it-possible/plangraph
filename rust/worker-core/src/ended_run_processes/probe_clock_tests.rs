//! The clock difference a probe process start may show against its probe folder, at fixed times.
use super::probe_tests::{policy, table};
use super::*;
use processes::Snapshot;

/// The fixture processes, started at exactly 1020 s by a kernel with ticks of 10 ms.
fn ticked() -> Snapshot {
    let mut table = table();
    table.ticks_per_second = 100;
    table.uptime_ticks = 100_000;
    for process in table.processes.values_mut() {
        process.stat.start = 2000;
    }
    table
}

/// The verdict on the fixture group when its folder was made at `born`.
fn verdict(born: f64) -> Result<(), String> {
    let mut policy = policy(true);
    policy.probes[0].born = born;
    ownership::select(&policy, &ticked(), &[], 30)
        .map(|_| ())
        .map_err(|reason| reason.to_string())
}

/// The boot time has whole seconds and a start has whole ticks, so a computed start can lie up to
/// 1.01 s before the folder although the process started after it.
#[test]
fn a_start_within_the_clock_difference_is_accepted() {
    for born in [1020.0, 1021.0, 1021.009] {
        assert_eq!(verdict(born), Ok(()), "born {born}");
    }
}

#[test]
fn a_start_outside_the_clock_difference_stays_protected_and_names_both_times() {
    assert_eq!(
        verdict(1021.011).unwrap_err(),
        "probe process start time does not match its probe folder: started 1020.000, \
         folder born 1021.011, difference -1.011 s"
    );
    // Later than the minimum age (2 s) after the folder was made.
    let policy = policy(true);
    let late = 1020.0 - policy.min_age as f64 - 0.011;
    assert!(verdict(late).unwrap_err().contains("difference +"));
}
