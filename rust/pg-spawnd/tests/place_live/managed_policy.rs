use super::{
    managed::{admit_request, local_fleet},
    *,
};

/// Change one probe's measured native writer occupancy without changing readiness.
fn occupancy(fleet: &Fleet, host: &str, running: u64, places: u64) {
    let path = fleet.root.path().join(format!("{host}.json"));
    let mut probe: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    probe["writers_running"] = json!(running);
    probe["writer_places"] = json!(places);
    fs::write(path, probe.to_string()).unwrap();
}

/// A controller with a writer ramp and room is a local fallback for a full worker.
#[test]
fn managed_native_writer_uses_controller_last_and_waits_when_full() {
    let (fleet, _) = local_fleet(&["worker"]);
    let registry = fleet.root.path().join("config/plangraph/hosts.json");
    let mut hosts: Value = serde_json::from_slice(&fs::read(&registry).unwrap()).unwrap();
    hosts["hosts"][0]["roles"] = json!(["orchestrate", "session"]);
    hosts["hosts"][0]["warmup"]["ramp_mb"] = json!({"session":1024});
    hosts["hosts"][0]["orchestration_only"] = json!(true);
    fs::write(&registry, hosts.to_string()).unwrap();
    fleet.host("worker", 0.0, 0, 0, Some(80 << 30));
    occupancy(&fleet, "worker", 0, 1);
    occupancy(&fleet, "origin", 0, 2);
    let request = json!(["implement", "origin", null, {"worker":null}, null, true,
        [{"run_kind":"native-codex"}, "implement"], null, true, null, [1024, 1024]]);
    let pid = std::process::id().to_string();
    let admit = || admit_request(&fleet, &registry, &pid, &request);
    let first = admit();
    assert_eq!(first["host"], "worker", "{first}");

    occupancy(&fleet, "worker", 1, 1);
    let fallback = admit();
    assert_eq!(fallback["host"], "origin", "{fallback}");

    occupancy(&fleet, "origin", 2, 2);
    let choice = admit();
    assert!(choice["host"].is_null(), "{choice}");
    assert_eq!(choice["wait_for_writer_place"], true);
    let reason = choice["reason"].as_str().unwrap();
    assert!(reason.contains("origin: no_writer_place"), "{reason}");
    assert!(reason.contains("worker: no_writer_place"), "{reason}");

    occupancy(&fleet, "worker", 0, 1);
    assert_eq!(admit()["host"], "worker");
    assert!(!fleet.root.path().join("admission-ledger.json").exists());
}

/// Dry-run build reviews require a registered worker with fresh work and Cargo disk readings.
#[test]
fn managed_build_review_preview_excludes_controllers_and_full_disks() {
    let (fleet, repo) = local_fleet(&["controller", "worker"]);
    let registry = fleet.root.path().join("config/plangraph/hosts.json");
    let mut hosts: Value = serde_json::from_slice(&fs::read(&registry).unwrap()).unwrap();
    hosts["hosts"][1]["orchestration_only"] = json!(true);
    fs::write(&registry, hosts.to_string()).unwrap();
    fleet.host("controller", 0.0, 0, 0, Some(80 << 30));
    fleet.host("worker", 0.0, 0, 0, Some(80 << 30));
    let worker = fleet.root.path().join("worker.json");
    let mut probe: Value = serde_json::from_slice(&fs::read(&worker).unwrap()).unwrap();
    let pid = std::process::id().to_string();
    let request = json!(["review", "origin", "origin unavailable",
        {"controller":null, "worker":null}, repo, true,
        [{"review_workspace":true}, "review"], null, false]);
    let admit = || admit_request(&fleet, &registry, &pid, &request);
    assert_eq!(admit()["host"], "worker");
    assert!(!fleet.root.path().join("admission-ledger.json").exists());

    probe["cargo_free_bytes"] = json!(0);
    fs::write(&worker, probe.to_string()).unwrap();
    let choice = admit();
    assert!(choice["host"].is_null(), "{choice}");
    let reason = choice["reason"].as_str().unwrap();
    assert!(
        reason.contains("controller: review workspace requires a registered worker host"),
        "{reason}"
    );
    assert!(reason.contains("worker: cargo disk"), "{reason}");
}

/// Refusal before the chooser runs still carries the requested card's identity.
#[test]
fn managed_registry_refusal_names_the_card() {
    let (fleet, _) = local_fleet(&[]);
    let registry = fleet.root.path().join("config/plangraph/hosts.json");
    fs::write(&registry, "{}").unwrap();
    let card = json!({"diff_ref":{"head":"fixture-head"}});
    let request = json!(["implement", "origin", null, {}, null, false, [card], null]);
    let receipt = admit_request(&fleet, &registry, &std::process::id().to_string(), &request);
    assert_eq!(receipt["receipt"]["status"], "refused");
    assert_eq!(receipt["receipt"]["diff_head"], "fixture-head");
    assert_eq!(receipt["receipt"]["card_hash"].as_str().unwrap().len(), 64);
}
