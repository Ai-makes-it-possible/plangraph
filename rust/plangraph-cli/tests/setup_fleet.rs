//! The fleet setup components through the installed command: private home and configuration,
//! a scripted `systemctl`, no real user manager.
#![cfg(target_os = "linux")]
use pg_worker_core::executable_test_support::write_executable;
use serde_json::{json, Value};
use std::{
    fs,
    os::unix::fs::{symlink, PermissionsExt},
    path::PathBuf,
    process::Command,
};

/// Units are files under `enabled/` and `active/`; every call is recorded.
const SYSTEMCTL: &str = r#"#!/bin/sh
printf '%s\n' "$*" >> "$FIXTURE/calls"
shift
verb=$1
for unit in "$@"; do :; done
case "$verb" in
  show-environment) [ ! -f "$FIXTURE/no-systemd" ] ;;
  daemon-reload) exit 0 ;;
  is-enabled) [ -f "$FIXTURE/enabled/$unit" ] ;;
  is-active) [ -f "$FIXTURE/active/$unit" ] ;;
  enable) : > "$FIXTURE/enabled/$unit"; : > "$FIXTURE/active/$unit" ;;
  disable) /bin/rm -f "$FIXTURE/enabled/$unit" "$FIXTURE/active/$unit" ;;
  stop) /bin/rm -f "$FIXTURE/active/$unit" ;;
  start) [ ! -f "$FIXTURE/fail-start" ] ;;
  *) exit 9 ;;
esac
"#;

struct Fixture {
    root: tempfile::TempDir,
    home: PathBuf,
    config: PathBuf,
}

impl Fixture {
    /// A registered Linux host with the deployment role `keeper`.
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        let config = root.path().join("config");
        for dir in ["home", "config/plangraph", "bin", "enabled", "active"] {
            fs::create_dir_all(root.path().join(dir)).unwrap();
        }
        write_executable(root.path().join("bin/systemctl"), SYSTEMCTL);
        let fixture = Self { root, home, config };
        fixture.registry(json!({}));
        fixture
    }

    /// Write the registry entry of this host with extra settings.
    fn registry(&self, mut env: Value) {
        env["PG_HOST_ROLES"] = json!("keeper");
        let registry = json!({
            "version": 1,
            "self": "tower-1",
            "hosts": [{
                "id": "tower-1", "aliases": [], "transport": "local", "env": env,
                "os": "linux", "state_dir": self.root.path().join("state"),
                "caps": {"max_runs": 1, "max_writers": 1, "max_seats": 1, "max_sessions": 1,
                         "mem_floor_mb": 1024},
                "warmup": {"warmup_s": 1, "ramp_mb": {}}, "session_mb": 1024,
                "roles": ["implement"], "repos": {}
            }]
        });
        fs::write(
            self.config.join("plangraph/hosts.json"),
            registry.to_string(),
        )
        .unwrap();
    }

    /// Run the shipped binary for one component and require its exit code.
    fn run(&self, mode: &str, component: &str, code: i32) -> String {
        let output = Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .env_clear()
            .env("HOME", &self.home)
            .env("XDG_CONFIG_HOME", &self.config)
            .env("PATH", self.root.path().join("bin"))
            .env("FIXTURE", self.root.path())
            .current_dir(self.root.path())
            .args(["setup", mode, "--component", component])
            .output()
            .unwrap();
        let rows = String::from_utf8(output.stdout).unwrap();
        assert_eq!(
            output.status.code(),
            Some(code),
            "{mode} {component}: {rows}"
        );
        rows
    }

    fn calls(&self) -> String {
        fs::read_to_string(self.root.path().join("calls")).unwrap_or_default()
    }

    fn flag(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    fn unit(&self, name: &str) -> PathBuf {
        self.home.join(".config/systemd/user").join(name)
    }

    fn opencode(&self, name: &str) -> PathBuf {
        self.config.join("opencode").join(name)
    }
}

/// Require one exact row.
fn row(rows: &str, expected: &str) {
    assert!(
        rows.lines().any(|line| line == expected),
        "{expected}: {rows}"
    );
}

