use super::*;
use crate::admission::{self, shadow, Choice};

/// Recheck after history sync and directly before request rename, preserving fresh evidence.
#[test]
fn publication_retains_precision_and_refuses_expiry_during_writes() {
    for phase in ["fresh", "history", "request sync"] {
        let state = tempfile::tempdir().unwrap();
        let state = state.path();
        let history = state.join("fleet/fern.ndjson");
        let request = state.join("placement-shadow/implement.json");
        let registry = registry(&[entry(state, "fern", "local")]);
        let initial = Duration::new(1600, 50_000_000);
        let expired = Duration::new(1600, 900_000_000);
        let crossed = Cell::new(false);
        let clock = || {
            if (phase == "history" && history.is_file())
                || (phase == "request sync" && crate::run::record_io::synced(&request))
            {
                crossed.set(true);
            }
            if crossed.get() {
                expired
            } else {
                initial
            }
        };
        let checked = DateTime::from_timestamp(1000, 100_000_000).unwrap();
        let parsed_at = DateTime::from_timestamp(1600, 50_000_000).unwrap();
        let snapshot = json!({"probe":{"host_id":"fern","os":"linux","mem_total_mb":10,
            "mem_available_mb":8,"swap_total_mb":0,"swap_free_mb":0,"cpus":1,"ts_ms":1600000},
            "runs":1,"ready":0,"running_writers":1,"sessions":[],"top_rss":[],
            "state_disk_free_bytes":100});
        publish_checked(
            state,
            &registry,
            clock,
            |_| Ok(serde_json::from_value::<Snapshot>(snapshot.clone()).unwrap()),
            |host| {
                parse_ready(&report("fern", checked), host, parsed_at)
                    .map_err(|err| err.to_string())
            },
        )
        .unwrap();
        let persisted = read_json(&request).unwrap();
        let row = &persisted["hosts"][0];
        assert_eq!(row["host"], "fern");
        assert_eq!(row["ts"], 1600);
        assert_eq!(row["mem_available_mb"], 8);
        assert_eq!(crossed.get(), phase != "fresh");
        if phase == "fresh" {
            assert_eq!(row["capabilities"]["checked_at"], 1000);
            assert_eq!(row["capabilities"]["checked_at_subsec_nanos"], 100_000_000);
            assert_eq!(row["state_disk_free_bytes"], 100);
            assert_eq!(row["work_free_bytes"], 2_u64 << 30);
            assert_eq!(row["cargo_free_bytes"], 321);
        } else {
            for field in [
                "capabilities",
                "state_disk_free_bytes",
                "work_free_bytes",
                "cargo_free_bytes",
            ] {
                assert!(row[field].is_null(), "{phase}: {row}");
            }
            assert_eq!(row["readiness_refusal"], "unknown: readiness 601 s old");
        }
    }
}

/// A snapshot that is fresh when collected but older than the limit by publication is withheld.
#[test]
fn publication_refuses_a_snapshot_that_expires_during_writes() {
    let state = tempfile::tempdir().unwrap();
    let state = state.path();
    let history = state.join("fleet/fern.ndjson");
    let request = state.join("placement-shadow/implement.json");
    let registry = registry(&[entry(state, "fern", "local")]);
    let crossed = Cell::new(false);
    let clock = || {
        if history.is_file() {
            crossed.set(true);
        }
        Duration::new(if crossed.get() { 1722 } else { 1600 }, 0)
    };
    let checked = DateTime::from_timestamp(1500, 0).unwrap();
    let parsed_at = DateTime::from_timestamp(1600, 0).unwrap();
    let snapshot = json!({"probe":{"host_id":"fern","os":"linux","mem_total_mb":10,
        "mem_available_mb":8,"swap_total_mb":0,"swap_free_mb":0,"cpus":1,"ts_ms":1600000},
        "runs":1,"ready":0,"running_writers":1,"sessions":[],"top_rss":[],
        "state_disk_free_bytes":100});
    publish_checked(
        state,
        &registry,
        clock,
        |_| Ok(serde_json::from_value::<Snapshot>(snapshot.clone()).unwrap()),
        |host| {
            parse_ready(&report("fern", checked), host, parsed_at).map_err(|err| err.to_string())
        },
    )
    .unwrap();
    assert!(crossed.get());
    let persisted = read_json(&request).unwrap();
    let row = &persisted["hosts"][0];
    assert_eq!(row["ts"], 1600);
    assert_eq!(row["observation_error"], "unknown: reading 122 s old");
    for field in [
        "mem_available_mb",
        "running_writers",
        "capabilities",
        "state_disk_free_bytes",
        "work_free_bytes",
    ] {
        assert!(row[field].is_null(), "{field}: {row}");
    }
}

/// Publish observations and RFC 3339 readiness through the collector's normal projection.
fn collect(
    state: &Path,
    registry: &HostRegistry,
    clock: impl Fn() -> Duration,
    checked_at: DateTime<Utc>,
    writers: impl Fn(&HostEntry) -> Option<u64> + Sync,
) {
    publish_checked(
        state,
        registry,
        clock,
        |host| {
            Ok(serde_json::from_value::<Snapshot>(json!({
                "probe":{"host_id":host.id,"os":"linux","mem_total_mb":32000,
                    "mem_available_mb":16000,"swap_total_mb":0,"swap_free_mb":0,"cpus":8,
                    "load1":2.0,"psi_mem_avg10":0.1,"ts_ms":1600000},
                "running_writers":writers(host),"runs":0,"ready":0,"sessions":[],"top_rss":[],
                "state_disk_free_bytes":200_u64 << 30,"swap_in_pages_per_s":0.0
            }))
            .unwrap())
        },
        |host| {
            let mut row = report(&host.id, checked_at);
            for key in [
                "tools_ok",
                "tokens_ok",
                "trust_ok",
                "keeper_ok",
                "run_root_ok",
            ] {
                row[key] = json!(true);
            }
            row["disk_free_gb"] = json!(300);
            parse_ready(&row, host, DateTime::from_timestamp(1600, 0).unwrap())
                .map_err(|error| error.to_string())
        },
    )
    .unwrap();
}

