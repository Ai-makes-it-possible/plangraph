//! Exercise failed evidence writes and carryover through the rollout cycle.

use super::*;

/// Construct a cycle with a real local evidence store and an independent shared marker store.
fn test_config(home: &Path) -> super::super::Config {
    serde_json::from_value(serde_json::json!({
        "repo": home,
        "shared_state": home,
        "github_repo": "example/fixture",
        "host": "fixture",
        "canary": "fixture",
        "whoami": [],
        "spawn": []
    }))
    .unwrap()
}

#[test]
/// A failed journal save still publishes the new finding, even behind a proven delivery.
fn failed_probe_save_still_reports_the_unverified_observation() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    fs::create_dir_all(state_path(home)).unwrap();
    let boundary: Boundary = serde_json::from_value(serde_json::json!({
        "unit": "fixture.service",
        "boot": "fixture-boot",
        "since_us": 1,
        "before": null
    }))
    .unwrap();
    Evidence {
        pending: None,
        probes: vec![Probe {
            candidate: "candidate".into(),
            boundary: boundary.clone(),
            delivery: Some(Delivery::Failed),
        }],
    }
    .save(home)
    .unwrap();
    let config = test_config(home);
    let cycle = Cycle {
        config: &config,
        home,
        sha: "candidate".into(),
        step: "unit-health",
        dry_run: false,
        unit_health: UnitHealth::default(),
    };
    let unresolved = [(boundary, "manager unavailable")];
    cycle.record_unresolved(&unresolved, |evidence| {
        assert_eq!(evidence.probes.len(), 2);
        assert!(evidence.probes[0].delivery.is_some());
        assert!(evidence.probes[1].delivery.is_none());
        Err("fixture journal write failure".into())
    });
    assert_eq!(Evidence::load(home).unwrap().probes.len(), 1);
    let inbox = fs::read_dir(state_path(home).join("oversight/inbox/attended-impl/open"))
        .unwrap()
        .map(|entry| fs::read_to_string(entry.unwrap().path()).unwrap())
        .collect::<String>();
    assert!(inbox.contains("NOT VERIFIED fixture.service: manager unavailable"));
}

#[test]
/// A clear or replacement leaves the older local failure record ineligible for reuse.
fn pending_failure_reuse_requires_the_live_generation() {
    let shared = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    fs::create_dir_all(state_path(home)).unwrap();
    let config = test_config(home);
    let mut cycle = Cycle {
        config: &config,
        home,
        sha: "candidate".into(),
        step: "unit-health",
        dry_run: false,
        unit_health: UnitHealth::default(),
    };
    let path = shared.path().join("candidate.pending");
    let first = markers::record_failure(
        shared.path(),
        "candidate",
        "unit-health: fixture.service",
        Some("base"),
    )
    .unwrap()
    .1
    .unwrap();
    Evidence {
        pending: Some(Pending {
            candidate: "candidate".into(),
            prior: "base".into(),
            generation: first.clone(),
            failures: BTreeMap::from([("fixture.service".into(), "original-invocation".into())]),
        }),
        probes: Vec::new(),
    }
    .save(home)
    .unwrap();
    assert_eq!(
        cycle.carryover(shared.path(), "base", Some("base")),
        BTreeMap::from([("fixture.service".into(), "original-invocation".into())])
    );
    assert!(cycle
        .carryover(shared.path(), "stale", Some("base"))
        .is_empty());
    assert!(cycle.carryover(shared.path(), "base", None).is_empty());
    cycle.sha = "another-candidate".into();
    assert!(cycle
        .carryover(shared.path(), "base", Some("base"))
        .is_empty());
    cycle.sha = "candidate".into();
    let eligible = || {
        !cycle
            .carryover(shared.path(), "base", Some("base"))
            .is_empty()
    };
    markers::clear_pending(shared.path(), "candidate").unwrap();
    assert!(!eligible());
    for row in [
        "legacy health marker",
        "pending generation: malformed",
        "pending generation: AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
    ] {
        fs::write(&path, row).unwrap();
        assert!(!eligible());
    }
    markers::clear_pending(shared.path(), "candidate").unwrap();
    let second = markers::record_failure(
        shared.path(),
        "candidate",
        "unit-health: fixture.service",
        Some("base"),
    )
    .unwrap()
    .1
    .unwrap();
    assert_ne!(first, second);
    assert!(!eligible());
    fs::write(&path, format!("pending generation: {first}")).unwrap();
    fs::write(state_path(home).join("rollout-unit-evidence.json"), b"{").unwrap();
    assert!(!eligible());
}
