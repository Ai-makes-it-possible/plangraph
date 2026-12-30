//! Settlement through the feeder's production launch association reader.
use super::*;
use std::{cell::RefCell, collections::VecDeque};

#[derive(Default)]
struct Keeper {
    calls: RefCell<Vec<Value>>,
    results: RefCell<VecDeque<Result<Value, String>>>,
    current: Value,
}

impl Transport for Keeper {
    /// Record the exact grant returned by the production feeder.
    fn call(&self, verb: &str, body: Option<Value>) -> Result<Value, String> {
        if let Some(key) = verb.strip_prefix("show?fmt=json&key=") {
            assert!(body.is_none());
            return if self.current["key"] == key {
                Ok(self.current.clone())
            } else {
                Err("item read unavailable".into())
            };
        }
        assert_eq!(verb, "release?fmt=json");
        self.calls.borrow_mut().push(body.unwrap());
        self.results.borrow_mut().pop_front().unwrap()
    }
}

/// The queued receipt, its matching receiver, and the exact original launch card.
fn launch() -> (tempfile::TempDir, PathBuf, Value, Value) {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("launch-fixture");
    fs::create_dir(&dir).unwrap();
    let receipt = dir.join("receipt.json");
    let claims = BTreeMap::from([("demo:ONE".into(), 17), ("demo:TWO".into(), 25)]);
    let queue = json!({"run_id":"run-queue", "status":"queued", "queue_position":1,
        "role":"implement", "run_kind":"native-codex", "item_key":"demo:ONE",
        "item_keys":["demo:ONE", "demo:TWO"]});
    write_admission(&receipt, &queue, &claims).unwrap();
    let mut card = queue.clone();
    card["writer_status_path"] = json!("/fixture/status.txt");
    card["claim_epochs"] = json!(claims);
    fs::write(dir.join("card.json"), card.to_string()).unwrap();
    let mut handoff = queue;
    handoff["status"] = json!("completed");
    handoff["ended"] = json!(2.0);
    handoff["child_run_id"] = json!("run-receiver");
    let run = json!({"run_id":"run-receiver", "role":"implement", "run_kind":"native-codex",
        "item_key":"demo:ONE", "item_keys":["demo:ONE", "demo:TWO"],
        "writer_status_path":card["writer_status_path"], "status":"refused", "ended":3.0,
        "exit_code":3, "reason":"cpu_load: fixture", "error":"cpu_load: fixture",
        "receiver_capacity_refused":claims});
    (root, receipt, handoff, run)
}

/// A queued handoff retains the unsettled epoch and drops both acknowledged and stale grants.
#[test]
fn receiver_refusal_returns_original_epochs_and_retries_only_uncertain_ones() {
    let (root, receipt, handoff, run) = launch();
    let keeper = Keeper {
        results: RefCell::new(VecDeque::from([
            Err("item_refused:epoch_stale".into()),
            Err("keeper unavailable".into()),
            Ok(json!({"key":"demo:TWO"})),
        ])),
        ..Keeper::default()
    };
    let rows = [handoff, run];
    assert_eq!(super::super::backoff::classify(&rows[1]).0, "capacity");
    associations(root.path(), &rows, true, &keeper).unwrap();
    assert!(keeper.calls.borrow().is_empty());
    associations(root.path(), &rows, false, &keeper).unwrap();
    assert_eq!(
        read_json(&receipt).unwrap()["claim_epochs"],
        json!({"demo:TWO":25})
    );
    associations(root.path(), &rows, false, &keeper).unwrap();
    associations(root.path(), &rows, false, &keeper).unwrap();
    assert!(!receipt.exists());
    assert_eq!(
        *keeper.calls.borrow(),
        [
            json!({"key":"demo:ONE","epoch":17}),
            json!({"key":"demo:TWO","epoch":25}),
            json!({"key":"demo:TWO","epoch":25})
        ]
    );
}

/// Preserve durable claims when the queue's terminal child is unreadable or fails a proof check.
#[test]
fn receiver_refusal_rejects_ambiguous_and_forged_evidence() {
    let (root, receipt, handoff, run) = launch();
    let keeper = Keeper::default();
    let original = fs::read(&receipt).unwrap();
    for rows in [
        vec![handoff.clone()],
        vec![handoff.clone(), run.clone(), run.clone()],
    ] {
        associations(root.path(), &rows, false, &keeper).unwrap();
        assert_eq!(fs::read(&receipt).unwrap(), original);
    }
    for (field, value) in [
        ("run_id", json!("run-other")),
        ("role", json!("review")),
        ("status", json!("running")),
        ("status", json!("cancelled")),
        ("ended", Value::Null),
        ("exit_code", json!(8)),
        ("writer_status_path", json!("/fixture/another-launch.txt")),
        ("item_keys", json!(["demo:ONE", "demo:THREE"])),
        ("reason", json!("disk_low: unproven")),
        ("receiver_capacity_refused", json!(true)),
        (
            "receiver_capacity_refused",
            json!({"demo:ONE":18, "demo:TWO":25}),
        ),
        ("cargo_build", json!({})),
        ("drive_reservation", json!({})),
        ("pid", json!(12)),
        ("origin_receipt", json!(true)),
        ("survivors", json!([12])),
        ("continuation_run_id", json!("run-other")),
    ] {
        let mut bad = run.clone();
        bad[field] = value;
        associations(root.path(), &[handoff.clone(), bad], false, &keeper).unwrap();
        assert_eq!(fs::read(&receipt).unwrap(), original, "{field}");
    }
    assert!(keeper.calls.borrow().is_empty());
}

