//! What host sync installs is what runs: the spawner unit and the restart of replaced services.
use super::*;
use std::time::{SystemTime, UNIX_EPOCH};

#[path = "serve_host.rs"]
mod host;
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
    host.install("pg-spawnd");
    // Hand-started: the definition ends its whole control group on stop.
    let program = host.path(".local/bin/pg-spawnd");
    let definition = format!("[Service]\nExecStart={} serve\n", program.display());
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

fn assert_switched(host: &Host, previous: &str) {
    assert!(!alive(previous), "the hand-started daemon");
    assert!(!host.transient(SPAWND).exists());
    host.assert_runs(SPAWND, "pg-spawnd");
    let program = host.path(".local/bin/pg-spawnd");
    assert_eq!(host.argv(SPAWND), [program.to_str().unwrap(), "serve"]);
    assert!(host.wants(SPAWND).is_symlink());
    assert!(!host.unit_file(&format!("{SPAWND}.d")).exists());
    assert!(!host
        .path(".local/state/plangraph/spawnd-handover.json")
        .exists());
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

/// A running daemon that cannot launch, or is another version, fails the run. Its one finding
/// stays open until a ready run closes it.
#[test]
fn spawnd_host_unit_rollout_rejects_an_unready_daemon() {
    for reply in [
        r#"{"status":"unready","version":"pg-spawnd 0.1.0","checks":{"codex":"missing"}}"#,
        r#"{"status":"ready","version":"pg-spawnd 0.0.9","checks":{}}"#,
    ] {
        let host = releasing_host(&[]);
        fs::write(host.path("ready-reply"), reply).unwrap();
        let output = host.fixture.run();
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert!(text(&output.stderr).contains(SPAWND), "{output:?}");
        assert!(!text(&output.stdout).contains("RELEASE UNIT"), "{output:?}");
        let opened = host.findings("open");
        assert_eq!(opened.len(), 1);
        assert_eq!(host.fixture.run().status.code(), Some(1));
        assert_eq!(host.findings("open"), opened);
        assert!(host.findings("cleared").is_empty());
        fs::remove_file(host.path("ready-reply")).unwrap();
        let ready = host.fixture.run();
        assert!(ready.status.success(), "{ready:?}");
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
    assert!(alive(&previous));
    assert_eq!(host.pid(SPAWND), previous);
    assert!(host.transient(SPAWND).exists());
    assert!(!host.wants(SPAWND).is_symlink());
    assert!(!host.unit_file(SPAWND).exists());
}

/// When the installed unit does not start, the previous daemon runs again with its definition.
#[test]
fn spawnd_host_unit_failed_activation_restarts_the_previous_daemon() {
    let host = releasing_host(&[]);
    let definition = fs::read_to_string(host.transient(SPAWND)).unwrap();
    host.touch("fail-start");
    let output = host.fixture.run();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(
        text(&output.stderr).contains("the previous daemon runs again"),
        "{output:?}"
    );
    assert_eq!(
        fs::read_to_string(host.transient(SPAWND)).unwrap(),
        definition
    );
    assert!(alive(&host.pid(SPAWND)));
    assert!(alive(&seat(&host)), "the seat run");
    let previous = host.pid(SPAWND);
    fs::remove_file(host.path("fail-start")).unwrap();
    let retried = host.fixture.run();
    assert!(retried.status.success(), "{retried:?}");
    assert_switched(&host, &previous);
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

/// A busy spawner keeps running and fails the run while it is unready; only the switch waits. The
/// release stays verified meanwhile.
#[test]
fn spawnd_host_unit_busy_daemon_waits_and_still_fails_unready() {
    let host = releasing_host(&["busy"]);
    let previous = host.pid(SPAWND);
    fs::write(
        host.path("ready-reply"),
        r#"{"status":"unready","version":"pg-spawnd 0.1.0","checks":{"binary":"stale"}}"#,
    )
    .unwrap();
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

/// A host that runs `units` from the shipped manifest while nothing new is installed.
fn running_host(units: &[(&str, &str)], flags: &[String]) -> Host {
    let host = Host::new();
    fs::write(
        host.fixture.repo.join("deploy/manifest.toml"),
        include_str!("../../../../deploy/manifest.toml"),
    )
    .unwrap();
    // Nothing is installed while the checks are pending.
    host.fixture.checks(None);
    host.install("plangraph");
    host.install("pg-spawnd");
    for flag in flags {
        host.touch(flag);
    }
    for (unit, bin) in units {
        let definition = format!("[Service]\nExecStart=%h/.local/bin/{bin} serve\n");
        let file = match unit.split_once('@') {
            Some((stem, _)) => format!("{stem}@.service"),
            None => (*unit).to_owned(),
        };
        fs::write(host.unit_file(&file), definition).unwrap();
        host.manager(&["enable", unit]);
        host.start(unit);
    }
    host
}

/// Idle services restart, a busy one is retried by a run that installs nothing, Keeper is only
/// reported, and a service left on a replaced file for an hour fails the run.
#[test]
fn host_sync_restarts_idle_services_on_replaced_files() {
    let units = [
        (SPAWND, "pg-spawnd"),
        (KEEPER, "plangraph"),
        (IDLE, "plangraph"),
        (BUSY, "plangraph"),
        ("unrelated.service", "plangraph"),
    ];
    let host = running_host(&units, &[format!("busy-{BUSY}")]);
    let current = host.fixture.run();
    assert!(current.status.success(), "{current:?}");
    assert!(not_live(&current).is_empty(), "{current:?}");

    host.install("plangraph");
    host.install("pg-spawnd");
    let before = units.map(|(unit, _)| host.pid(unit));
    let config = host.fixture.config.to_str().unwrap().to_owned();
    let preview = host
        .fixture
        .command(&["host-sync", "run", "--dry-run", &config]);
    let log = text(&preview.stdout);
    assert!(log.contains(&format!("PLAN restart {IDLE}")), "{log}");
    assert_eq!(host.pid(IDLE), before[2]);
    assert!(!host.sightings().exists());

    let first = host.fixture.run();
    assert!(first.status.success(), "{first:?}");
    assert_eq!(not_live(&first), [KEEPER, BUSY]);
    assert_eq!(host.seen(), [KEEPER, BUSY]);
    host.assert_runs(IDLE, "plangraph");
    host.assert_runs(SPAWND, "pg-spawnd");
    for index in [1, 3, 4] {
        let unit = units[index].0;
        assert_eq!(host.pid(unit), before[index], "{unit} was restarted");
    }

    let work = fs::read_to_string(host.path(&format!("work-{BUSY}"))).unwrap();
    fs::remove_file(host.path(&format!("busy-{BUSY}"))).unwrap();
    assert!(Command::new("kill").arg(&work).status().unwrap().success());
    wait_for("end of the work", || !alive(&work));
    let retried = host.fixture.run();
    assert!(retried.status.success(), "{retried:?}");
    assert_eq!(not_live(&retried), [KEEPER]);
    assert_eq!(host.seen(), [KEEPER]);
    host.assert_runs(BUSY, "plangraph");

    let hour_ago = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
        - 3601;
    fs::write(host.sightings(), json!({ KEEPER: hour_ago }).to_string()).unwrap();
    let overdue = host.fixture.run();
    assert_eq!(overdue.status.code(), Some(1), "{overdue:?}");
    assert!(text(&overdue.stderr).contains(KEEPER), "{overdue:?}");
    assert_eq!(host.pid(KEEPER), before[1]);
}

/// Each service's work is read directly before its own stop, so work that arrives while an
/// earlier one restarts defers it.
#[test]
fn host_sync_reads_work_again_before_each_restart() {
    let host = running_host(&[(BUSY, "plangraph"), (IDLE, "plangraph")], &[]);
    fs::write(host.path(&format!("after-restart-{BUSY}")), IDLE).unwrap();
    host.install("plangraph");
    let before = host.pid(IDLE);
    let output = host.fixture.run();
    assert!(output.status.success(), "{output:?}");
    host.assert_runs(BUSY, "plangraph");
    assert_eq!(host.pid(IDLE), before);
    assert_eq!(not_live(&output), [IDLE]);
}

/// A service whose executable cannot be read is not current and is never restarted blind.
#[test]
fn host_sync_reports_an_unreadable_executable() {
    // Root reads every executable.
    let status = fs::read_to_string("/proc/self/status").unwrap();
    if status.lines().any(|line| line.starts_with("Uid:\t0\t")) {
        return;
    }
    let host = running_host(&[(IDLE, "plangraph")], &[format!("undumpable-{IDLE}")]);
    let before = host.pid(IDLE);
    let output = host.fixture.run();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(
        text(&output.stderr).contains("cannot read the executable"),
        "{output:?}"
    );
    assert_eq!(not_live(&output), [IDLE]);
    assert_eq!(host.pid(IDLE), before);
}

/// A spawner enabled only until reboot and not running is checked, and fails the run.
#[test]
fn host_sync_checks_a_runtime_enabled_spawner_that_is_down() {
    let host = running_host(&[], &[format!("units/{SPAWND}.runtime")]);
    fs::write(host.unit_file(SPAWND), "[Service]\n").unwrap();
    let output = host.fixture.run();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(
        text(&output.stderr).contains("has no main process"),
        "{output:?}"
    );
}
