#![cfg(unix)]

use serde_json::{json, Value};
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

/// Keep all policy, settings, units and script inventory inside one test directory.
fn cli(home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .env("HOME", home)
        .env("CODEX_HOME", home.join(".codex"))
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env("XDG_STATE_HOME", home.join(".local/state"))
        .args(args)
        .output()
        .unwrap()
}

/// The explicit setup component preserves other hook groups and is idempotent.
#[test]
fn script_gate_setup_preserves_existing_codex_hooks() {
    let fixture = tempfile::tempdir().unwrap();
    let home = fixture.path();
    let path = home.join(".codex/hooks.json");
    fs::create_dir(path.parent().unwrap()).unwrap();
    let existing = json!({"hooks":{"PreToolUse":[{"matcher":"Read","hooks":[
        {"type":"command","command":"/fixture/read-hook"}
    ]}]}});
    fs::write(&path, existing.to_string()).unwrap();
    for action in ["apply", "apply", "check"] {
        let output = cli(home, &["setup", action, "--component", "script-gate-hooks"]);
        assert!(output.status.success(), "{output:?}");
    }
    let settings: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    let hooks = settings["hooks"]["PreToolUse"].as_array().unwrap();
    assert_eq!(hooks.len(), 2);
    assert_eq!(hooks[0], existing["hooks"]["PreToolUse"][0]);
    assert_eq!(
        hooks[1]["hooks"][0]["command"],
        pg_hook::script_gate::HOOK_COMMAND
    );
    let unit =
        fs::read_to_string(home.join(".config/systemd/user/plangraph-script-gate.timer")).unwrap();
    assert!(unit.contains("OnCalendar=hourly"));
}

/// The hourly CLI counts resolved scripts once and reports unreadable inventory.
#[test]
fn script_gate_count_reports_inventory_and_unknown_inputs() {
    let fixture = tempfile::tempdir().unwrap();
    let home = fixture.path();
    for dir in [".config/plangraph", "jobs", "jobs/clone/.git", "units"] {
        fs::create_dir_all(home.join(dir)).unwrap();
    }
    for (filename, content) in [
        ("jobs/repair.sh", "repair fixture\n"),
        ("jobs/runner", "#!/bin/sh\n"),
        ("jobs/rows.json", "{}"),
        ("jobs/clone/inside.sh", "#!/bin/sh\n"),
        ("units/known.service", "[Service]"),
        ("units/extra.timer", "[Timer]"),
    ] {
        fs::write(home.join(filename), content).unwrap();
    }
    let config = json!({
        "host":"fixture",
        "clones":[home.join("jobs/clone")],
        "watch_roots":[home.join("jobs"), home.join("jobs/repair.sh"), home.join("unavailable")],
        "main_checkout":home.join("jobs/clone"),
        "unit_directory":home.join("units"),
        "manifest_units":["known.service"],
    });
    fs::write(
        home.join(".config/plangraph/script-gate.json"),
        config.to_string(),
    )
    .unwrap();
    let output = cli(home, &["script-gate", "count"]);
    assert!(output.status.success(), "{output:?}");
    let count: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(count["script_files"], 2);
    assert_eq!(count["changed_since_yesterday"], 2);
    assert_eq!(count["units_outside_manifest"], 1);
    assert_eq!(count["inventory_complete"], false);
    assert_eq!(count["gate_alive"], false);
    assert!(count["unreadable"].as_u64().unwrap() >= 1);
}
