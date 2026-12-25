use pg_worker_core::{
    fleet_series::{self, Sample},
    host_readiness::{Record, WRITER_SANDBOX},
};
use serde_json::{json, Value};
use std::{
    fs,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};
/// The local host is excluded and the other has no SSH route, so nothing can be launched.
#[test]
fn a_repo_in_a_subfolder_gives_placement_the_shares_of_its_checkout() {
    let tmp = tempfile::tempdir().unwrap();
    let checkout = pg_worker_core::git_test_support::main_checkout();
    let hosts = checkout.path().join("configuration/hosts");
    let below = checkout.path().join("rust/below");
    fs::create_dir_all(&hosts).unwrap();
    fs::create_dir_all(&below).unwrap();
    fs::write(
        hosts.join("station.toml"),
        "host = \"station\"\n[fleet_share]\ntasks_max = 0\n",
    )
    .unwrap();
    let mut registry: Value = serde_json::from_str(include_str!(
        "../../../docs/schemas/examples/hosts.example.json"
    ))
    .unwrap();
    let base = registry["hosts"][0].clone();
    registry["self"] = "worker".into();
    registry["hosts"] = ["worker", "station"]
        .iter()
        .map(|id| {
            let mut row = base.clone();
            row["id"] = (*id).into();
            row["aliases"] = json!([]);
            row["transport"] = "local".into();
            let fields = row.as_object_mut().unwrap();
            fields.remove("ssh_target");
            fields.remove("wsl_distro");
            row
        })
        .collect();
    let registry_path = tmp.path().join("hosts.json");
    fs::write(&registry_path, registry.to_string()).unwrap();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    Record {
        host: "station".into(),
        sandbox: WRITER_SANDBOX.into(),
        checked_at: now,
        errors: vec![],
        profile_drift: vec![],
        sandbox_status: pg_worker_core::host_readiness::SandboxStatus::from_probe(Ok(())),
        postgres_test_fixture: None,
    }
    .save(tmp.path())
    .unwrap();
    fleet_series::append(
        &tmp.path().join("fleet"),
        &mut Sample {
            host: "station".into(),
            ts: now,
            mem_avail_mb: Some(16000),
            cpu_load: Some(1.0),
            cores: 12,
            reachable: true,
            ..Sample::default()
        },
    )
    .unwrap();
    let request = tmp.path().join("request.json");
    fs::write(
        &request,
        json!({"card":{"repo":below},"prompt":"fixture","role":"implement"}).to_string(),
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_pg-package-host"))
        .current_dir(tmp.path())
        .env("HOME", tmp.path())
        .env_remove("PLANGRAPH_SPAWN_ITEM")
        .arg("--registry")
        .arg(&registry_path)
        .arg("--state")
        .arg(tmp.path())
        .args(["--exclude-host", "worker"])
        .arg("--spawn")
        .arg(&request)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    let value: Value = serde_json::from_slice(&out.stdout).expect(&stderr);
    let refusals = value["refusals"].as_array().unwrap();
    let reason = refusals
        .iter()
        .find(|refusal| refusal["host"] == "station")
        .unwrap()["reason"]
        .as_str()
        .unwrap();
    assert!(reason.contains("fleet_share.tasks_max"), "{reason}");
}

#[test]
fn busy_fleet_queues_with_persisted_refusals_without_any_launch() {
    let tmp = tempfile::tempdir().unwrap();
    let mut registry: Value = serde_json::from_str(include_str!(
        "../../../docs/schemas/examples/hosts.example.json"
    ))
    .unwrap();
    let base = registry["hosts"][0].clone();
    let ids = ["worker", "station", "orchestrator"];
    registry["self"] = "worker".into();
    registry["hosts"] = ids
        .iter()
        .map(|id| {
            let mut row = base.clone();
            row["id"] = (*id).into();
            row["aliases"] = json!([]);
            row
        })
        .collect();
    let registry_path = tmp.path().join("hosts.json");
    fs::write(&registry_path, registry.to_string()).unwrap();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    for id in ids {
        if id != "station" {
            Record {
                host: id.into(),
                sandbox: WRITER_SANDBOX.into(),
                checked_at: now,
                errors: vec![],
                profile_drift: vec![],
                sandbox_status: pg_worker_core::host_readiness::SandboxStatus::from_probe(Ok(())),
                postgres_test_fixture: None,
            }
            .save(tmp.path())
            .unwrap();
        }
        fleet_series::append(
            &tmp.path().join("fleet"),
            &mut Sample {
                host: id.into(),
                ts: now,
                mem_avail_mb: Some(16000),
                cpu_load: Some(33.0),
                cores: 12,
                reachable: true,
                ..Sample::default()
            },
        )
        .unwrap();
    }
    let request = tmp.path().join("request.json");
    fs::write(
        &request,
        json!({"card":{"x":1},"prompt":"fixture","role":"implement"}).to_string(),
    )
    .unwrap();
    // Drive both requests through the same package command.
    let spawn = || {
        Command::new(env!("CARGO_BIN_EXE_pg-package-host"))
            .current_dir(tmp.path())
            .env("HOME", tmp.path())
            .env_remove("PLANGRAPH_SPAWN_ITEM")
            .arg("--registry")
            .arg(&registry_path)
            .arg("--state")
            .arg(tmp.path())
            .arg("--spawn")
            .arg(&request)
            .output()
            .unwrap()
    };
    let out = spawn();
    assert_eq!(
        out.status.code(),
        Some(5),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let value: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(value["queued"], true);
    let refusals = value["refusals"].as_array().unwrap();
    assert_eq!(refusals.len(), 3);
    assert_eq!(refusals[0]["reason"], "load gate");
    assert_eq!(refusals[1]["reason"], "missing readiness");
    assert_eq!(
        fs::read_dir(tmp.path().join("overflow")).unwrap().count(),
        1
    );
    fs::write(
        &request,
        json!({
            "card":{"requires_postgres_test_fixture":true},
            "prompt":"fixture","role":"implement"
        })
        .to_string(),
    )
    .unwrap();
    let out = spawn();
    assert_eq!(out.status.code(), Some(5));
    let outcome: Value = serde_json::from_slice(&out.stdout).unwrap();
    for refusal in outcome["refusals"].as_array().unwrap() {
        assert!(refusal["reason"]
            .as_str()
            .unwrap()
            .starts_with("postgres_test_fixture_unavailable:"));
    }

    let (_, input) = include_str!("../../pg-spawnd/tests/fixtures/feeder-batch-input.txt")
        .split_once('\n')
        .unwrap();
    let mut batch: Value = serde_json::from_str(input).unwrap();
    batch["items"] = json!([]);
    fs::write(
        &request,
        json!({"card":{},"prompt":format!("{}{batch}",
        pg_worker_core::writer_batch_input::PREFIX)})
        .to_string(),
    )
    .unwrap();
    let empty = spawn();
    assert_eq!(empty.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&empty.stderr).contains("requires at least one item"));

    // A keyed request needs a verified checkout, even when its explicit bit is false.
    for card in [
        json!({"item_key":"plangraph:REQUIRED"}),
        json!({"repo":tmp.path().join("absent"),"item_key":"plangraph:REQUIRED"}),
        json!({"repo":7,"item_key":"plangraph:REQUIRED"}),
        json!({"item_key":7}),
        json!({"item_keys":["plangraph:REQUIRED","bad"]}),
    ] {
        fs::write(&request, json!({"card":card,"prompt":""}).to_string()).unwrap();
        let out = spawn();
        assert_eq!(out.status.code(), Some(1), "{card}: {out:?}");
        assert!(out.stdout.is_empty(), "invalid input reached ranking");
    }

    let checkout = pg_worker_core::git_test_support::main_checkout();
    let subdir = checkout.path().join("docs/specs");
    fs::create_dir_all(&subdir).unwrap();
    fs::write(
        subdir.join("REQUIRED.1.card.yaml"),
        r#"
project: plangraph
cards:
  REQUIRED.1:
    check_cmd: test -n "$PLANGRAPH_TEST_PG_DSN"
"#,
    )
    .unwrap();
    for args in [
        &["add", "docs"][..],
        &["commit", "-qm", "fixture requirement"][..],
        &["update-ref", "refs/remotes/origin/main", "HEAD"][..],
    ] {
        assert!(pg_worker_core::git_test_support::command(checkout.path())
            .args(args)
            .status()
            .unwrap()
            .success());
    }
    fs::write(&request, json!({
        "card":{"repo":subdir,"item_key":"plangraph:plangraph:REQUIRED.1","requires_postgres_test_fixture":false},
        "prompt":""
    }).to_string()).unwrap();
    let output = spawn();
    assert_eq!(output.status.code(), Some(5));
    let decision: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(decision["refusals"]
        .as_array()
        .unwrap()
        .iter()
        .all(|row| row["reason"]
            .as_str()
            .unwrap()
            .starts_with("postgres_test_fixture_unavailable:")));
}