#[test]
fn user_scopes_go_on_after_a_kill_for_memory() {
    let fixture = Fixture::new();
    let target = fixture.unit("scope.d/10-oom-continue.conf");
    let name = "user-scope-oom scope.d/10-oom-continue.conf";

    row(
        &fixture.run("check", "user-scope-oom", 1),
        &format!("{name} missing"),
    );
    fs::write(fixture.flag("no-systemd"), "").unwrap();
    let rows = fixture.run("apply", "user-scope-oom", 2);
    row(&rows, &format!("{name} no-user-systemd"));
    assert!(!target.exists());
    fs::remove_file(fixture.flag("no-systemd")).unwrap();

    row(
        &fixture.run("apply", "user-scope-oom", 0),
        &format!("{name} installed"),
    );
    assert_eq!(
        fs::read_to_string(&target).unwrap(),
        "[Scope]\nOOMPolicy=continue\n"
    );
    assert!(fixture.calls().contains("--user daemon-reload"));
    row(
        &fixture.run("check", "user-scope-oom", 0),
        &format!("{name} ok"),
    );
    row(
        &fixture.run("apply", "user-scope-oom", 0),
        &format!("{name} ok"),
    );

    fs::write(&target, "[Scope]\nOOMPolicy=stop\n").unwrap();
    row(
        &fixture.run("check", "user-scope-oom", 1),
        &format!("{name} drift"),
    );
    row(
        &fixture.run("apply", "user-scope-oom", 0),
        &format!("{name} updated"),
    );

    fs::remove_file(&target).unwrap();
    symlink(fixture.flag("elsewhere"), &target).unwrap();
    row(
        &fixture.run("apply", "user-scope-oom", 2),
        &format!("{name} unsafe-path"),
    );
    assert!(!fixture.flag("elsewhere").exists());
}

#[test]
fn helper_servers_are_switched_off_and_every_other_byte_stays() {
    let fixture = Fixture::new();
    let rows = fixture.run("check", "opencode-mcp-off", 0);
    row(&rows, "opencode-mcp-off opencode.json absent");
    row(&rows, "opencode-mcp-off config.json absent");

    fs::create_dir_all(fixture.opencode("")).unwrap();
    let before = concat!(
        "{ \"theme\":\"x\",\n",
        "  \"mcp\": {\n",
        "    \"a\": {\n      \"type\": \"local\",\n",
        "      \"environment\": {\"enabled\": \"true\", \"note\": \"} \\\" {\"}\n    },\n",
        "    \"b\": {\"enabled\" :  true, \"url\": \"http://example.invalid\"},\n",
        "    \"c\": {},\n    \"d\": {\"enabled\": false}\n  },\n",
        "  \"agent\": {\"mcp\": {\"e\": {}}}  }\n",
    );
    let after = concat!(
        "{ \"theme\":\"x\",\n",
        "  \"mcp\": {\n",
        "    \"a\": {\n      \"enabled\": false,\n      \"type\": \"local\",\n",
        "      \"environment\": {\"enabled\": \"true\", \"note\": \"} \\\" {\"}\n    },\n",
        "    \"b\": {\"enabled\" :  false, \"url\": \"http://example.invalid\"},\n",
        "    \"c\": {\"enabled\": false},\n    \"d\": {\"enabled\": false}\n  },\n",
        "  \"agent\": {\"mcp\": {\"e\": {}}}  }\n",
    );
    let file = fixture.opencode("opencode.json");
    let backup = fixture.opencode("opencode.json.plangraph-before-mcp-off");
    fs::write(&file, before).unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o640)).unwrap();

    let rows = fixture.run("check", "opencode-mcp-off", 1);
    row(&rows, "opencode-mcp-off opencode.json drift");
    assert!(!backup.exists());
    let rows = fixture.run("apply", "opencode-mcp-off", 0);
    row(&rows, "opencode-mcp-off opencode.json updated");
    assert_eq!(fs::read_to_string(&file).unwrap(), after);
    assert_eq!(fs::read_to_string(&backup).unwrap(), before);
    assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o640);
    assert_eq!(
        backup.metadata().unwrap().permissions().mode() & 0o777,
        0o600
    );
    let rows = fixture.run("check", "opencode-mcp-off", 0);
    row(&rows, "opencode-mcp-off opencode.json ok");

    // Switched on again: repaired, and the first backup stays the only one.
    fs::write(&file, "{\"mcp\":{\"b\":{\"enabled\":true}}}").unwrap();
    fixture.run("apply", "opencode-mcp-off", 0);
    assert_eq!(fs::read_to_string(&backup).unwrap(), before);

    let other = fixture.opencode("config.json");
    for broken in [
        "{ // a comment\n}",
        "[]",
        "{\"mcp\": []}",
        "{\"mcp\": {\"a\": true}}",
    ] {
        fs::write(&other, broken).unwrap();
        for mode in ["check", "apply"] {
            let rows = fixture.run(mode, "opencode-mcp-off", 2);
            row(&rows, "opencode-mcp-off config.json unparseable");
        }
        assert_eq!(fs::read_to_string(&other).unwrap(), broken);
    }
    fs::remove_file(&other).unwrap();

    // The commented form of the file is not edited; naming helper servers there is reported.
    let commented = fixture.opencode("opencode.jsonc");
    fs::write(&commented, "{ // x\n \"mcp\": {}}").unwrap();
    let rows = fixture.run("check", "opencode-mcp-off", 1);
    row(&rows, "opencode-mcp-off opencode.jsonc not-checked");
}

