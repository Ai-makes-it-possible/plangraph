//! What host sync installs is what runs: the spawner unit and the restart of replaced services.
use super::*;

#[path = "serve_host.rs"]
mod host;
#[path = "serve_restart.rs"]
mod restart;
use host::{alive, wait_for, Host};

const SPAWND: &str = "pg-spawnd-serve.service";
const KEEPER: &str = "plangraph-keeper.service";
const IDLE: &str = "plangraph-state-shadow@idle.service";
const BUSY: &str = "plangraph-state-shadow@busy.service";

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn not_live(output: &Output) -> Vec<String> {
    text(&output.stdout)
        .lines()
        .filter_map(|line| line.strip_prefix("installed, not live: "))
        .map(|line| line.split(' ').next().unwrap().to_owned())
        .collect()
}

/// The program that runs before the release: unlike the one the release installs.
fn previous_program(host: &Host) -> Vec<u8> {
    let mut program = fs::read(&host.daemon).unwrap();
    program.extend_from_slice(b"the previous release");
    program
}

/// A complete receipt, with the checks `binary` and `codex` as given.
fn receipt(status: &str, version: &str, binary: &str, codex: &str) -> String {
    format!(
        r#"{{"status":"{status}","version":"{version}","checks":{{"binary":"{binary}","state":"ok","adapter":"ok","claude":"ok","codex":"{codex}","agy":"ok","opencode":"ok","gateway":"ok"}}}}"#
    )
}

/// A release that ships the spawner unit, with the old daemon running hand-started and a seat.
fn releasing_host(flags: &[&str]) -> Host {
    let mut host = Host::new();
    let fixture = &mut host.fixture;
    Fixture::git_at(&fixture.repo, &["merge", "--ff-only", &fixture.tip]);
    let manifest = include_str!("../../../../deploy/manifest.toml");
    let (_, row) = manifest
        .split_once("\nname = \"pg-spawnd-serve\"\n")
        .expect("manifest ships the daemon unit");
    let row = row.split("\n[[").next().unwrap();
    fs::write(
        fixture.repo.join("deploy/manifest.toml"),
        format!(
            "[[unit]]\nname = \"pg-spawnd-serve\"\n{row}\n[[binary]]\npackage = \"pg-spawnd\"\nbin = \"pg-spawnd\"\nhosts = [\"all\"]\nfirst_run = \"fixture\"\n"
        ),
    )
    .unwrap();
    fs::write(
        fixture.repo.join("deploy/systemd").join(SPAWND),
        include_str!("../../../../deploy/systemd/pg-spawnd-serve.service"),
    )
    .unwrap();
    Fixture::git_at(&fixture.repo, &["add", "deploy"]);
    Fixture::git_at(
        &fixture.repo,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "-qm",
            "daemon unit",
        ],
    );
    fixture.tip = Fixture::git_at(&fixture.repo, &["rev-parse", "HEAD"]);
    Fixture::git_at(
        &fixture.temp.path().join("origin"),
        &["fetch", "../repo", "main:main"],
    );
    Fixture::git_at(&fixture.repo, &["reset", "--keep", &fixture.base]);
    write_executable(
        fixture.tools.join("cargo"),
        format!(
            r#"#!/bin/sh
set -eu
if [ "$1" = metadata ]; then
  printf '{{"packages":[{{"name":"pg-spawnd","metadata":{{"plangraph":{{"host-binaries":["pg-spawnd"]}}}},"targets":[{{"name":"pg-spawnd","kind":["bin"]}}]}}]}}\n'
else
  echo built >> "$HOME/builds"
  /usr/bin/mkdir -p "$CARGO_TARGET_DIR/release"
  /usr/bin/cp '{}' "$CARGO_TARGET_DIR/release/pg-spawnd"
fi
"#,
            host.daemon.display()
        ),
    );
    host.fixture.checks(Some("success"));
    let old = host.path(".local/bin/pg-spawnd");
    write_executable(old, previous_program(&host));
    // Hand-started: the definition ends its whole control group on stop, and its one extra
    // argument tells which definition a daemon runs.
    let program = host.path(".local/bin/pg-spawnd");
    let definition = format!(
        "[Service]\nExecStart={} serve --hand-started\n",
        program.display()
    );
    fs::write(host.transient(SPAWND), definition).unwrap();
    for flag in flags.iter().chain(&["seat"]) {
        host.touch(&format!("{flag}-{SPAWND}"));
    }
    host.start(SPAWND);
    host
}

