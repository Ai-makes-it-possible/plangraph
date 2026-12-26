use super::*;

/// A pinned checkout can be measured even without a configured worktree mount list.
#[test]
fn probe_measures_the_pinned_checkout_filesystem() {
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
    let fleet = Fleet::new(&[]);
    let path = fleet.root.path().to_str().unwrap();
    let encoded = URL_SAFE_NO_PAD.encode(path);
    let probe = choice(&mut fleet.command(&[
        "probe",
        "--json",
        "--work-cwd",
        &encoded,
        "--host-id",
        "origin",
    ]));
    assert_eq!(probe["work_drive"], path);
    assert!(probe["work_free_bytes"].is_u64(), "{probe}");
}

/// The local readings and the real probe reply count the same registry-owned runs.
#[test]
#[cfg(target_os = "linux")]
fn place_live_and_refresh_use_the_probe_run_directory() {
    let fleet = Fleet::new(&[]);
    let folder = fleet.root.path().join("registry-state/runs/run-fixture");
    fs::create_dir_all(&folder).unwrap();
    fs::write(
        folder.join("record.json"),
        json!({
            "run_id":"run-fixture","status":"running","run_kind":"native-codex","role":"implement"
        })
        .to_string(),
    )
    .unwrap();
    let abandoned = fleet.root.path().join("registry-state/runs/run-abandoned");
    fs::create_dir_all(&abandoned).unwrap();
    let abandoned = abandoned.join("record.json");
    let record = json!({"run_id":"run-abandoned","status":"running","role":"implement",
        "run_kind":"native-codex","pid":i32::MAX,"pid_start":1})
    .to_string();
    fs::write(&abandoned, &record).unwrap();
    let state = fleet.root.path().join(".local/state/plangraph");
    let command = |args: &[&str]| {
        let mut command = fleet.command(args);
        command
            .env_remove("PLANGRAPH_SPAWN_STATE")
            .env_remove("XDG_STATE_HOME");
        command
    };
    let reply = choice(&mut command(&["probe", "--json", "--host-id", "origin"]));
    assert_eq!(reply["writers_running"], 1, "{reply}");
    assert_eq!(fs::read_to_string(&abandoned).unwrap(), record);
    let live = choice(&mut command(&[
        "place",
        "--live",
        "--class",
        "writer",
        "--hosts",
        "origin",
        "--run-id",
        "run-count",
    ]));
    assert!(
        live["inputs"]["origin"]
            .as_str()
            .unwrap()
            .contains("writers_running=1"),
        "{live}"
    );
    choice(&mut command(&["place", "--refresh"]));
    let path = state.join("placement-shadow/implement-live.json");
    let request: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    assert_eq!(
        request["hosts"][0]["writers_running"],
        reply["writers_running"]
    );
    assert_eq!(fs::read_to_string(abandoned).unwrap(), record);
}

/// A failure before probing is recorded as unavailable rather than as a start.
#[test]
fn place_live_logs_an_alarm_for_an_invalid_candidate() {
    let fleet = Fleet::new(&["worker"]);
    let error = fleet
        .place("research", "unknown", "run-fixture")
        .output()
        .unwrap();
    assert!(!error.status.success());
    assert!(String::from_utf8_lossy(&error.stderr).contains("placement_unavailable"));
    let rows = decisions(fleet.root.path());
    assert_eq!(rows[0]["alarm"], "placement_unavailable");
    assert!(rows[0]["decision"]["host"].is_null());
}

/// One invalid profile stays local and an effective disk floor reaches the live command.
#[test]
fn places_with_per_host_profile_limits() {
    let fleet = Fleet::new(&["limited", "broken", "room"]);
    for id in ["limited", "broken", "room"] {
        fleet.host(id, 0.0, 0, 0, Some(80 << 30));
    }
    let root = fleet.root.path();
    let profiles = root.join("configuration/hosts");
    fs::create_dir_all(&profiles).unwrap();
    fs::write(
        profiles.join("limited.toml"),
        "host='limited'\n[limits]\nmin_free_gb=100\n",
    )
    .unwrap();
    fs::write(profiles.join("broken.toml"), "[").unwrap();
    let path = root.join("config/plangraph/hosts.json");
    let mut registry: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    registry["hosts"][0]["repos"]["plangraph"] = json!({
        "root":root,"worktrees_root":root,"remote":"origin","import_roots":[],"cache_env":{}
    });
    fs::write(path, registry.to_string()).unwrap();
    for (id, detail) in [
        ("limited", "work disk"),
        ("broken", "invalid placement profile"),
    ] {
        let refusal = choice(&mut fleet.place("reviewer", id, &format!("run-{id}")));
        assert!(
            refusal["refusals"][0]["reason"]
                .as_str()
                .unwrap()
                .contains(detail),
            "{refusal}"
        );
    }
    assert_eq!(
        choice(&mut fleet.place("reviewer", "room", "run-room"))["host"],
        "room"
    );
}

/// An unwritable optional or default journal still returns its committed admission.
#[test]
fn log_failure_preserves_the_choice() {
    for optional in [true, false] {
        let fleet = Fleet::new(&["worker"]);
        fleet.host("worker", 0.0, 0, 0, Some(80 << 30));
        let mut command = fleet.place("writer", "worker", "run-fixture");
        if optional {
            command.arg("--log").arg(fleet.root.path());
        } else {
            fs::create_dir(fleet.root.path().join("placement")).unwrap();
            fs::create_dir(fleet.root.path().join("placement/decisions.jsonl")).unwrap();
        }
        let output = command.output().unwrap();
        assert!(output.status.success(), "{output:?}");
        let answer: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(answer["host"], "worker");
        assert!(String::from_utf8_lossy(&output.stderr).contains("placement decision journal"));
        assert!(fleet.root.path().join("admission-ledger.json").is_file());
    }
}