/// An acknowledged receiver receipt can be settled directly without an invented queue link.
#[test]
fn receiver_refusal_settles_a_direct_admission() {
    let (root, receipt, _, mut run) = launch();
    run["supervisor_pid"] = json!(52);
    run["supervisor_pid_start"] = json!(112);
    run["receiver_refusal_adapter"] = json!({"pid":52, "start":112});
    let mut admitted = read_json(&receipt).unwrap();
    admitted["run_id"] = run["run_id"].clone();
    admitted["status"] = json!("running");
    fs::write(&receipt, admitted.to_string()).unwrap();
    let keeper = Keeper {
        results: RefCell::new(VecDeque::from([
            Ok(json!({"key":"demo:ONE"})),
            Ok(json!({"key":"demo:TWO"})),
        ])),
        ..Keeper::default()
    };
    let mut another_supervisor = run.clone();
    another_supervisor["supervisor_pid_start"] = json!(113);
    associations(root.path(), &[another_supervisor], false, &keeper).unwrap();
    assert!(keeper.calls.borrow().is_empty() && receipt.is_file());
    associations(root.path(), &[run], false, &keeper).unwrap();
    assert_eq!(keeper.calls.borrow().len(), 2);
    assert!(!receipt.exists());
}

/// Disk refusal still retires the queue receipt without sending any return.
#[test]
fn definitive_disk_refusal_prunes_a_completed_queue() {
    let (root, receipt, handoff, mut run) = launch();
    run.as_object_mut()
        .unwrap()
        .remove("receiver_capacity_refused");
    run["reason"] = json!("disk_low: fixture");
    run["error"] = run["reason"].clone();
    run["exit_code"] = json!(8);
    let keeper = Keeper::default();
    associations(root.path(), &[handoff, run], false, &keeper).unwrap();
    assert!(keeper.calls.borrow().is_empty());
    assert!(!receipt.exists());
}

/// The inventory keeps conflicting owners visible to settlement while merging its displayed rows.
#[test]
fn inventory_with_conflicting_receiver_owners_retains_the_grants() {
    use super::super::sources::settle_inventory_receipts;

    let (root, receipt, handoff, run) = launch();
    let mut active = run.clone();
    active["status"] = json!("running");
    active["pid"] = json!(19);
    active["ended"] = Value::Null;
    let keeper = Keeper::default();
    let mut listing = json!({"runs":[handoff, run, active]});
    settle_inventory_receipts(&mut listing, root.path(), false, &keeper).unwrap();
    assert_eq!(listing["runs"].as_array().unwrap().len(), 2);
    assert!(keeper.calls.borrow().is_empty() && receipt.is_file());

    active["origin_receipt"] = json!(true);
    let keeper = Keeper {
        results: RefCell::new(VecDeque::from([
            Ok(json!({"key":"demo:ONE"})),
            Ok(json!({"key":"demo:TWO"})),
        ])),
        ..Keeper::default()
    };
    let mut listing = json!({"runs":[handoff, active, run]});
    settle_inventory_receipts(&mut listing, root.path(), false, &keeper).unwrap();
    assert_eq!(keeper.calls.borrow().len(), 2);
    assert!(!receipt.exists());
}

/// Slow returns cannot spend the ready query's budget on successive live inventories.
#[test]
fn repeated_slow_returns_leave_time_for_ready() {
    use super::super::{deadline::Deadlines, form, sources::settle_inventory_receipts};
    use std::{
        cell::Cell,
        time::{Duration, Instant},
    };

    struct SlowReturns {
        now: Cell<Instant>,
        work: Instant,
        calls: Cell<u32>,
    }

    impl Transport for SlowReturns {
        fn call(&self, verb: &str, _: Option<Value>) -> Result<Value, String> {
            assert!(verb.starts_with("ready?"), "{verb}");
            if self.now.get() >= self.work {
                return Err("ready clock exhausted".into());
            }
            Ok(json!({"items":[]}))
        }

        fn call_before(
            &self,
            verb: &str,
            body: Option<Value>,
            end: Option<Instant>,
        ) -> Result<Value, String> {
            if verb.starts_with("show?") {
                assert!(body.is_none());
                return Err("item read unavailable".into());
            }
            assert_eq!(verb, "release?fmt=json");
            self.calls.set(self.calls.get() + 1);
            let body = body.unwrap();
            assert!(
                body == json!({"key":"demo:ONE","epoch":17})
                    || body == json!({"key":"demo:TWO","epoch":25})
            );
            let timeout = self.now.get() + Duration::from_secs(20);
            self.now
                .set(end.map_or(timeout, |end| end.min(timeout).max(self.now.get())));
            Err("tick_deadline".into())
        }
    }

    let (root, receipt, handoff, run) = launch();
    let original = fs::read(&receipt).unwrap();
    for _ in 0..2 {
        let start = Instant::now();
        let work = start + Duration::from_secs(30);
        let hard = start + Duration::from_secs(60);
        let _deadline = Deadlines {
            work,
            launch: work,
            hard,
        }
        .install();
        let keeper = SlowReturns {
            now: Cell::new(start),
            work,
            calls: Cell::new(0),
        };
        let mut listing = json!({"runs":[handoff, run]});
        settle_inventory_receipts(&mut listing, root.path(), false, &keeper).unwrap();
        assert_eq!(form::ready(&keeper).unwrap(), json!({"items":[]}));
        assert!(keeper.calls.get() > 0);
        assert!(keeper.now.get() <= start + Duration::from_secs(3));
        assert_eq!(fs::read(&receipt).unwrap(), original);
    }
}