/// The seat run of the hand-started daemon, the first one recorded.
fn seat(host: &Host) -> String {
    let group = fs::read_to_string(host.path(&format!("units/{SPAWND}.cgroup"))).unwrap();
    group.lines().next().unwrap().to_owned()
}

fn record(host: &Host) -> PathBuf {
    host.path(".local/state/plangraph/spawnd-handover.json")
}

/// The installed definition runs the installed program.
fn assert_managed(host: &Host) {
    assert!(!host.transient(SPAWND).exists());
    host.assert_runs(SPAWND, "pg-spawnd");
    let program = host.path(".local/bin/pg-spawnd");
    assert_eq!(host.argv(SPAWND), [program.to_str().unwrap(), "serve"]);
}

fn assert_switched(host: &Host, previous: &str) {
    assert!(!alive(previous), "the hand-started daemon");
    assert_managed(host);
    assert!(host.wants(SPAWND).is_symlink());
    assert!(!host.unit_file(&format!("{SPAWND}.d")).exists());
    assert!(!record(host).exists());
}

/// The previous daemon runs its own definition again, from the program kept before the switch.
fn assert_restored(host: &Host) {
    assert!(host.transient(SPAWND).exists());
    wait_for("the previous daemon", || {
        host.path(&format!("up-{SPAWND}")).exists()
    });
    let kept = host.path(".local/state/plangraph/spawnd-previous");
    assert_eq!(
        host.argv(SPAWND),
        [kept.to_str().unwrap(), "serve", "--hand-started"]
    );
    let running = fs::read(format!("/proc/{}/exe", host.pid(SPAWND))).unwrap();
    assert!(running == previous_program(host), "the old program");
    assert!(alive(&seat(host)), "the seat run");
    assert!(!record(host).exists());
}

/// A release replaces the hand-started daemon without a manual step, keeps its seat run and proves
/// readiness. Nothing is stopped before the installed unit is enabled and reloaded.
#[test]
fn spawnd_host_unit_rollout_checks_ready() {
    let host = releasing_host(&[]);
    let previous = host.pid(SPAWND);
    let output = host.fixture.run();
    assert!(output.status.success(), "{output:?}");
    let unit = fs::read_to_string(host.unit_file(SPAWND)).unwrap();
    for line in [
        "ExecStart=%h/.local/bin/pg-spawnd serve",
        "KillMode=process",
    ] {
        assert!(unit.lines().any(|found| found == line), "{line}: {unit}");
    }
    assert_switched(&host, &previous);
    assert!(alive(&seat(&host)), "the seat run");
    let commands = fs::read_to_string(host.path("commands")).unwrap();
    let at = |wanted: &str| commands.lines().position(|line| line.starts_with(wanted));
    let enabled = at(&format!(
        "--user enable {}",
        host.unit_file(SPAWND).display()
    ))
    .unwrap();
    let stopped = at(&format!("--user stop {SPAWND}")).unwrap();
    assert!(enabled < stopped, "{commands}");
    let log = text(&output.stdout);
    let receipt = format!("RELEASE UNIT {SPAWND} host=first version=pg-spawnd 0.1.0");
    assert!(log.contains(&receipt), "{log}");
}

/// A running daemon that cannot launch, or is another version, fails the run and stays in place.
/// Its one finding and the way back stay until a ready run closes them.
#[test]
fn spawnd_host_unit_rollout_rejects_an_unready_daemon() {
    for reply in [
        receipt("unready", "pg-spawnd 0.1.0", "ok", "missing"),
        receipt("ready", "pg-spawnd 0.0.9", "ok", "ok"),
    ] {
        let host = releasing_host(&[]);
        fs::write(host.path("ready-reply"), reply).unwrap();
        let output = host.fixture.run();
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert!(text(&output.stderr).contains(SPAWND), "{output:?}");
        assert!(!text(&output.stdout).contains("RELEASE UNIT"), "{output:?}");
        assert_managed(&host);
        assert!(record(&host).exists());
        let managed = host.pid(SPAWND);
        let opened = host.findings("open");
        assert_eq!(opened.len(), 1);
        assert_eq!(host.fixture.run().status.code(), Some(1));
        assert_eq!(host.pid(SPAWND), managed);
        assert_managed(&host);
        assert!(record(&host).exists());
        assert_eq!(host.findings("open"), opened);
        assert!(host.findings("cleared").is_empty());
        fs::remove_file(host.path("ready-reply")).unwrap();
        let ready = host.fixture.run();
        assert!(ready.status.success(), "{ready:?}");
        assert_eq!(host.pid(SPAWND), managed);
        assert!(!record(&host).exists());
        assert!(host.findings("open").is_empty());
        assert_eq!(host.findings("cleared"), opened);
    }
}

