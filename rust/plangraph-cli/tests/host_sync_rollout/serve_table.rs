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

/// A release on a host that enabled the unit until reboot switches and keeps that mode.
#[test]
fn a_release_keeps_a_runtime_enablement() {
    let host = releasing_host(&[]);
    let previous = host.pid(SPAWND);
    let runtime = host.path("runtime");
    let wants = runtime.join("systemd/user/default.target.wants");
    fs::create_dir_all(&wants).unwrap();
    std::os::unix::fs::symlink(host.unit_file(SPAWND), wants.join(SPAWND)).unwrap();
    let env = [
        ("PLANGRAPH_RESTART_STALE_SERVICES", "1"),
        ("XDG_RUNTIME_DIR", runtime.to_str().unwrap()),
    ];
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
