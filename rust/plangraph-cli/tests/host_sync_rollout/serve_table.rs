//! Rows of the spawner verdict table that a fake host can show without a wait.
use super::restart::{run_without_setting, running_host};
use super::*;

const NEW: &str = "pg-spawnd 0.1.0";
const OLD: &str = "pg-spawnd 0.0.9";

/// Run one cycle without the restart setting while the daemon answers `reply`.
fn answering(host: &Host, reply: &str) -> Output {
    fs::write(host.path("ready-reply"), reply).unwrap();
    run_without_setting(host)
}

fn assert_listed(host: &Host, reply: &str) {
    let run = answering(host, reply);
    assert!(run.status.success(), "{reply}: {run:?}");
    assert_eq!(not_live(&run), [SPAWND], "{reply}");
    assert!(host.findings("open").is_empty(), "{reply}");
}

fn assert_fails(host: &Host, reply: &str) {
    let run = answering(host, reply);
    assert_eq!(run.status.code(), Some(1), "{reply}: {run:?}");
    assert!(text(&run.stderr).contains("not ready"), "{reply}: {run:?}");
    assert_eq!(host.findings("open").len(), 1, "{reply}");
}

/// A spawner on a replaced file without the restart setting. The fake daemon answers every reply
/// as stale once its file is replaced, as the real one does.
#[test]
fn a_replaced_spawner_passes_only_with_nothing_but_its_replaced_file() {
    let host = running_host(&[(SPAWND, "pg-spawnd")], &[]);
    host.install("pg-spawnd");
    let before = host.pid(SPAWND);
    let ready = receipt("ready", NEW, "ok", "ok");
    assert_listed(&host, &ready);
    let versionless = ready.replace(&format!(r#""version":"{NEW}","#), "");
    for reply in [
        receipt("ready", OLD, "ok", "ok"),
        receipt("unready", NEW, "ok", "missing"),
        versionless,
        // No daemon answers.
        String::new(),
    ] {
        assert_fails(&host, &reply);
        assert_listed(&host, &ready);
    }
    assert_eq!(host.pid(SPAWND), before);
}

/// The version that stays is the one of the program that was running, also after a release that
/// changed it.
#[test]
fn a_replaced_spawner_is_held_to_the_version_it_was_running() {
    let host = running_host(&[], &[]);
    let mut older = fs::read(&host.daemon).unwrap();
    older.extend_from_slice(b"an older version");
    write_executable(host.path(".local/bin/pg-spawnd"), older);
    let unit = "[Service]\nExecStart=%h/.local/bin/pg-spawnd serve\n";
    fs::write(host.unit_file(SPAWND), unit).unwrap();
    host.manager(&["enable", SPAWND]);
    host.start(SPAWND);
    host.install("pg-spawnd");
    assert_listed(&host, &receipt("ready", OLD, "ok", "ok"));
    assert_fails(&host, &receipt("ready", NEW, "ok", "ok"));
}

/// A daemon on the installed file is held to the installed version.
#[test]
fn a_current_spawner_that_answers_another_version_fails() {
    let host = running_host(&[(SPAWND, "pg-spawnd")], &[]);
    assert_fails(&host, &receipt("ready", OLD, "ok", "ok"));
}

/// A restored previous daemon runs from its saved copy beside the newer installed program. Without
/// the restart setting it is listed and is no finding, and it is held to its own version.
#[test]
fn a_restored_previous_spawner_is_held_to_its_own_version() {
    let host = running_host(&[], &[]);
    let copy = host.path(".local/state/plangraph/spawnd-previous");
    fs::create_dir_all(copy.parent().unwrap()).unwrap();
    let mut older = fs::read(&host.daemon).unwrap();
    older.extend_from_slice(b"an older version");
    write_executable(copy.clone(), older);
    let unit = "[Service]\nExecStart=%h/.local/bin/pg-spawnd serve\n";
    fs::write(host.unit_file(SPAWND), unit).unwrap();
    host.manager(&["enable", SPAWND]);
    let restored = format!("[Service]\nExecStart={} serve\n", copy.display());
    fs::write(host.transient(SPAWND), restored).unwrap();
    host.start(SPAWND);
    assert_listed(&host, &receipt("ready", OLD, "ok", "ok"));
    assert_fails(&host, &receipt("ready", NEW, "ok", "ok"));
}

/// A second daemon of the same release that holds the socket does not answer for the unit.
#[test]
fn a_ready_answer_of_another_instance_fails() {
    let host = running_host(&[(SPAWND, "pg-spawnd")], &[]);
    host.install("pg-spawnd");
    fs::remove_file(host.path(&format!("up-{SPAWND}"))).unwrap();
    let mut other = Command::new(host.path(".local/bin/pg-spawnd"))
        .arg("serve")
        .env_clear()
        .env("HOME", &host.fixture.home)
        .env("UNIT", SPAWND)
        .spawn()
        .unwrap();
    wait_for("the other daemon", || {
        host.path(&format!("up-{SPAWND}")).exists()
    });
    let run = answering(&host, &receipt("ready", NEW, "ok", "ok"));
    other.kill().unwrap();
    other.wait().unwrap();
    assert_eq!(run.status.code(), Some(1), "{run:?}");
    let said = format!("answered by process {}", other.id());
    assert!(text(&run.stderr).contains(&said), "{run:?}");
    assert_eq!(host.findings("open").len(), 1);
}

/// A main process whose file was moved aside, not deleted, is listed: it does not run the
/// installed program.
#[test]
fn a_spawner_on_a_moved_file_is_listed() {
    let host = running_host(&[(SPAWND, "pg-spawnd")], &[]);
    let bin = host.path(".local/bin/pg-spawnd");
    fs::rename(&bin, bin.with_extension("before")).unwrap();
    host.install("pg-spawnd");
    assert_listed(&host, &receipt("ready", NEW, "ok", "ok"));
}

/// How a user manager is reached: by its runtime folder, or by the bus address alone.
fn runtime_environment(host: &Host, named: bool) -> (&'static str, String) {
    match named {
        true => (
            "XDG_RUNTIME_DIR",
            host.path("runtime").display().to_string(),
        ),
        false => ("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nowhere".into()),
    }
}

/// Enable the installed spawner until reboot, as `enable --runtime` does.
fn enable_until_reboot(host: &Host) {
    let wants = host.path("runtime/systemd/user/default.target.wants");
    fs::create_dir_all(&wants).unwrap();
    std::os::unix::fs::symlink(host.unit_file(SPAWND), wants.join(SPAWND)).unwrap();
}

/// A release on a host that enabled the unit until reboot switches and keeps that mode.
fn releases_keeping_a_runtime_enablement(named: bool) {
    let host = releasing_host(&[]);
    let previous = host.pid(SPAWND);
    enable_until_reboot(&host);
    let (name, value) = runtime_environment(&host, named);
    let env = [("PLANGRAPH_RESTART_STALE_SERVICES", "1"), (name, &*value)];
    let config = host.fixture.config.to_str().unwrap();
    let output = host
        .fixture
        .command_with(&env, &["host-sync", "run", config]);
    assert!(output.status.success(), "{output:?}");
    assert!(!alive(&previous));
    assert_managed(&host);
    assert!(!host.wants(SPAWND).is_symlink());
    assert!(!record(&host).exists());
}

/// With the runtime folder named by XDG_RUNTIME_DIR.
#[test]
fn a_release_keeps_a_runtime_enablement() {
    releases_keeping_a_runtime_enablement(true);
}

/// With XDG_RUNTIME_DIR unset, so the user manager names the folder.
#[test]
fn a_release_keeps_a_runtime_enablement_without_a_named_runtime_folder() {
    releases_keeping_a_runtime_enablement(false);
}

/// Also without a named runtime folder, a unit enabled until reboot beside a transient one is held
/// to readiness.
#[test]
fn a_runtime_enablement_is_found_through_the_user_manager() {
    let host = running_host(&[], &[]);
    let unit = "[Service]\nExecStart=%h/.local/bin/pg-spawnd serve\n";
    fs::write(host.unit_file(SPAWND), unit).unwrap();
    fs::write(host.transient(SPAWND), unit).unwrap();
    enable_until_reboot(&host);
    host.start(SPAWND);
    fs::write(
        host.path("ready-reply"),
        receipt("unready", NEW, "ok", "missing"),
    )
    .unwrap();
    let (name, value) = runtime_environment(&host, false);
    let config = host.fixture.config.to_str().unwrap();
    let run = host
        .fixture
        .command_with(&[(name, &*value)], &["host-sync", "run", config]);
    assert_eq!(run.status.code(), Some(1), "{run:?}");
    assert!(text(&run.stderr).contains("not ready"), "{run:?}");
    assert_eq!(host.findings("open").len(), 1);
}
