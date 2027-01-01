use super::*;
use crate::oversight::{
    clock::FakeClock,
    config::fixture_config,
    inbox::{read_json, write_json, Store},
    probe_fake::FakeProbe,
    runner::{run_test_detector, Runtime},
};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const NOW: i64 = 150_000;
const PERIOD: i64 = 3600;
const OWNED: &str = "pg-fixture-owned.service";
const UNOWNED: &str = "pg-fixture-unowned.service";

struct Keeper {
    items: Vec<Value>,
    notes: Vec<String>,
    fail_read: bool,
}

impl Incidents for Keeper {
    fn items(&mut self) -> Result<Vec<Value>, String> {
        if self.fail_read {
            Err("fixture keeper unavailable".into())
        } else {
            Ok(self.items.clone())
        }
    }

    fn incident(&mut self, key: &str, text: &str) -> Result<(), String> {
        assert_eq!(key, "fixture:OWNED");
        self.notes.push(text.into());
        self.items[0]["incidents"]
            .as_array_mut()
            .unwrap()
            .push(json!({"text":text}));
        Ok(())
    }
}

fn keeper() -> Arc<Mutex<Keeper>> {
    Arc::new(Mutex::new(Keeper {
        items: vec![json!({
            "key":"fixture:OWNED","state":"open","incidents":[],
            "description":format!("Friction-Signature: failed systemd unit {OWNED}")
        })],
        notes: vec![],
        fail_read: false,
    }))
}

fn runtime(store: &Store, slow: bool) -> Arc<Runtime> {
    Arc::new(Runtime {
        env: BTreeMap::new(),
        home: store.root.clone(),
        host: "fixture-host".into(),
        roles: BTreeSet::new(),
        config: fixture_config(ID, PERIOD, "").unwrap(),
        probe: Arc::new(FakeProbe {
            keeper_waits: slow.then_some(Duration::from_secs(1)),
            ..Default::default()
        }),
    })
}

fn detector(
    keeper: Arc<Mutex<Keeper>>,
    recover: bool,
) -> impl Fn(&Context<'_>) -> Result<Observation, String> + Send + Sync {
    move |ctx| {
        let mut units = journal_runs::Read::default();
        for unit in [OWNED, UNOWNED] {
            for age in [25, 19, 13, 7, 1] {
                units
                    .runs
                    .push(Run::new(unit, NOW - age * PERIOD, Some("exit failure")));
            }
        }
        if recover {
            units.runs.push(Run::new(OWNED, NOW + 1, None));
        }
        evaluate_with(ctx, &mut *keeper.lock().unwrap(), units)
    }
}

#[test]
fn ownership_latency_does_not_discard_unowned_detector_group() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::new(temp.path());
    let keeper = keeper();
    let report = run_test_detector(
        &FakeClock(NOW),
        runtime(&store, true),
        &store,
        Duration::from_millis(200),
        false,
        Arc::new(detector(keeper.clone(), false)),
    )
    .unwrap();
    assert_eq!(keeper.lock().unwrap().notes.len(), 1);
    let snapshot = store.read().unwrap();
    let rows = snapshot.list("overseer", NOW);
    assert!(rows
        .iter()
        .any(|row| row.check == ID && row.evidence["unit"] == UNOWNED));
    assert!(rows.iter().any(|row| row.check == ID
        && row.evidence["unit"] == OWNED
        && row.evidence["current_item"] == "fixture:OWNED"));
    assert_eq!(report.blind, 0);
    let state: Value = read_json(&store.root.join(format!("state/{ID}.json")))
        .unwrap()
        .unwrap();
    assert_eq!(state["data"].as_object().unwrap().len(), 2);
}

