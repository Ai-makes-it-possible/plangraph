//! The client's grant, reservation and reconciliation rules.
use super::*;
use std::cell::RefCell;

#[test]
fn only_capacity_refusals_use_no_start() {
    for (run, outcome) in [
        (json!({"status":"completed","exit_code":0}), "success"),
        (
            json!({"status":"completed","terminal_outcome":"blocked_no_diff"}),
            "failure",
        ),
        (
            json!({"status":"failed","reason":"no_commit: no new commit"}),
            "failure",
        ),
        (
            json!({"status":"failed","reason":"check_failed","error":"test quota: red"}),
            "failure",
        ),
        (
            json!({"status":"refused","reason":"host_memory_floor"}),
            "capacity",
        ),
        (
            json!({"status":"refused","reason":"no_writer_place"}),
            "capacity",
        ),
        (
            json!({"status":"refused","reason":"no_ready_host; refused: b: disk_low: free 1 GB"}),
            "capacity",
        ),
        (
            json!({"status":"failed","reason":"queue_timeout"}),
            "capacity",
        ),
        (json!({"status":"limited"}), "capacity"),
        (
            json!({"status":"failed","reason":"quota_limited: usage limit"}),
            "failure",
        ),
        (
            json!({"status":"failed","reason":"quota","quota_limited":{}}),
            "failure",
        ),
        (
            json!({"status":"refused","refusal":"SpawnRefused","error":"card names no check"}),
            "failure",
        ),
    ] {
        assert_eq!(classify(&run).0, outcome, "{run}");
    }
}

/// Records every request and answers each with the same reply.
struct Keeper(Value, RefCell<Vec<Value>>);

impl Transport for Keeper {
    fn call(&self, _verb: &str, body: Option<Value>) -> Result<Value, String> {
        self.1.borrow_mut().push(body.unwrap_or_default());
        Ok(self.0.clone())
    }
}

/// A fake Keeper with no requests yet.
fn keeper(reply: Value) -> Keeper {
    Keeper(reply, RefCell::default())
}

/// The one claim every case holds.
fn claims() -> BTreeMap<String, u64> {
    BTreeMap::from([("p:A".into(), 3)])
}

/// A saved attempt for that claim.
fn reservation(dispatched: bool) -> Attempt {
    Attempt {
        attempt: "a1".into(),
        members: claims(),
        status: Some("first-status".into()),
        run_id: Some("r1".into()),
        dispatched,
        outcome: None,
        reason: String::new(),
    }
}

#[test]
fn dispatch_without_a_readable_reservation_fails_closed() {
    let state = tempfile::tempdir().unwrap();
    let granted = keeper(json!({"dispatch":true}));
    std::fs::write(path(state.path(), "torn"), "{").unwrap();
    let mut may_own = false;
    dispatch(&granted, state.path(), &claims(), "s", None, &mut may_own).unwrap_err();
    assert!(!may_own);
    assert!(granted.1.borrow().is_empty());
}

#[test]
fn an_earlier_grant_keeps_the_claims_and_its_status() {
    let state = tempfile::tempdir().unwrap();
    save(state.path(), &reservation(false)).unwrap();
    let replayed = keeper(json!({"dispatch":false,"reason":"already_dispatched"}));
    let mut may_own = false;
    dispatch(&replayed, state.path(), &claims(), "s", None, &mut may_own).unwrap_err();
    assert!(may_own);
    let record = saved(state.path()).remove(0);
    assert!(record.dispatched && record.outcome.is_none());
    assert_eq!(record.status.as_deref(), Some("first-status"));
}

#[test]
fn a_refusal_naming_no_claimed_member_is_an_incomplete_reply() {
    let state = tempfile::tempdir().unwrap();
    for rows in [json!([{}]), json!([{"item_key":"p:B"}])] {
        let reply = keeper(json!({"granted":false,"refusals":rows}));
        reserve(&reply, state.path(), "h", &claims(), None).unwrap_err();
    }
}

#[test]
fn reconciliation_waits_for_the_proven_end_of_the_last_run() {
    let state = tempfile::tempdir().unwrap();
    save(state.path(), &reservation(true)).unwrap();
    let settled = keeper(json!({"settled":true}));
    let handed = json!({"run_id":"r1","status":"completed","ended":1.0,"child_run_id":"r2"});
    for runs in [
        vec![handed.clone()],
        vec![handed.clone(), json!({"run_id":"r2","status":"running"})],
        vec![handed.clone(), json!({"run_id":"r2","status":"failed"})],
        vec![json!({"run_id":"r1","status":"failed","ended":1.0,
            "reason":"kill_incomplete","survivors":[42]})],
    ] {
        reconcile(&settled, state.path(), &runs, None);
        assert!(settled.1.borrow().is_empty(), "{runs:?}");
    }
    let child = json!({"run_id":"r2","status":"completed","ended":2.0,"exit_code":0});
    reconcile(&settled, state.path(), &[handed, child], None);
    assert_eq!(settled.1.borrow()[0]["outcome"], "success");
    assert!(saved(state.path()).is_empty());
}
