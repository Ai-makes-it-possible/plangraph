use super::{bus_client, oversight, oversight_command};
use serde_json::{json, Value};
use std::{fs, path::Path};

fn seed_feeder(home: &Path) {
    let feeder = home.join(".local/state/plangraph/feeder");
    fs::create_dir_all(&feeder).unwrap();
    fs::write(
        feeder.join("events.jsonl"),
        include_str!("../fixtures/oversight/feeder-error.jsonl"),
    )
    .unwrap();
}

fn seed_registry(config: &Path, role: &str) {
    let mut registry: Value = serde_json::from_str(include_str!(
        "../../../../docs/schemas/examples/hosts.example.json"
    ))
    .unwrap();
    let local = registry["self"].clone();
    let hosts = registry["hosts"].as_array_mut().unwrap();
    hosts.retain(|host| host["id"] == local);
    hosts[0]["env"]["PG_HOST_ROLES"] = json!(role);
    fs::create_dir_all(config).unwrap();
    fs::write(config.join("hosts.json"), registry.to_string()).unwrap();
}

/// Exercise the shipped schedule with a fixture-only PATH and no Keeper endpoint.
fn due_command(home: &Path) -> std::process::Command {
    #[cfg(unix)]
    for probe in ["journalctl", "systemctl", "ps"] {
        pg_worker_core::executable_test_support::write_private_executable(
            home.join(probe),
            "#!/bin/sh\nexit 0\n",
        );
    }
    oversight_command(home)
}

#[test]
fn due_check_uses_deploy_roles_with_environment_precedence() {
    for (env_role, file_role, matches) in [
        (Some("worker"), "wsl", true),
        (Some("wsl"), "worker", false),
        (Some(" \t "), "worker", true),
        (None, "keeper", true),
    ] {
        let home = tempfile::tempdir().unwrap();
        let config = home.path().join(".config/plangraph");
        let feeder = home.path().join(".local/state/plangraph/feeder");
        fs::create_dir_all(&config).unwrap();
        fs::create_dir_all(&feeder).unwrap();
        fs::write(config.join("host-roles"), file_role).unwrap();
        fs::write(
            feeder.join("events.jsonl"),
            include_str!("../fixtures/oversight/feeder-error.jsonl"),
        )
        .unwrap();
        let mut command = due_command(home.path());
        if let Some(role) = env_role {
            command.env("PG_HOST_ROLES", role);
        }
        let output = command.args(["run", "--due"]).output().unwrap();
        assert!(output.status.success(), "{output:?}");
        assert_builtin_scheduled_checks(home.path());
        let inbox = oversight(home.path(), &["inbox", "--role", "overseer"]);
        assert_eq!(inbox.contains("feeder.error"), matches, "{inbox}");
    }
}

#[test]
fn due_check_refuses_unknown_env_or_file_role_before_heartbeat() {
    for (env_role, file_role) in [(Some("wroker"), "worker"), (None, "wroker")] {
        let home = tempfile::tempdir().unwrap();
        let config = home.path().join(".config/plangraph");
        fs::create_dir_all(&config).unwrap();
        fs::write(config.join("host-roles"), file_role).unwrap();
        let mut command = due_command(home.path());
        if let Some(role) = env_role {
            command.env("PG_HOST_ROLES", role);
        }
        let output = command.args(["run", "--due"]).output().unwrap();
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(stderr.contains("unknown host role \"wroker\""), "{stderr}");
        let inbox = oversight(home.path(), &["inbox", "--role", "overseer"]);
        assert!(inbox.starts_with("RUNNER STALE"), "{inbox}");
    }
}

