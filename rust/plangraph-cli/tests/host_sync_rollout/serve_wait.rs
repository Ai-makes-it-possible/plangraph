//! The one limit of a wait on the spawner: what is read inside it, and once at its end.
use super::*;
use std::time::{Duration, Instant};

/// Run once and fail when the run holds its lock past 150 s, well after the 120 s limit. Also
/// says how long after the start order the way back made its first change.
fn run_to_the_end(host: &Host) -> (Option<i32>, Option<Duration>) {
    let order = format!("--user start --no-block {SPAWND}\n");
    let mut run = host.spawn_run(std::process::Stdio::null());
    let started = Instant::now();
    let (mut ordered, mut restoring) = (None, None);
    loop {
        let commands = fs::read_to_string(host.path("commands")).unwrap_or_default();
        if let Some((_, after)) = commands.split_once(&order) {
            let at: &mut Instant = ordered.get_or_insert_with(Instant::now);
            if after.contains("--user daemon-reload\n") {
                restoring.get_or_insert(at.elapsed());
            }
        }
        if let Some(status) = run.try_wait().unwrap() {
            return (status.code(), restoring);
        }
        if started.elapsed() >= Duration::from_secs(150) {
            let _ = run.kill();
            let _ = run.wait();
            panic!("the run passed the limit");
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// A daemon that only a reading after the limit can see is taken by the one made there.
#[test]
fn spawnd_host_unit_reads_once_more_at_the_end_of_the_limit() {
    let host = releasing_host(&[]);
    let previous = host.pid(SPAWND);
    host.touch("late-ready");
    assert_eq!(run_to_the_end(&host).0, Some(0));
    assert_switched(&host, &previous);
}

/// A start that never ends is not waited for: the limit ends the wait and the way back starts.
#[test]
fn spawnd_host_unit_a_start_that_never_ends_stops_at_the_limit() {
    let host = releasing_host(&[]);
    host.touch("start-hangs");
    assert_eq!(run_to_the_end(&host).0, Some(1));
    assert_restored(&host);
}

/// A start order that never returns ends inside the limit and the previous daemon comes back.
#[test]
fn spawnd_host_unit_a_start_order_that_never_returns_stops_at_the_limit() {
    let host = releasing_host(&[]);
    host.touch("order-hangs");
    assert_eq!(run_to_the_end(&host).0, Some(1));
    assert_restored(&host);
}

/// A reload that never returns while a switch is finished ends inside the limit and goes back.
#[test]
fn spawnd_host_unit_a_reload_that_never_returns_stops_at_the_limit() {
    let host = releasing_host(&[]);
    host.touch("kill-at-start");
    assert_eq!(host.fixture.run().status.code(), None);
    // The run was cut short before it removed its drop-in.
    let folder = host.unit_file(&format!("{SPAWND}.d"));
    fs::create_dir_all(&folder).unwrap();
    let conf = folder.join("10-plangraph-handover.conf");
    fs::write(conf, "[Service]\nKillMode=process\n").unwrap();
    host.touch("reload-hangs");
    assert_eq!(run_to_the_end(&host).0, Some(1));
    assert_eq!(ran(&host), "previous\nprevious\ninstalled\n");
}

/// Queries that hang after a good start get what is left of the limit, not a fresh time each:
/// the way back begins within the limit, the last reading and a margin of 5 s.
#[test]
fn spawnd_host_unit_slow_queries_after_the_start_share_the_limit() {
    let host = releasing_host(&[]);
    host.touch("hang-pid");
    let (code, restoring) = run_to_the_end(&host);
    assert_eq!(code, Some(1));
    let restoring = restoring.expect("a way back");
    assert!(restoring <= Duration::from_secs(130), "{restoring:?}");
    assert_restored(&host);
}