/// A release that fails its health check is rolled back with nothing to restart: the hand-started
/// daemon was never stopped, and the enablement beside it is gone.
#[test]
fn spawnd_host_unit_rollback_leaves_the_previous_daemon_running() {
    let host = releasing_host(&[]);
    let previous = host.pid(SPAWND);
    host.touch("broken");
    let output = host.fixture.run();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    // The injected health probe is what failed, after the unit had been enabled.
    assert!(text(&output.stderr).contains("dry-run-spawn"), "{output:?}");
    let commands = fs::read_to_string(host.path("commands")).unwrap();
    let enable = format!("--user enable {}", host.unit_file(SPAWND).display());
    assert!(commands.contains(&enable), "{commands}");
    assert!(alive(&previous));
    assert_eq!(host.pid(SPAWND), previous);
    assert!(host.transient(SPAWND).exists());
    assert!(!host.wants(SPAWND).is_symlink());
    assert!(!host.unit_file(SPAWND).exists());
}

/// A switch that fails in the way `flag` names leaves the previous daemon running, and the next
/// run without it switches.
fn fails_back(flag: &str) {
    let host = releasing_host(&[]);
    host.touch(flag);
    let output = host.fixture.run();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert_restored(&host);
    let previous = host.pid(SPAWND);
    let _ = fs::remove_file(host.path(flag));
    let retried = host.fixture.run();
    assert!(retried.status.success(), "{retried:?}");
    assert_switched(&host, &previous);
}

#[test]
fn spawnd_host_unit_failed_activation_restarts_the_previous_daemon() {
    fails_back("fail-start");
}

#[test]
fn spawnd_host_unit_silent_replacement_restarts_the_previous_daemon() {
    fails_back("mute");
}

#[test]
fn spawnd_host_unit_vanishing_replacement_restarts_the_previous_daemon() {
    fails_back("vanished");
}

/// A state that cannot be asked for is unknown, and takes the way back.
#[test]
fn spawnd_host_unit_unknown_state_restarts_the_previous_daemon() {
    fails_back("fail-query");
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
}

/// The override that spares the seats stays until a stop has succeeded.
#[test]
fn spawnd_host_unit_failed_stop_keeps_the_seats() {
    fails_back("fail-stop");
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

/// A run killed after the start, before any answer, keeps the way back for the next one.
#[test]
fn spawnd_host_unit_keeps_the_way_back_until_the_daemon_answers() {
    let host = releasing_host(&[]);
    host.touch("mute");
    host.touch("kill-after-start");
    let killed = host.fixture.run();
    assert_eq!(killed.status.code(), None, "{killed:?}");
    assert!(record(&host).exists());
    let next = host.fixture.run();
    assert_eq!(next.status.code(), Some(1), "{next:?}");
    assert_restored(&host);
}

/// A busy spawner keeps running and fails the run while it is unready; only the switch waits. The
/// release stays verified meanwhile.
#[test]
fn spawnd_host_unit_busy_daemon_waits_and_still_fails_unready() {
    let host = releasing_host(&["busy"]);
    let previous = host.pid(SPAWND);
    let stale = receipt("unready", "pg-spawnd 0.1.0", "stale", "ok");
    fs::write(host.path("ready-reply"), stale).unwrap();
    for _ in 0..2 {
        let output = host.fixture.run();
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert!(
            text(&output.stdout).contains(&format!("BUSY {SPAWND}")),
            "{output:?}"
        );
        assert!(text(&output.stderr).contains("not ready"), "{output:?}");
        assert_eq!(host.pid(SPAWND), previous);
        assert!(alive(&previous));
        assert!(host.transient(SPAWND).exists());
    }
    assert_eq!(fs::read_to_string(host.path("builds")).unwrap(), "built\n");
    let work = fs::read_to_string(host.path(&format!("work-{SPAWND}"))).unwrap();
    fs::remove_file(host.path(&format!("busy-{SPAWND}"))).unwrap();
    fs::remove_file(host.path("ready-reply")).unwrap();
    assert!(Command::new("kill").arg(&work).status().unwrap().success());
    wait_for("end of the work", || !alive(&work));
    let idle = host.fixture.run();
    assert!(idle.status.success(), "{idle:?}");
    assert_switched(&host, &previous);
}