/// Each reader must honor the original sweep instant on both sides of the exact cutoff.
#[test]
fn collector_output_preserves_precision_for_both_shadow_readers() {
    let tmp = tempfile::tempdir().unwrap();
    let state = tmp.path();
    let registry = registry(&[entry(state, "fern", "local")]);
    for nanos in [250_000_000, 800_000_000] {
        let checked = DateTime::from_timestamp(1000, nanos).unwrap();
        collect(
            state,
            &registry,
            || Duration::from_secs(1600),
            checked,
            |_| Some(0),
        );
        let at = DateTime::from_timestamp(1600, nanos).unwrap();
        for (instant, fresh) in [
            (DateTime::from_timestamp(1600, 250_000_000).unwrap(), true),
            (at, true),
            (at + chrono::TimeDelta::nanoseconds(1), false),
        ] {
            let feeder = shadow::read_for_feeder(state, || Ok(registry.clone()), || instant);
            let dispatch =
                shadow::read_precise(state, "implement", || Ok(registry.clone()), || instant);
            for request in [feeder, dispatch] {
                let request = request.unwrap().unwrap();
                let choice = admission::decide(&request).unwrap();
                if fresh {
                    assert_eq!(request.hosts[0].work_free_bytes, Some(300_u64 << 30));
                    assert_eq!(
                        choice.host.as_deref(),
                        Some("fern"),
                        "{instant}: {choice:?}"
                    );
                } else {
                    assert_eq!(choice.host, None, "{instant}: {choice:?}");
                    assert_eq!(choice.refusals[0].reason, "unknown: readiness 601 s old");
                }
            }
        }
    }
}

/// One malformed readiness timestamp leaves the other host eligible for both readers.
#[test]
fn malformed_whole_readiness_timestamp_leaves_the_valid_peer_eligible() {
    let tmp = tempfile::tempdir().unwrap();
    let state = tmp.path();
    let registry = registry(&[entry(state, "fern", "local"), entry(state, "cedar", "ssh")]);
    let checked = DateTime::from_timestamp(1500, 0).unwrap();
    collect(
        state,
        &registry,
        || Duration::from_secs(1600),
        checked,
        |_| Some(0),
    );
    let file = state.join("placement-shadow/implement.json");
    let clean = read_json(&file).unwrap();
    let now = DateTime::from_timestamp(1600, 0).unwrap();
    for invalid in [None, Some(json!("1500")), Some(json!(1500.5))] {
        let mut wire = clean.clone();
        let ready = wire["hosts"][0]["capabilities"].as_object_mut().unwrap();
        if let Some(value) = invalid {
            ready.insert("checked_at".to_owned(), value);
        } else {
            ready.remove("checked_at");
        }
        fs::write(&file, wire.to_string()).unwrap();
        for request in [
            shadow::read_for_feeder(state, || Ok(registry.clone()), || now),
            shadow::read(state, "implement", 1600, || Ok(registry.clone())),
        ] {
            let request = request.unwrap().unwrap();
            let choice = admission::decide(&request).unwrap();
            assert_eq!(choice.host.as_deref(), Some("cedar"), "{choice:?}");
            assert_eq!(choice.refusals[0].reason, "invalid host-ready checked_at");
            assert!(request.hosts[0].capabilities.is_none());
            assert!(request.hosts[0].state_disk_free_bytes.is_none());
        }
    }
}

/// A staging expiry uses the same registry policy and refusal as a collection-time expiry.
#[test]
fn stale_snapshot_replaces_occupancy_closure_with_policy() {
    let tmp = tempfile::tempdir().unwrap();
    let state = tmp.path();
    let file = state.join("placement-shadow/implement.json");
    let mut disabled = entry(state, "juniper", "ssh");
    disabled["writer_places"] = json!(0);
    let registry = registry(&[
        entry(state, "fern", "local"),
        entry(state, "cedar", "ssh"),
        disabled,
    ]);
    let checked = DateTime::from_timestamp(1500, 0).unwrap();
    for phase in ["collection", "staging"] {
        collect(
            state,
            &registry,
            || {
                Duration::from_secs(
                    if phase == "collection" || crate::run::record_io::synced(&file) {
                        1722
                    } else {
                        1600
                    },
                )
            },
            checked,
            |host| (host.id != "cedar").then_some(host.writer_capacity()),
        );
        let wire = read_json(&file).unwrap();
        assert_eq!(wire["hosts"][0]["placement_open"], true, "{phase}");
        assert_eq!(wire["hosts"][1]["placement_open"], true, "{phase}");
        assert_eq!(wire["hosts"][2]["placement_open"], false, "{phase}");
        let request = shadow::read(state, "implement", 1722, || Ok(registry.clone()))
            .unwrap()
            .unwrap();
        let Choice { refusals, .. } = admission::decide(&request).unwrap();
        assert_eq!(refusals.len(), 3, "{phase}: {refusals:?}");
        for (refusal, (host, reason)) in refusals.iter().zip([
            ("cedar", "unknown: reading 122 s old"),
            ("fern", "unknown: reading 122 s old"),
            ("juniper", "placement closed"),
        ]) {
            assert_eq!(refusal.host, host);
            assert_eq!(refusal.reason, reason, "{phase}: {refusal:?}");
        }
    }
}
