//! A tick fills the available host slots with file-disjoint batches.
mod feeder_support;

use feeder_support::*;
use plangraph_cli::feeder::tick;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

fn keys(row: &Value, field: &str) -> Vec<String> {
    row[field]
        .as_array()
        .expect("per-slot decisions")
        .iter()
        .map(|batch| batch["item_key"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn dry_run_lists_every_batch_the_live_tick_starts_and_defers_overlapping_work() {
    let items = vec![
        item("AAA-1", 9, &["src/a.rs"]),
        item("OVERLAP-1", 8, &["src/a.rs"]),
        item("BBB-1", 7, &["src/b.rs"]),
        item("CCC-1", 6, &["src/c.rs"]),
    ];
    let mut capacity = facts("coding");
    capacity.free_ram_bytes = 16_000_000_000;
    let expected = ["plangraph:AAA-1", "plangraph:BBB-1", "plangraph:CCC-1"];
    for dry in [true, false] {
        let registry: Arc<Mutex<Registry>> = Arc::default();
        let checkout = pg_worker_core::git_test_support::main_checkout();
        let row = tick(
            &ready(items.clone()),
            &[],
            &capacity,
            &policy(1),
            "rules",
            checkout.path().to_str().unwrap(),
            "/reviews",
            dry,
            &mut Host::new(&registry, &items),
        );
        assert_eq!(row["decision"], if dry { "would_spawn" } else { "spawned" });
        assert_eq!(
            keys(&row, if dry { "would_start" } else { "started" }),
            expected
        );
        assert_eq!(row["slots"], 3);
        assert_eq!(row["stopped"], "no_eligible_item");
        let registry = registry.lock().unwrap();
        if dry {
            assert!(registry.claimed.is_empty());
            for batch in row["would_start"].as_array().unwrap() {
                assert_eq!(batch["card"]["item_key"], batch["item_key"]);
                assert!(batch["brief"].is_string());
            }
        } else {
            assert_eq!(registry.started, expected.map(|key| vec![key]));
            assert_disjoint(&registry);
        }
    }
}

#[test]
fn a_later_launch_failure_stops_the_tick_but_keeps_its_successful_start() {
    let items = vec![
        item("AAA-1", 9, &["src/a.rs"]),
        item("BBB-1", 8, &["src/b.rs"]),
    ];
    let registry = Arc::default();
    let mut host = Host::new(&registry, &items);
    host.fail_start_after = Some(1);
    let row = drive(&ready(items), &mut host, "dell", 1, false);
    assert_eq!(row["decision"], "spawned");
    // The started batch stays reported, and the failure reaches the exit code and oversight.
    assert_eq!(row["error"], true);
    assert_eq!(keys(&row, "started"), ["plangraph:AAA-1"]);
    assert!(row["stopped"].as_str().unwrap().contains("spawner denied"));
    assert_eq!(registry.lock().unwrap().released, ["plangraph:BBB-1"]);
}

#[test]
fn each_dry_run_batch_consumes_one_runs_ram() {
    let items = vec![
        item("AAA-1", 9, &["src/a.rs"]),
        item("BBB-1", 8, &["src/b.rs"]),
        item("CCC-1", 7, &["src/c.rs"]),
    ];
    let registry = Arc::default();
    let row = drive(
        &ready(items.clone()),
        &mut Host::new(&registry, &items),
        "dell",
        1,
        true,
    );
    assert_eq!(
        keys(&row, "would_start"),
        ["plangraph:AAA-1", "plangraph:BBB-1"]
    );
    assert_eq!(row["stopped"], "ram");
    assert!(registry.lock().unwrap().claimed.is_empty());
}

#[test]
fn a_tick_without_time_for_another_slot_stops_and_keeps_its_start() {
    let items = vec![
        item("AAA-1", 9, &["src/a.rs"]),
        item("BBB-1", 8, &["src/b.rs"]),
    ];
    let registry = Arc::default();
    let mut host = Host::new(&registry, &items);
    host.time_left_after = Some(1);
    let row = drive(&ready(items), &mut host, "dell", 1, false);
    assert_eq!(keys(&row, "started"), ["plangraph:AAA-1"]);
    assert_eq!(row["stopped"], "tick_budget");
    assert_eq!(registry.lock().unwrap().epochs.len(), 1);
}

/// Losing the only connector forces a fresh selection before any launch.
#[test]
fn a_dropped_connector_reselects_the_batch_and_never_launches_a_disconnected_pair() {
    let items = vec![
        item("ALPHA-1", 9, &["src/a.rs"]),
        item("BETA-1", 8, &["src/b.rs"]),
        item("CONNECTOR-1", 7, &["src/a.rs", "src/b.rs", "src/extra.rs"]),
    ];
    let registry: Arc<Mutex<Registry>> = Arc::default();
    let other = "plangraph:OTHER";
    registry
        .lock()
        .unwrap()
        .claimed
        .insert(other.into(), vec!["src/extra.rs".into()]);
    let mut host = Host::new(&registry, &items);
    let p = policy(3);
    let mut f = facts("coding");
    f.free_ram_bytes = p.ram_per_run_bytes;
    let checkout = pg_worker_core::git_test_support::main_checkout();
    let row = tick(
        &ready(items),
        &[],
        &f,
        &p,
        "rules",
        checkout.path().to_str().unwrap(),
        "/reviews",
        false,
        &mut host,
    );
    assert_eq!(row["decision"], "spawned", "{row}");
    assert_eq!(row["slots"], 1);
    let state = registry.lock().unwrap();
    assert_eq!(state.started, [["plangraph:ALPHA-1"]]);
    assert_eq!(state.claimed.len(), 2);
    assert!(state.claimed.contains_key("plangraph:ALPHA-1"));
    assert!(state.claimed.contains_key(other));
    assert!(state.released.contains(&"plangraph:CONNECTOR-1".into()));
}

/// A tick that reaches its cutoff before its first attempt never claims.
#[test]
fn no_attempt_begins_after_the_deadline() {
    let items = vec![item("AAA-1", 9, &["src/a.rs"])];
    let registry: Arc<Mutex<Registry>> = Arc::default();
    let mut host = Host::new(&registry, &items);
    host.time_left_after = Some(0);
    let row = drive(&ready(items), &mut host, "coding", 1, false);
    assert_eq!(row["reason"], "tick_budget", "{row}");
    assert!(registry.lock().unwrap().epochs.is_empty());
}

/// An expired attempt cutoff leaves an in-flight batch intact.
#[test]
fn a_begun_batch_is_finished_after_the_deadline_passes_mid_batch() {
    let items = vec![
        item("AAA-1", 9, &["src/a.rs"]),
        item("AAA-2", 8, &["src/b.rs"]),
        item("BBB-1", 7, &["src/c.rs"]),
    ];
    let registry = Arc::default();
    let mut host = Host::new(&registry, &items);
    host.expire_after_first_claim = true;
    let row = drive(&ready(items), &mut host, "coding", 3, false);
    assert_eq!(row["stopped"], "tick_budget", "{row}");
    assert_eq!(
        registry.lock().unwrap().started,
        [["plangraph:AAA-1", "plangraph:AAA-2"]]
    );
}

/// A member blocked after claim cannot be sent to the spawner.
#[test]
fn live_admission_reselects_a_roster_parked_between_claim_and_launch() {
    let items = vec![
        item("AAA-1", 9, &["src/a.rs"]),
        item("AAA-2", 8, &["src/b.rs"]),
    ];
    let registry = Arc::default();
    let mut host = Host::new(&registry, &items);
    host.park_after_claim = Some("plangraph:AAA-1".into());
    let row = drive(&ready(items), &mut host, "coding", 3, false);
    assert_eq!(row["parked"][0]["item_key"], "plangraph:AAA-1");
    let registry = registry.lock().unwrap();
    assert_eq!(registry.started, [vec!["plangraph:AAA-2"]]);
    assert!(!registry.claimed.contains_key("plangraph:AAA-1"));
}

/// A release refusal leaves the original claim attached to its Keeper lease.
#[test]
fn a_failed_release_leaves_the_claim_to_its_lease_and_says_so() {
    let items = vec![item("AAA-1", 9, &["src/a.rs"])];
    let registry: Arc<Mutex<Registry>> = Arc::default();
    let mut host = Host::new(&registry, &items);
    host.fail_start = true;
    host.fail_release = true;
    let row = drive(&ready(items), &mut host, "coding", 1, false);
    assert_eq!(row["decision"], "refused");
    assert_eq!(
        row["skipped"][0]["reason"],
        "release failed: release denied; claim left to keeper lease"
    );
    assert!(registry
        .lock()
        .unwrap()
        .claimed
        .contains_key("plangraph:AAA-1"));
}

#[test]
fn a_batch_whose_claim_runs_out_of_time_releases_what_it_held() {
    let items = vec![
        item("AAA-1", 9, &["src/a.rs"]),
        item("AAA-2", 8, &["src/b.rs"]),
    ];
    let registry = Arc::default();
    let mut host = Host::new(&registry, &items);
    host.unavailable_at = Some("plangraph:AAA-2".into());
    let row = drive(&ready(items), &mut host, "dell", 3, false);
    assert_eq!(row["decision"], "refused");
    assert_eq!(row["error"], true);
    let registry = registry.lock().unwrap();
    assert!(registry.started.is_empty());
    assert_eq!(registry.released, ["plangraph:AAA-1"]);
}

#[test]
fn a_stopped_tick_keeps_the_refusals_of_its_stop() {
    let items = vec![
        item("AAA-1", 9, &["src/a.rs"]),
        item("BBB-1", 8, &["src/b.rs"]),
    ];
    let registry = Arc::default();
    let mut host = Host::new(&registry, &items);
    let p = policy(1);
    let mut f = facts("dell");
    f.free_ram_bytes = p.ram_per_run_bytes;
    let checkout = pg_worker_core::git_test_support::main_checkout();
    let row = tick(
        &ready(items),
        &[],
        &f,
        &p,
        "rules",
        checkout.path().to_str().unwrap(),
        "/reviews",
        false,
        &mut host,
    );
    assert_eq!(keys(&row, "started"), ["plangraph:AAA-1"]);
    assert_eq!(row["stopped"], "ram");
    assert_eq!(row["refusals"], json!(["ram"]));
}
