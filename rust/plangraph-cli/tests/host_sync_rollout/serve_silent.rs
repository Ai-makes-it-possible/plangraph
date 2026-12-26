//! A spawner daemon that runs a replaced program and gives no readiness answer.
use super::restart::{run_without_setting, running_host};
use super::*;

const UNANSWERED: &str = "runs a deleted pg-spawnd and gives no readiness answer";
const COMMAND: &str = "systemctl --user restart pg-spawnd-serve.service";

/// A silent daemon of the installed spawner unit whose program a release has since replaced;
/// whatever starts afterwards answers.
fn silent_replaced_host(flags: &[String]) -> host::Host {
    let mut all = vec!["mute".to_owned()];
    all.extend_from_slice(flags);
    let host = running_host(&[(SPAWND, "pg-spawnd")], &all);
    fs::remove_file(host.path("mute")).unwrap();
    host.install("pg-spawnd");
    host
}

/// With the setting and no open run the daemon is restarted first and asked afterwards.
#[test]
fn spawnd_host_unit_a_silent_replaced_daemon_is_restarted_then_answers() {
    let host = silent_replaced_host(&[]);
    let previous = host.pid(SPAWND);
    let output = host.fixture.run();
    assert!(output.status.success(), "{output:?}");
    assert_ne!(host.pid(SPAWND), previous);
    host.assert_runs(SPAWND, "pg-spawnd");
    let log = text(&output.stdout);
    assert!(log.contains(&format!("RESTARTED {SPAWND}")), "{log}");
    assert!(not_live(&output).is_empty(), "{log}");
    assert!(host.findings("open").is_empty());
}

/// With an open run nothing is restarted and the finding names the cause and the command.
#[test]
fn spawnd_host_unit_a_silent_replaced_daemon_with_an_open_run_names_cause_and_command() {
    let host = silent_replaced_host(&[format!("busy-{SPAWND}")]);
    wait_for("the daemon's work", || {
        host.path(&format!("work-{SPAWND}")).exists()
    });
    let previous = host.pid(SPAWND);
    let output = host.fixture.run();
    assert_left(&host, &previous, &output, "it has an open run");
}

/// Without the setting nothing is restarted and the finding names the cause and the command.
#[test]
fn spawnd_host_unit_a_silent_replaced_daemon_without_the_setting_names_cause_and_command() {
    let host = silent_replaced_host(&[]);
    let previous = host.pid(SPAWND);
    let output = run_without_setting(&host);
    let held = "PLANGRAPH_RESTART_STALE_SERVICES=1 is not set";
    assert_left(&host, &previous, &output, held);
}

/// The sweep failed, left the daemon running and said why, what holds the restart and the command.
fn assert_left(host: &host::Host, previous: &str, output: &Output, held: &str) {
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert_eq!(host.pid(SPAWND), previous);
    assert!(alive(previous));
    let error = text(&output.stderr);
    for part in ["installed-not-live", UNANSWERED, held, COMMAND] {
        assert!(error.contains(part), "{part}: {error}");
    }
    assert_eq!(host.findings("open").len(), 1);
}
