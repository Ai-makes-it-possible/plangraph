//! A switch that an earlier run left open.
use super::host::alive;
use super::*;
use std::time::{Duration, Instant};

fn commands(host: &Host) -> String {
    fs::read_to_string(host.path("commands")).unwrap()
}

/// A run killed between the stop and the start is finished by the next one.
#[test]
fn spawnd_host_unit_finishes_a_switch_cut_short() {
    let host = releasing_host(&[]);
    let previous = host.pid(SPAWND);
    host.touch("kill-at-start");
    let killed = host.fixture.run();
    assert_eq!(killed.status.code(), None, "{killed:?}");
    assert!(!alive(&previous));
    assert!(!host.transient(SPAWND).exists());
    let next = host.fixture.run();
    assert!(next.status.success(), "{next:?}");
    assert_switched(&host, &previous);
}

/// A switch cut short is finished on a host that has not opted in to restarts any more.
#[test]
fn spawnd_host_unit_finishes_a_switch_after_the_setting_is_withdrawn() {
    let host = releasing_host(&[]);
    let previous = host.pid(SPAWND);
    host.touch("kill-at-start");
    let killed = host.fixture.run();
    assert_eq!(killed.status.code(), None, "{killed:?}");
    assert!(record(&host).exists());
    let config = host.fixture.config.to_str().unwrap();
    let next = host
        .fixture
        .command_with(&[], &["host-sync", "run", config]);
    assert!(next.status.success(), "{next:?}");
    assert_switched(&host, &previous);
}

/// A run killed after the start, before any answer, keeps the way back for the next one.
#[test]
fn spawnd_host_unit_keeps_the_way_back_until_the_daemon_answers() {
    let host = releasing_host(&[]);
    host.touch("mute");
    host.touch("kill-after-start");
    let killed = host.fixture.run();
    assert_eq!(killed.status.code(), None, "{killed:?}");
    assert!(record(&host).exists());
    // The switch tried again after the way back fails at once.
    host.touch("fail-start");
    let next = host.fixture.run();
    assert_eq!(next.status.code(), Some(1), "{next:?}");
    assert_restored(&host);
}

/// A run killed while its stop is still under way: the next one waits for the stop and brings
/// the previous daemon back before it switches, without ending the seats.
#[test]
fn spawnd_host_unit_waits_for_a_stop_under_way() {
    let host = releasing_host(&[]);
    let previous = host.pid(SPAWND);
    host.touch("kill-during-stop");
    let killed = host.fixture.run();
    assert_eq!(killed.status.code(), None, "{killed:?}");
    assert!(alive(&previous));
    let next = host.fixture.run();
    assert!(next.status.success(), "{next:?}");
    assert_switched(&host, &previous);
    assert!(alive(&seat(&host)), "the seat run");
    // The saved daemon ran between the stop and the switch.
    assert_eq!(ran(&host), "previous\nprevious\ninstalled\n");
}

/// A start that an earlier run queued is not cancelled: once it ends, the installed daemon stays
/// if it answers ready.
#[test]
fn spawnd_host_unit_waits_for_a_start_under_way() {
    let host = releasing_host(&[]);
    host.touch("kill-while-starting");
    let killed = host.fixture.run();
    assert_eq!(killed.status.code(), None, "{killed:?}");
    let before = commands(&host).len();
    let next = host.fixture.run();
    assert!(next.status.success(), "{next:?}");
    let since = &commands(&host)[before..];
    assert!(!since.contains("--user stop"), "{since}");
    assert_managed(&host);
    assert!(!record(&host).exists());
    assert_eq!(ran(&host), "previous\ninstalled\n");
}

/// A queued start whose daemon then answers unready is undone.
#[test]
fn spawnd_host_unit_goes_back_after_a_start_that_is_not_ready() {
    let host = releasing_host(&[]);
    host.touch("kill-while-starting");
    let killed = host.fixture.run();
    assert_eq!(killed.status.code(), None, "{killed:?}");
    let unready = receipt("unready", "pg-spawnd 0.1.0", "ok", "missing");
    fs::write(host.path("ready-reply"), unready).unwrap();
    let next = host.fixture.run();
    assert_eq!(next.status.code(), Some(1), "{next:?}");
    assert!(
        text(&next.stderr).contains("the previous daemon runs again"),
        "{next:?}"
    );
    assert_eq!(ran(&host), "previous\ninstalled\nprevious\ninstalled\n");
}

/// A manager that never answers is asked within one limit; then the way back starts.
#[test]
fn spawnd_host_unit_goes_back_when_the_manager_never_answers() {
    let host = releasing_host(&[]);
    host.touch("kill-at-start");
    let killed = host.fixture.run();
    assert_eq!(killed.status.code(), None, "{killed:?}");
    host.touch("hang-show");
    let before = commands(&host).len();
    let started = Instant::now();
    let mut run = host.spawn_run(std::process::Stdio::null());
    let wanted = format!("--user start {SPAWND}");
    while !commands(&host)[before..].contains(&wanted) {
        if started.elapsed() >= Duration::from_secs(150) {
            let _ = run.kill();
            panic!("no way back");
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    let ending = Instant::now();
    while run.try_wait().unwrap().is_none() {
        assert!(ending.elapsed() < Duration::from_secs(20), "the run hangs");
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(run.wait().unwrap().success());
    assert_eq!(ran(&host), "previous\nprevious\ninstalled\n");
}

/// A stop that ends between the two queries still counts: the previous daemon comes back.
#[test]
fn spawnd_host_unit_restores_after_a_stop_that_ended_between_queries() {
    let host = releasing_host(&[]);
    let previous = host.pid(SPAWND);
    host.touch("kill-during-stop");
    let killed = host.fixture.run();
    assert_eq!(killed.status.code(), None, "{killed:?}");
    host.touch("job-ends");
    let next = host.fixture.run();
    assert!(next.status.success(), "{next:?}");
    assert_switched(&host, &previous);
    assert!(alive(&seat(&host)), "the seat run");
    assert_eq!(ran(&host), "previous\nprevious\ninstalled\n");
}

/// A start that ends between the two queries is asked for readiness, and unready is undone.
#[test]
fn spawnd_host_unit_asks_a_start_that_ended_between_queries() {
    let host = releasing_host(&[]);
    host.touch("kill-while-starting");
    let killed = host.fixture.run();
    assert_eq!(killed.status.code(), None, "{killed:?}");
    let unready = receipt("unready", "pg-spawnd 0.1.0", "ok", "missing");
    fs::write(host.path("ready-reply"), unready).unwrap();
    host.touch("job-ends");
    let next = host.fixture.run();
    assert_eq!(next.status.code(), Some(1), "{next:?}");
    assert!(
        text(&next.stderr).contains("the previous daemon runs again"),
        "{next:?}"
    );
    assert_eq!(ran(&host), "previous\ninstalled\nprevious\ninstalled\n");
}

/// A restart shown while it stops, and over before the jobs are listed, keeps a ready daemon.
#[test]
fn spawnd_host_unit_keeps_a_ready_restart_that_ended_between_queries() {
    let host = releasing_host(&[]);
    host.touch("kill-while-starting");
    let killed = host.fixture.run();
    assert_eq!(killed.status.code(), None, "{killed:?}");
    host.touch("job-ends");
    host.touch("restart-ends");
    let next = host.fixture.run();
    assert!(next.status.success(), "{next:?}");
    assert_managed(&host);
    assert!(!record(&host).exists());
    assert_eq!(ran(&host), "previous\ninstalled\n");
}