#[test]
fn incident_lifecycle_proves_current_ownership_and_red_coverage() {
    let subject = subject(OWNED, &reason("exit failure"));
    let opening = json!({"text":format!("Always failing {subject} on fixture-host:\nStarted")});
    let ending =
        json!({"text":format!("Always failing ended {subject} on fixture-host:\nRecovered")});
    let other = json!({"text":"Always failing other on fixture-host:"});
    for (state, incidents, owns, fails) in [
        ("open", vec![opening.clone(), other.clone()], true, false),
        ("done", vec![opening.clone()], false, false),
        (
            "open",
            vec![opening.clone(), ending.clone(), other],
            false,
            false,
        ),
        ("open", vec![ending, opening], true, false),
        ("open", vec![], false, false),
        ("open", vec![], false, true),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::new(temp.path());
        let keeper = Arc::new(Mutex::new(Keeper {
            items: vec![json!({"key":"fixture:OWNED","state":state,"incidents":incidents})],
            notes: vec![],
            fail_read: fails,
        }));
        let path = store.root.join(format!("state/{ID}.json"));
        write_json(&path, &json!({
            "last_run":NOW-PERIOD, "blind":0,
            "data": {(&subject):{"unit":OWNED,"cause":reason("exit failure"),"count":5,
                "since":NOW-25*PERIOD,"item":"fixture:OWNED"}},
            "red_coverage":{"last_red":NOW-PERIOD,"period":PERIOD,"covered_seconds":86400,"unowned":false}
        })).unwrap();
        let report = run_test_detector(
            &FakeClock(NOW),
            runtime(&store, false),
            &store,
            Duration::from_secs(1),
            false,
            Arc::new(detector(keeper, false)),
        )
        .unwrap();
        let inbox = store.read().unwrap();
        let rows = inbox.list("overseer", NOW);
        let row = rows
            .iter()
            .find(|row| row.evidence["unit"] == OWNED)
            .unwrap();
        assert_eq!(row.evidence["item"], "fixture:OWNED");
        if fails {
            assert!(row.evidence.get("current_item").is_none());
            assert_eq!(report.blind, 1);
        } else {
            assert_eq!(
                row.evidence.get("current_item"),
                Some(&json!(owns.then_some("fixture:OWNED")))
            );
        }
        assert_eq!(!report.deletion_candidates.is_empty(), !owns && !fails);
    }
}

#[test]
fn simultaneous_coverage_write_faults_still_deliver_real_recovery() {
    for marker_blocked in [false, true] {
        real_recovery_with_coverage_write_faults(marker_blocked);
    }
}

fn real_recovery_with_coverage_write_faults(marker_blocked: bool) {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::new(temp.path());
    let keeper = keeper();
    run_test_detector(
        &FakeClock(NOW),
        runtime(&store, false),
        &store,
        Duration::from_secs(1),
        false,
        Arc::new(detector(keeper.clone(), false)),
    )
    .unwrap();
    let path = store.root.join(format!("state/{ID}.json"));
    let mut checkpoint: Value = read_json(&path).unwrap().unwrap();
    checkpoint["red_coverage"] = json!({
        "last_red": NOW, "period":PERIOD, "covered_seconds":86400, "unowned":true
    });
    write_json(&path, &checkpoint).unwrap();
    let marker = path.with_extension("coverage-break");
    if marker_blocked {
        std::fs::create_dir(&marker).unwrap();
    }
    let result = run_test_detector(
        &FakeClock(NOW + PERIOD),
        runtime(&store, false),
        &store,
        Duration::from_secs(1),
        true,
        Arc::new(detector(keeper.clone(), true)),
    );
    let expected = if marker_blocked {
        "fixture heartbeat fence failed"
    } else {
        "active oversight checkpoint could not be saved or fenced"
    };
    assert_eq!(result.err().as_deref(), Some(expected));
    let ledger = std::fs::read_to_string(store.root.join("runs.jsonl")).unwrap();
    let report: Value = serde_json::from_str(ledger.lines().last().unwrap()).unwrap();
    assert_eq!(report["checked"], 1);
    assert_eq!(report["blind"], 1);
    assert!(report["deletion_candidates"].is_null());
    if marker_blocked {
        assert!(report["errors"][ID]
            .as_str()
            .unwrap()
            .contains("coverage marker write failed"));
        std::fs::remove_dir(&marker).unwrap();
    } else {
        assert!(marker.is_file());
    }
    assert_eq!(
        keeper
            .lock()
            .unwrap()
            .notes
            .iter()
            .filter(|note| note.starts_with("Always failing ended"))
            .count(),
        1
    );
    let retry = run_test_detector(
        &FakeClock(NOW + PERIOD + 1),
        runtime(&store, false),
        &store,
        Duration::from_secs(1),
        false,
        Arc::new(detector(keeper.clone(), true)),
    )
    .unwrap();
    assert_eq!(retry.checked, 1);
    assert!(
        retry.deletion_candidates.is_empty(),
        "marker_blocked={marker_blocked} n={}",
        retry.deletion_candidates.len()
    );
    assert!(!path.with_extension("coverage-break").exists());
    assert_eq!(keeper.lock().unwrap().notes.len(), 2);
}