#[test]
fn due_checks_use_the_registry_fallback_when_xdg_is_empty() {
    let home = tempfile::tempdir().unwrap();
    seed_feeder(home.path());
    seed_registry(&home.path().join(".config/plangraph"), "worker");
    let output = due_command(home.path())
        .env("XDG_CONFIG_HOME", "")
        .args(["run", "--due"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_builtin_scheduled_checks(home.path());
    assert!(oversight(home.path(), &["inbox", "--role", "overseer"]).contains("feeder.error"));
}

#[test]
fn xdg_roles_and_inventory_use_the_same_location() {
    let home = tempfile::tempdir().unwrap();
    seed_feeder(home.path());
    let config = home.path().join(".config/plangraph");
    fs::create_dir_all(&config).unwrap();
    fs::write(config.join("hosts.json"), "{").unwrap();
    fs::write(config.join("host-roles"), "wsl").unwrap();
    let xdg = home.path().join("xdg");
    seed_registry(&xdg.join("plangraph"), "worker");
    for args in [&["run", "--due"][..], &["inbox", "--hosts", "all"][..]] {
        let output = due_command(home.path())
            .env("XDG_CONFIG_HOME", &xdg)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
    }
    assert_builtin_scheduled_checks(home.path());
    assert!(oversight(home.path(), &["inbox", "--role", "overseer"]).contains("feeder.error"));
}

fn assert_builtin_scheduled_checks(home: &Path) {
    let path = home.join(".local/state/plangraph/oversight/heartbeat.json");
    let heartbeat: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    assert!(
        heartbeat["checks"].get("oversight.stale").is_some(),
        "the built-in scheduled registry did not run: {heartbeat}"
    );
}

#[test]
fn due_checks_refuse_a_malformed_or_invalid_role_registry() {
    for diagnostic in ["hosts.json", "unknown host role"] {
        let home = tempfile::tempdir().unwrap();
        let config = home.path().join(".config/plangraph");
        seed_registry(&config, "invalid-role");
        if diagnostic == "hosts.json" {
            fs::write(config.join("hosts.json"), "{").unwrap();
        }
        let output = due_command(home.path())
            .args(["run", "--due"])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(diagnostic),
            "{output:?}"
        );
        assert!(
            oversight(home.path(), &["inbox", "--role", "overseer"]).starts_with("RUNNER STALE")
        );
    }
}

/// The reply names the registry's own entry, not the shell's host name, so that a reader can
/// tell which host answered.
#[test]
fn the_runner_line_names_the_registry_self() {
    let home = tempfile::tempdir().unwrap();
    let config = home.path().join(".config/plangraph");
    fs::create_dir_all(&config).unwrap();
    // `self` may be an alias, here one with a space, which no runner line can carry.
    let registry = json!({"version":1,"self":"Controller Box","hosts":[{
        "id":"controller","aliases":["controller box"],"transport":"ssh","os":"linux","state_dir":"/fixture/state",
        "env":{},"session_mb":1,"roles":["implement"],
        "caps":{"max_runs":1,"max_writers":1,"max_seats":1,"max_sessions":1,"mem_floor_mb":1},
        "warmup":{"warmup_s":1,"ramp_mb":{"implement":1}},"repos":{}
    }]});
    fs::write(config.join("hosts.json"), registry.to_string()).unwrap();
    let line = || oversight(home.path(), &["inbox", "--role", "overseer"]);
    assert!(line().starts_with("RUNNER STALE controller unknown"));
    let run = oversight_command(home.path())
        .env("HOSTNAME", "box")
        .args(["run", "--check", "oversight.stale"])
        .output()
        .unwrap();
    assert!(run.status.success(), "{run:?}");
    assert!(line().starts_with("RUNNER OK controller "), "{}", line());
}

/// The own host is not asked over SSH as well, also when `self` is an alias with a space: each
/// finding is listed once.
#[cfg(unix)]
#[test]
fn a_self_alias_lists_each_finding_once() {
    use pg_worker_core::executable_test_support::write_private_executable;

    let home = tempfile::tempdir().unwrap();
    let config = home.path().join(".config/plangraph");
    fs::create_dir_all(&config).unwrap();
    let registry = json!({"version":1,"self":"Controller Box","hosts":[{
        "id":"controller","aliases":["controller box"],"transport":"ssh","os":"linux",
        "state_dir":"/fixture/state","env":{},"session_mb":1,"roles":["implement"],
        "caps":{"max_runs":1,"max_writers":1,"max_seats":1,"max_sessions":1,"mem_floor_mb":1},
        "warmup":{"warmup_s":1,"ramp_mb":{"implement":1}},"repos":{}
    }]});
    fs::write(config.join("hosts.json"), registry.to_string()).unwrap();
    // An SSH that reaches this same host.
    let own = format!(
        "#!/bin/sh\nprintf 'called\\n' >> \"$HOME/ssh-called\"\nexec {} oversight inbox --role overseer --json\n",
        env!("CARGO_BIN_EXE_plangraph")
    );
    write_private_executable(home.path().join("ssh"), &own);
    seed_feeder(home.path());
    oversight(home.path(), &["run", "--check", "feeder.error"]);
    let output = oversight_command(home.path())
        .env("PATH", home.path())
        .args(["inbox", "--role", "overseer", "--hosts", "all"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let output = String::from_utf8(output.stdout).unwrap();
    let listed = output.matches(" feeder.error count=").count();
    assert_eq!(listed, 1, "{output}");
    assert!(!home.path().join("ssh-called").exists(), "{output}");
}

/// The forced `host.load` only reads: a queued message stays queued and the client never starts.
/// Any other forced check delivers it.
#[cfg(unix)]
#[test]
fn a_forced_host_load_run_leaves_the_message_spool_alone() {
    let home = tempfile::tempdir().unwrap();
    let spool = home.path().join("spool");
    let taken = home.path().join("taken");
    fs::create_dir_all(&spool).unwrap();
    let client = format!(
        "#!/bin/sh\n[ $# -gt 0 ] || exit 0\necho \"$*\" >> '{}'\necho \"sent $3 seq=7\"\n",
        taken.display()
    );
    bus_client(home.path(), &client);
    let message = spool.join("a1.json");
    let entry = json!({"msg_id": "a1", "to": "overseer", "text": "queued", "created": 1});
    fs::write(&message, entry.to_string()).unwrap();
    for (check, delivered) in [("host.load", false), ("feeder.error", true)] {
        let output = oversight_command(home.path())
            .env("FLEET_MSG_SPOOL", &spool)
            .args(["run", "--check", check])
            .output()
            .unwrap();
        assert!(output.status.success(), "{check}: {output:?}");
        assert_eq!(taken.exists(), delivered, "{check}");
        assert_eq!(message.exists(), !delivered, "{check}");
    }
}

/// A scoped handoff only refuses findings attributable to its outgoing session or role.
#[test]
fn friction_handoff_warns_for_foreign_and_unattributed_findings() {
    let home = tempfile::tempdir().unwrap();
    let inbox = home
        .path()
        .join(".local/state/plangraph/oversight/inbox/overseer/open");
    fs::create_dir_all(&inbox).unwrap();
    let command = || {
        oversight_command(home.path())
            .args(["handoff-check", "--session", "current", "--role", "routing"])
            .output()
            .unwrap()
    };
    for (index, evidence, summary) in [
        (
            1,
            json!({"session_id": "other", "role": "routing"}),
            "foreign session",
        ),
        (2, json!({"role": "build"}), "foreign role"),
        (3, json!({}), "unknown owner"),
        (
            4,
            json!({"owners": [{"session_id": "current", "role": "routing"}]}),
            "current session",
        ),
        (5, json!({"role": "routing"}), "current role"),
    ] {
        let id = format!("F-20261211T060400Z-friction.untracked-{index:012x}");
        let row = json!({
            "schema": 1, "id": id, "check": "friction.untracked", "key": summary,
            "host": "fixture", "to": ["overseer"], "severity": "WARN", "state": "open",
            "first_seen": "2026-12-11T06:04:00Z", "last_seen": "2026-12-11T06:04:00Z",
            "count": 1, "reopened": 0, "summary": summary, "evidence": evidence, "suggest": ""
        });
        let path = inbox.join(format!("{id}.json"));
        fs::write(&path, row.to_string()).unwrap();
        let result = command();
        let stdout = String::from_utf8(result.stdout).unwrap();
        assert_eq!(
            result.status.code(),
            Some(if index <= 3 { 0 } else { 2 }),
            "{stdout}"
        );
        if index <= 3 {
            assert!(
                stdout.contains(&format!("WARNING {id} {summary}")),
                "{stdout}"
            );
        } else {
            assert!(stdout.contains(&format!("{id} {summary}")), "{stdout}");
            fs::remove_file(path).unwrap();
        }
    }
}