#[test]
fn the_opencode_service_gets_a_lasting_memory_limit() {
    let fixture = Fixture::new();
    let target = fixture.unit("opencode.service.d/50-plangraph-memory.conf");
    let name = "opencode-memory opencode.service";

    row(
        &fixture.run("check", "opencode-memory", 1),
        &format!("{name} missing"),
    );
    row(
        &fixture.run("apply", "opencode-memory", 0),
        &format!("{name} installed"),
    );
    assert_eq!(
        fs::read_to_string(&target).unwrap(),
        "[Service]\nMemoryHigh=3584M\nMemoryMax=3584M\nOOMScoreAdjust=500\n"
    );
    row(
        &fixture.run("check", "opencode-memory", 0),
        &format!("{name} ok"),
    );

    fixture.registry(json!({"PG_OPENCODE_MEMORY_HIGH": "1G", "PG_OPENCODE_MEMORY_MAX": "2G"}));
    row(
        &fixture.run("check", "opencode-memory", 1),
        &format!("{name} drift"),
    );
    row(
        &fixture.run("apply", "opencode-memory", 0),
        &format!("{name} updated"),
    );
    assert_eq!(
        fs::read_to_string(&target).unwrap(),
        "[Service]\nMemoryHigh=1G\nMemoryMax=2G\nOOMScoreAdjust=500\n"
    );

    fixture.registry(json!({"PG_OPENCODE_UNIT": "web-agent.service"}));
    let rows = fixture.run("apply", "opencode-memory", 0);
    row(&rows, "opencode-memory web-agent.service installed");

    for setting in [
        json!({"PG_OPENCODE_MEMORY_MAX": "lots"}),
        json!({"PG_OPENCODE_MEMORY_HIGH": "1G\nExecStart=x"}),
        json!({"PG_OPENCODE_UNIT": "../x.service"}),
    ] {
        fixture.registry(setting);
        let rows = fixture.run("apply", "opencode-memory", 2);
        assert!(rows.contains("invalid-setting"), "{rows}");
    }
}

