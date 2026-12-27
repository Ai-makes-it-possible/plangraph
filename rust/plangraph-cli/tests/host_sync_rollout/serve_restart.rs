//! The restart step for services that execute a replaced file.
use super::host::{alive, wait_for, Host};
use super::*;
use std::time::{SystemTime, UNIX_EPOCH};

/// A host that runs `units` from the shipped manifest while nothing new is installed.
pub(super) fn running_host(units: &[(&str, &str)], flags: &[String]) -> Host {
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

/// Run one cycle on a host that has not opted in to restarts.
pub(super) fn run_without_setting(host: &Host) -> Output {
    let config = host.fixture.config.to_str().unwrap();
    host.fixture
        .command_with(&[], &["host-sync", "run", config])
}

/// Without the host's setting a stale service of a healthy host is listed and left running: no
/// failure and no sighting, also past the limit; a dry run still shows the restart.
#[test]
fn host_sync_lists_replaced_files_without_restarting_on_a_host_that_has_not_opted_in() {
    const ORDINARY: &str = "plangraph-projector.service";
    let units = [(SPAWND, "pg-spawnd"), (ORDINARY, "plangraph")];
    let host = running_host(&units, &[]);
    host.install("plangraph");
    host.install("pg-spawnd");
    let before = units.map(|(unit, _)| host.pid(unit));
    let config = host.fixture.config.to_str().unwrap().to_owned();
    for extra in [&[][..], &[("PLANGRAPH_RESTART_STALE_SERVICES", "0")][..]] {
        let run = host
            .fixture
            .command_with(extra, &["host-sync", "run", &config]);
        assert!(run.status.success(), "{run:?}");
        assert_eq!(not_live(&run), [SPAWND, ORDINARY]);
        assert_eq!(units.map(|(unit, _)| host.pid(unit)), before);
        assert!(!host.sightings().exists());
    }
    let old_sighting = json!({ ORDINARY: 1 }).to_string();
    fs::write(host.sightings(), &old_sighting).unwrap();
    let later = run_without_setting(&host);
    assert!(later.status.success(), "{later:?}");
    assert!(host.findings("open").is_empty());
    assert_eq!(fs::read_to_string(host.sightings()).unwrap(), old_sighting);
    let preview = host
        .fixture
        .command_with(&[], &["host-sync", "run", "--dry-run", &config]);
    let log = text(&preview.stdout);
    assert!(log.contains(&format!("PLAN restart {ORDINARY}")), "{log}");
}

/// Without the host's setting an enabled spawner that is not ready still fails the run with its
/// finding, on a current file and on a replaced one, and nothing is restarted.
#[test]
fn host_sync_without_the_setting_fails_on_an_unready_spawner() {
    let units = [(SPAWND, "pg-spawnd"), (IDLE, "plangraph")];
    let host = running_host(&units, &[]);
    let unready = receipt("unready", "pg-spawnd 0.1.0", "ok", "missing");
    fs::write(host.path("ready-reply"), unready).unwrap();
    let before = units.map(|(unit, _)| host.pid(unit));
    for stale in [false, true] {
        if stale {
            host.install("plangraph");
            host.install("pg-spawnd");
        }
        let run = run_without_setting(&host);
        assert_eq!(run.status.code(), Some(1), "{stale} {run:?}");
        assert!(text(&run.stderr).contains("not ready"), "{run:?}");
        assert_eq!(host.findings("open").len(), 1, "{stale}");
        assert_eq!(units.map(|(unit, _)| host.pid(unit)), before);
    }
}

/// Without the host's setting a spawner that is not enabled is not held to readiness.
#[test]
fn host_sync_without_the_setting_ignores_a_spawner_that_is_not_enabled() {
    let host = running_host(&[(SPAWND, "pg-spawnd")], &[]);
    host.manager(&["disable", SPAWND]);
    let unready = receipt("unready", "pg-spawnd 0.1.0", "ok", "missing");
    fs::write(host.path("ready-reply"), unready).unwrap();
    let run = run_without_setting(&host);
    assert!(run.status.success(), "{run:?}");
    assert!(host.findings("open").is_empty());
}

/// `transient` is no enablement of the installed unit: without the setting a hand-started daemon
/// is held to readiness only once the installed unit's own link exists.
#[test]
fn host_sync_without_the_setting_counts_the_installed_units_link_beside_a_transient_one() {
    let host = running_host(&[], &[]);
    let program = host.path(".local/bin/pg-spawnd");
    let definition = format!("[Service]\nExecStart={} serve\n", program.display());
    fs::write(host.transient(SPAWND), definition).unwrap();
    let installed = host.unit_file(SPAWND);
    fs::write(&installed, "[Service]\n").unwrap();
    host.start(SPAWND);
    let unready = receipt("unready", "pg-spawnd 0.1.0", "ok", "missing");
    fs::write(host.path("ready-reply"), unready).unwrap();
    let unlinked = run_without_setting(&host);
    assert!(unlinked.status.success(), "{unlinked:?}");
    assert!(host.findings("open").is_empty());

    // `enable --runtime` enables the installed unit just as well.
    let runtime = host.path("runtime");
    let wants = runtime.join("systemd/user/default.target.wants");
    fs::create_dir_all(&wants).unwrap();
    std::os::unix::fs::symlink(&installed, wants.join(SPAWND)).unwrap();
    let config = host.fixture.config.to_str().unwrap();
    let env = [("XDG_RUNTIME_DIR", runtime.to_str().unwrap())];
    let until_reboot = host
        .fixture
        .command_with(&env, &["host-sync", "run", config]);
    assert_eq!(until_reboot.status.code(), Some(1), "{until_reboot:?}");
    assert_eq!(host.findings("open").len(), 1);
    fs::remove_file(wants.join(SPAWND)).unwrap();
    assert!(run_without_setting(&host).status.success());

    host.manager(&["enable", installed.to_str().unwrap()]);
    let linked = run_without_setting(&host);
    assert_eq!(linked.status.code(), Some(1), "{linked:?}");
    assert_eq!(host.findings("open").len(), 1);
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

/// One service's failed query does not keep the others from restarting.
#[test]
fn host_sync_goes_on_after_one_services_error() {
    let host = running_host(&[(BUSY, "plangraph"), (IDLE, "plangraph")], &[]);
    host.touch(&format!("fail-show-{BUSY}"));
    host.install("plangraph");
    let output = host.fixture.run();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(text(&output.stderr).contains(BUSY), "{output:?}");
    host.assert_runs(IDLE, "plangraph");
    assert_eq!(not_live(&output), [BUSY]);
}

/// The rollout lock is held until the sweep's result is written, so an older result cannot
/// follow a newer one.
#[test]
fn host_sync_writes_its_finding_under_the_rollout_lock() {
    let host = running_host(&[(KEEPER, "plangraph")], &[]);
    let first = host.fixture.run();
    assert!(first.status.success(), "{first:?}");
    let state = host.path(".local/state/plangraph");
    // An hour on a replaced file gives the next run a finding to write.
    host.install("plangraph");
    let hour_ago = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
        - 3601;
    fs::write(host.sightings(), json!({ KEEPER: hour_ago }).to_string()).unwrap();
    let open = |name: &str| {
        fs::OpenOptions::new()
            .write(true)
            .open(state.join(name))
            .unwrap()
    };
    // Holding the inbox stops the next run where it writes its result.
    let inbox = open("oversight/inbox.plangraph-lock");
    inbox.lock().unwrap();
    let wanted = fs::canonicalize(state.join("oversight/inbox.plangraph-lock")).unwrap();
    let log = host.path("sweep.log");
    let mut run = host.spawn_run(fs::File::create(&log).unwrap().into());
    // Until it reports, the run may still hold the test's own handle that it inherited.
    wait_for("the sweep's report", || {
        fs::read_to_string(&log).is_ok_and(|log| log.contains("installed, not live: "))
    });
    let descriptors = format!("/proc/{}/fd", run.id());
    wait_for("the blocked inbox edit", || {
        fs::read_dir(&descriptors).is_ok_and(|open| {
            open.flatten()
                .any(|entry| fs::read_link(entry.path()).is_ok_and(|to| to == wanted))
        })
    });
    assert!(open("host-rollout.plangraph-lock").try_lock().is_err());
    assert!(host.findings("open").is_empty());
    drop(inbox);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    while run.try_wait().unwrap().is_none() {
        assert!(std::time::Instant::now() < deadline, "the run did not end");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert_eq!(run.wait().unwrap().code(), Some(1));
    assert_eq!(host.findings("open").len(), 1);
}

/// A spawner whose enablement cannot be read keeps its first sighting.
#[test]
fn host_sync_keeps_the_sighting_of_an_unread_spawner() {
    let host = running_host(&[], &["fail-enabled".into()]);
    fs::write(host.unit_file(SPAWND), "[Service]\n").unwrap();
    fs::create_dir_all(host.path(".local/state/plangraph")).unwrap();
    let first_seen = json!({ SPAWND: 1 }).to_string();
    fs::write(host.sightings(), &first_seen).unwrap();
    let output = host.fixture.run();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(text(&output.stderr).contains("is-enabled"), "{output:?}");
    assert_eq!(fs::read_to_string(host.sightings()).unwrap(), first_seen);
}

/// An enablement unread once in the middle does not restart the 60 minutes, also when the
/// spawner runs and answers ready.
#[test]
fn host_sync_keeps_the_sighting_of_a_running_unread_spawner() {
    let host = running_host(&[(SPAWND, "pg-spawnd")], &[]);
    fs::create_dir_all(host.path(".local/state/plangraph")).unwrap();
    let first_seen = json!({ SPAWND: 1 }).to_string();
    fs::write(host.sightings(), &first_seen).unwrap();
    host.touch("fail-enabled");
    let unread = host.fixture.run();
    assert_eq!(unread.status.code(), Some(1), "{unread:?}");
    assert!(text(&unread.stderr).contains("is-enabled"), "{unread:?}");
    assert_eq!(fs::read_to_string(host.sightings()).unwrap(), first_seen);
    fs::remove_file(host.path("fail-enabled")).unwrap();
    host.install("pg-spawnd");
    host.touch(&format!("busy-{SPAWND}"));
    wait_for("the daemon's work", || {
        host.path(&format!("work-{SPAWND}")).exists()
    });
    let stale = host.fixture.run();
    assert!(text(&stale.stderr).contains("over 60 minutes"), "{stale:?}");
}