/// A malformed acknowledgment stays pending while Keeper's newer epoch retires the stale grant.
#[test]
fn receiver_return_requires_ack_and_retires_a_superseded_epoch() {
    let (root, receipt, handoff, run) = launch();
    let keeper = Keeper {
        results: RefCell::new(VecDeque::from([
            Ok(json!({})),
            Err("keeper HTTP error: http=403 error=forbidden".into()),
            Ok(json!({"key":"demo:ONE"})),
        ])),
        current: json!({"key":"demo:TWO","epoch":26,"state":"claimed"}),
        ..Keeper::default()
    };
    let rows = [handoff, run];
    associations(root.path(), &rows, false, &keeper).unwrap();
    assert_eq!(
        read_json(&receipt).unwrap()["claim_epochs"],
        json!({"demo:ONE":17})
    );
    associations(root.path(), &rows, false, &keeper).unwrap();
    assert!(!receipt.exists());
    assert_eq!(
        *keeper.calls.borrow(),
        [
            json!({"key":"demo:ONE","epoch":17}),
            json!({"key":"demo:TWO","epoch":25}),
            json!({"key":"demo:ONE","epoch":17})
        ]
    );
}

/// A terminal first response carries the same release proof through the next inventory tick.
#[test]
fn initial_receiver_refusal_saves_original_grants_before_return() {
    let (root, receipt, _, run) = launch();
    let claims =
        serde_json::from_value(read_json(&receipt).unwrap()["claim_epochs"].clone()).unwrap();
    fs::remove_file(&receipt).unwrap();
    let mut forged = run.clone();
    forged["writer_status_path"] = json!("/fixture/another-launch.txt");
    let uncertain = parse_launch(forged.to_string().as_bytes(), Some(3), |run| {
        retain_receiver_refusal(&receipt, run, &claims)
    })
    .unwrap_err();
    assert!(!definitive(&uncertain) && !receipt.exists());
    let refused = parse_launch(run.to_string().as_bytes(), Some(3), |run| {
        retain_receiver_refusal(&receipt, run, &claims)
    })
    .unwrap_err();
    assert!(definitive(&refused) && retained(&refused));
    let keeper = Keeper {
        results: RefCell::new(VecDeque::from([
            Err("keeper unavailable".into()),
            Ok(json!({"key":"demo:TWO"})),
            Ok(json!({"key":"demo:ONE"})),
        ])),
        ..Keeper::default()
    };
    let mut active = run.clone();
    active["status"] = json!("running");
    associations(root.path(), &[active], false, &keeper).unwrap();
    assert!(keeper.calls.borrow().is_empty());
    associations(root.path(), &[], false, &keeper).unwrap();
    let pending = read_json(&receipt).unwrap();
    assert_eq!(pending["claim_epochs"], json!({"demo:ONE":17}));
    assert_eq!(
        pending["receiver_capacity_refused"],
        run["receiver_capacity_refused"]
    );
    associations(root.path(), &[], false, &keeper).unwrap();
    assert!(!receipt.exists());
}

/// The queue's own terminal expiry prunes its association without returning any epochs.
#[test]
fn expired_writer_queue_prunes_without_receiver_proof() {
    let (root, receipt, mut queue, _) = launch();
    queue["status"] = json!("refused");
    queue["reason"] = json!("no_writer_place");
    queue.as_object_mut().unwrap().remove("child_run_id");
    let keeper = Keeper::default();
    associations(root.path(), &[queue], false, &keeper).unwrap();
    assert!(keeper.calls.borrow().is_empty());
    assert!(!receipt.exists());
}

/// The local queue association can retire once its named child belongs to a remote host.
#[test]
fn completed_remote_handoff_prunes_without_waiting_for_a_terminal_mirror() {
    let (root, receipt, handoff, mut child) = launch();
    child["overflow_remote"] = json!(true);
    child["status"] = json!("running");
    child["ended"] = Value::Null;
    let keeper = Keeper::default();
    associations(root.path(), &[handoff, child], false, &keeper).unwrap();
    assert!(keeper.calls.borrow().is_empty());
    assert!(!receipt.exists());
}
