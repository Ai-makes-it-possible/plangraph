//! The fleet setup components through the installed command: private home and configuration,
//! a scripted `systemctl`, no real user manager.
#![cfg(target_os = "linux")]
use serde_json::json;
use std::{
    fs,
    os::unix::fs::{symlink, PermissionsExt},
};

#[path = "setup_fleet/fixture.rs"]
mod fixture;
use fixture::{row, Fixture};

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
    // Single quotes, a continued line and a value over two lines are read as systemd reads them.
    for text in [
        format!("EARLYOOM_ARGS='--avoid {avoid}'\n"),
        format!("EARLYOOM_ARGS=\"-r 60 \\\n --avoid '{avoid}'\"\n"),
        format!("EARLYOOM_ARGS=\"-r 60\n --avoid '{avoid}'\"\n"),
    ] {
        fs::write(&config, &text).unwrap();
        status("check", 0, "ok");
    }
    // earlyoom compiles a POSIX expression: what only this program understands does not count.
    for regex in [
        "(?i)PLANGRAPH-KEEPE",
        r"\d*plangraph-keepe",
        r"plangraph-keep\p{L}",
    ] {
        fs::write(&config, format!("EARLYOOM_ARGS=\"--avoid '{regex}'\"\n")).unwrap();
        status("check", 1, "missing");
    }
}

#[test]
fn a_reload_that_failed_is_tried_again() {
    let fixture = Fixture::new();
    let name = "user-scope-oom scope.d/10-oom-continue.conf";
    fs::write(fixture.flag("fail-reload"), "").unwrap();
    let rows = fixture.run("apply", "user-scope-oom", 2);
    row(&rows, &format!("{name} reload-failed"));
    // The file is written, but systemd has not read it: a retry may not call it done.
    let rows = fixture.run("apply", "user-scope-oom", 2);
    row(&rows, &format!("{name} reload-failed"));
    fs::remove_file(fixture.flag("fail-reload")).unwrap();
    fs::remove_file(fixture.flag("calls")).unwrap();
    row(
        &fixture.run("apply", "user-scope-oom", 0),
        &format!("{name} ok"),
    );
    assert!(fixture.calls().contains("--user daemon-reload"));

    fixture.run("apply", "fleet-revive", 0);
    fs::write(fixture.flag("fail-reload"), "").unwrap();
    let rows = fixture.run("apply", "fleet-revive", 2);
    row(&rows, "fleet-revive pg-fleet-revive.timer reload-failed");
}

#[test]
fn a_dry_run_names_the_change_and_makes_none() {
    let fixture = Fixture::new();
    let name = "user-scope-oom scope.d/10-oom-continue.conf";
    let target = fixture.unit("scope.d/10-oom-continue.conf");
    row(
        &fixture.dry_run("user-scope-oom"),
        &format!("{name} would-install"),
    );
    assert!(!target.exists());
    fixture.run("apply", "user-scope-oom", 0);
    fs::write(&target, "[Scope]\n").unwrap();
    fs::remove_file(fixture.flag("calls")).unwrap();
    row(
        &fixture.dry_run("user-scope-oom"),
        &format!("{name} would-update"),
    );
    assert_eq!(fs::read_to_string(&target).unwrap(), "[Scope]\n");
    let rows = fixture.dry_run("fleet-revive");
    row(&rows, "fleet-revive pg-fleet-revive.timer would-install");
    assert!(!fixture.unit("pg-fleet-revive.timer").exists());
    for call in ["daemon-reload", "enable", "disable", "start "] {
        assert!(!fixture.calls().contains(call), "{}", fixture.calls());
    }
}

#[test]
fn a_config_is_not_edited_without_a_whole_first_copy() {
    let fixture = Fixture::new();
    fs::create_dir_all(fixture.opencode("")).unwrap();
    let before = "{\"mcp\":{\"b\":{\"enabled\":true}}}";
    let file = fixture.opencode("opencode.json");
    let backup = fixture.opencode("opencode.json.plangraph-before-mcp-off");
    fs::write(&file, before).unwrap();
    let refused = || {
        let rows = fixture.run("apply", "opencode-mcp-off", 2);
        row(&rows, "opencode-mcp-off opencode.json backup-failed");
        assert_eq!(fs::read_to_string(&file).unwrap(), before);
    };
    // What a write that was cut off leaves.
    for partial in ["", "{\"mcp\":{\"b\""] {
        fs::write(&backup, partial).unwrap();
        refused();
    }
    fs::remove_file(&backup).unwrap();
    symlink(&file, &backup).unwrap();
    refused();
    fs::remove_file(&backup).unwrap();
    fixture.run("apply", "opencode-mcp-off", 0);
    assert_eq!(fs::read_to_string(&backup).unwrap(), before);
}