#[test]
fn the_restart_timer_replaces_the_interim_units_only_once_it_runs() {
    let fixture = Fixture::new();
    let interim = [
        "plangraph-session-revive.timer",
        "plangraph-session-revive.service",
    ];
    let on = |unit: &str| fixture.flag("enabled").join(unit).exists();
    for unit in interim {
        for state in ["enabled", "active"] {
            fs::write(fixture.flag(state).join(unit), "").unwrap();
        }
    }

    let rows = fixture.run("check", "fleet-revive", 1);
    row(&rows, "fleet-revive pg-fleet-revive.service missing");
    row(&rows, "fleet-revive pg-fleet-revive.timer missing");

    // The new pass does not run: the interim units stay on.
    fs::write(fixture.flag("fail-start"), "").unwrap();
    // Twice: the second apply finds the new timer on and still may not switch them off.
    fixture.run("apply", "fleet-revive", 2);
    fixture.run("apply", "fleet-revive", 2);
    assert!(interim.iter().all(|unit| on(unit)));
    assert!(!fixture.calls().contains("disable"));
    fs::remove_file(fixture.flag("fail-start")).unwrap();
    fs::remove_file(fixture.flag("calls")).unwrap();

    let rows = fixture.run("apply", "fleet-revive", 0);
    row(&rows, "fleet-revive pg-fleet-revive.timer active");
    for unit in interim {
        row(&rows, &format!("fleet-revive {unit} switched-off"));
        assert!(!on(unit), "{unit}");
    }
    let calls = fixture.calls();
    let at = |call: &str| {
        calls
            .find(call)
            .unwrap_or_else(|| panic!("{call}: {calls}"))
    };
    assert!(at("enable --now pg-fleet-revive.timer") < at("start pg-fleet-revive.service"));
    assert!(
        at("start pg-fleet-revive.service") < at("disable --now plangraph-session-revive.timer")
    );
    let service = fs::read_to_string(fixture.unit("pg-fleet-revive.service")).unwrap();
    assert!(
        service.contains("session-lifecycle revive --apply"),
        "{service}"
    );
    assert!(service.contains("KillMode=process"), "{service}");

    fs::remove_file(fixture.flag("calls")).unwrap();
    let rows = fixture.run("check", "fleet-revive", 0);
    row(&rows, "fleet-revive pg-fleet-revive.timer active");
    fixture.run("apply", "fleet-revive", 0);
    assert!(
        !fixture.calls().contains("--user enable"),
        "{}",
        fixture.calls()
    );

    // Drift: a changed unit, then an interim timer switched on again.
    fs::write(fixture.unit("pg-fleet-revive.timer"), "[Timer]\n").unwrap();
    let rows = fixture.run("check", "fleet-revive", 1);
    row(&rows, "fleet-revive pg-fleet-revive.timer drift");
    fixture.run("apply", "fleet-revive", 0);
    fs::write(fixture.flag("enabled").join(interim[0]), "").unwrap();
    let rows = fixture.run("check", "fleet-revive", 1);
    row(&rows, &format!("fleet-revive {} drift", interim[0]));

    fs::write(fixture.flag("no-systemd"), "").unwrap();
    let rows = fixture.run("apply", "fleet-revive", 2);
    row(&rows, "fleet-revive pg-fleet-revive.timer no-user-systemd");
    assert!(on(interim[0]));
}

#[test]
fn the_earlyoom_root_step_is_reported_and_never_done() {
    let fixture = Fixture::new();
    let config = fixture.flag("earlyoom");
    fixture.registry(json!({"PG_EARLYOOM_CONFIG": config}));
    let name = "oom-order earlyoom-avoid-keeper";
    let status = |mode, code, status: &str| {
        row(
            &fixture.run(mode, "oom-order", code),
            &format!("{name} {status}"),
        );
    };
    status("check", 1, "missing");
    let avoid = include_str!("../../../deploy/earlyoom/avoid.regex").trim();
    let commented = format!("# EARLYOOM_ARGS=\"--avoid '{avoid}'\"\n");
    let without = format!("{commented}EARLYOOM_ARGS=\"-r 60 --avoid '^claude.*$'\"\n");
    fs::write(&config, &without).unwrap();
    status("apply", 1, "waiting");
    assert_eq!(fs::read_to_string(&config).unwrap(), without);
    fs::write(&config, format!("EARLYOOM_ARGS=\"--avoid '{avoid}'\"\n")).unwrap();
    status("check", 0, "ok");
}
