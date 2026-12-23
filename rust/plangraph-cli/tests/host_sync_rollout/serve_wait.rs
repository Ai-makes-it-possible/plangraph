//! The one limit of a wait on the spawner: what is read inside it, and once at its end.
use super::*;
use std::time::{Duration, Instant};

/// Run once and fail when the run holds its lock past 150 s, well after the 120 s limit.
fn run_to_the_end(host: &Host) -> Option<i32> {
    let mut run = host.spawn_run(std::process::Stdio::null());
    let started = Instant::now();
    loop {
        if let Some(status) = run.try_wait().unwrap() {
            return status.code();
        }
        if started.elapsed() >= Duration::from_secs(150) {
            let _ = run.kill();
            let _ = run.wait();
            panic!("the run passed the limit");
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// A daemon that is ready one second before the limit, after a slow query, is taken.
#[test]
fn spawnd_host_unit_reads_once_more_at_the_end_of_the_limit() {
    let host = releasing_host(&[]);
    let previous = host.pid(SPAWND);
    host.touch("late-ready");
    assert_eq!(run_to_the_end(&host), Some(0));
    assert_switched(&host, &previous);
}

/// A start that never ends is not waited for: the limit ends the wait and the way back starts.
#[test]
fn spawnd_host_unit_a_start_that_never_ends_stops_at_the_limit() {
    let host = releasing_host(&[]);
    host.touch("start-hangs");
    assert_eq!(run_to_the_end(&host), Some(1));
    assert_restored(&host);
}

/// Queries that hang after a good start get what is left of the limit, not a fresh time each.
#[test]
fn spawnd_host_unit_slow_queries_after_the_start_share_the_limit() {
    let host = releasing_host(&[]);
    host.touch("hang-pid");
    assert_eq!(run_to_the_end(&host), Some(1));
    assert_restored(&host);
}
