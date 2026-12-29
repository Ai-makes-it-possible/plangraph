//! The client's grant, reservation and reconciliation rules.
use super::*;
use std::cell::RefCell;

#[test]
fn only_capacity_refusals_use_no_start() {
    for (run, outcome) in [
        (
            json!({"status":"refused","error":"disk_capacity: reserved mount below floor"}),
            "capacity",
        ),
        (
            json!({"status":"refused","error":"host_capacity: I/O pressure"}),
            "capacity",
        ),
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
struct Keeper(Result<Value, String>, RefCell<Vec<Value>>);

impl Transport for Keeper {
    fn call(&self, _verb: &str, body: Option<Value>) -> Result<Value, String> {
        self.1.borrow_mut().push(body.unwrap_or_default());
        self.0.clone()
    }
}

/// A fake Keeper with no requests yet.
fn keeper(reply: Value) -> Keeper {
    Keeper(Ok(reply), RefCell::default())
}

/// A fake Keeper whose every answer is lost or refused.
fn failing(error: &str) -> Keeper {
    Keeper(Err(error.into()), RefCell::default())
}

/// The one claim every case holds.
fn claims() -> BTreeMap<String, u64> {
    BTreeMap::from([("p:A".into(), 3)])
}

/// A state directory holding one granted reservation of that claim.
fn reserved() -> tempfile::TempDir {
    let state = tempfile::tempdir().unwrap();
    let granted = keeper(json!({"granted":true}));
    reserve(&granted, state.path(), "h", &claims(), None).unwrap();
    state
}

/// The one attempt record as it is on disk.
fn record(state: &Path) -> Value {
    let mut rows = std::fs::read_dir(state).unwrap();
    let path = rows.next().unwrap().unwrap().path();
    assert!(rows.next().is_none());
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

/// Dispatch under `status` and report the result with whether a writer may be running.
fn grant(state: &Path, keeper: &Keeper, status: &str) -> (std::io::Result<()>, bool) {
    let mut may_own = false;
    let result = dispatch(keeper, state, &claims(), status, None, &mut may_own);
    (result, may_own)
}

/// A finished run of `key`, bound to `status`.
fn done(run_id: &str, key: &str, status: &str) -> Value {
    json!({"run_id":run_id,"role":"implement","status":"completed","ended":2.0,
        "exit_code":0,"item_key":key,"writer_status_path":status})
}

/// The settlements reconciliation sends for this inventory.
fn settlements(state: &Path, runs: &[Value]) -> Vec<Value> {
    let settled = keeper(json!({"settled":true}));
    reconcile(&settled, state, runs, None, None);
    settled.1.take()
}

#[test]
fn a_lost_dispatch_answer_keeps_the_claims_and_is_never_sent_again() {
    let state = reserved();
    let (result, may_own) = grant(state.path(), &failing("keeper request timed out"), "first");
    result.unwrap_err();
    assert!(may_own, "the request left this host");
    let again = keeper(json!({"dispatch":true}));
    let (result, may_own) = grant(state.path(), &again, "second");
    result.unwrap_err();
    assert!(may_own);
    assert!(again.1.borrow().is_empty());
    assert_eq!(record(state.path())["status"], "first");
}

#[test]
fn only_a_keeper_answer_rules_a_writer_out() {
    for (reply, may_run) in [
        (failing("item_refused:epoch_stale"), false),
        (
            keeper(json!({"dispatch":false,"reason":"already_settled"})),
            false,
        ),
        (
            keeper(json!({"dispatch":false,"reason":"already_dispatched"})),
            true,
        ),
        (keeper(json!({"unexpected":true})), true),
        (failing("keeper request timed out (curl_exit=28)"), true),
    ] {
        let state = reserved();
        let (result, may_own) = grant(state.path(), &reply, "first");
        result.unwrap_err();
        assert_eq!(may_own, may_run, "{:?}", reply.0);
    }
}

#[test]
fn dispatch_without_a_readable_reservation_keeps_the_claims() {
    let state = tempfile::tempdir().unwrap();
    let granted = keeper(json!({"dispatch":true}));
    std::fs::write(path(state.path(), "torn"), "{").unwrap();
    let (result, may_own) = grant(state.path(), &granted, "s");
    result.unwrap_err();
    assert!(may_own, "an unknown record rules nothing out");
    assert!(granted.1.borrow().is_empty());
}

#[test]
fn a_refusal_naming_no_claimed_member_is_an_incomplete_reply() {
    let state = tempfile::tempdir().unwrap();
    for rows in [json!([{}]), json!([{"item_key":"p:B"}])] {
        let reply = keeper(json!({"granted":false,"refusals":rows}));
        reserve(&reply, state.path(), "h", &claims(), None).unwrap_err();
    }
}

/// A granted reservation whose admitted run is `r1`.
fn running() -> tempfile::TempDir {
    let state = reserved();
    grant(state.path(), &keeper(json!({"dispatch":true})), "st")
        .0
        .unwrap();
    admitted(state.path(), &claims(), &json!({"run_id":"r1"}));
    state
}

#[test]
fn reconciliation_waits_for_the_proven_end_of_the_last_run() {
    let state = running();
    let mut handed = done("r1", "p:A", "st");
    handed["child_run_id"] = json!("r2");
    let mut child = done("r2", "p:A", "st");
    for unfinished in [
        json!({"status":"running","ended":null}),
        json!({"status":"failed","ended":null}),
        json!({"status":"failed","reason":"kill_incomplete","survivors":[42]}),
    ] {
        let mut run = child.clone();
        for (key, value) in unfinished.as_object().unwrap() {
            run[key] = value.clone();
        }
        assert!(settlements(state.path(), &[handed.clone(), run]).is_empty());
    }
    assert!(settlements(state.path(), std::slice::from_ref(&handed)).is_empty());
    child["child_run_id"] = json!("");
    let sent = settlements(state.path(), &[handed, child]);
    assert_eq!(sent[0]["outcome"], "success");
}

#[test]
fn a_malformed_continuation_is_not_the_end_of_a_run() {
    let state = running();
    for (field, value) in [
        ("child_run_id", json!(7)),
        ("child_run_id", json!({"run_id":"r2"})),
        ("continuation_run_id", json!("unlisted")),
    ] {
        let mut run = done("r1", "p:A", "st");
        run[field] = value;
        assert!(settlements(state.path(), &[run]).is_empty(), "{field}");
    }
}

#[test]
fn only_a_run_of_this_roster_and_launch_settles_the_reservation() {
    let state = running();
    let mut handed = done("r1", "p:A", "st");
    handed["child_run_id"] = json!("r2");
    let mut unbound = done("r2", "p:A", "st");
    unbound
        .as_object_mut()
        .unwrap()
        .remove("writer_status_path");
    for child in [done("r2", "p:B", "st"), done("r2", "p:A", "other"), unbound] {
        let runs = [handed.clone(), child];
        assert!(settlements(state.path(), &runs).is_empty(), "{runs:?}");
    }
    let foreign = done("r1", "p:B", "st");
    assert!(settlements(state.path(), &[foreign]).is_empty());
    let sent = settlements(state.path(), &[handed, done("r2", "p:A", "st")]);
    assert_eq!(sent[0]["outcome"], "success");
}

#[test]
fn a_scope_addition_keeps_the_run_bound_to_its_launch() {
    let state = running();
    let mut wider = done("r1", "p:A", "st");
    wider["item_keys"] = json!(["p:A", "p:B"]);
    let sent = settlements(state.path(), &[wider]);
    assert_eq!(sent[0]["outcome"], "success");
}

/// The record cannot be written once the transport has answered: nothing was sent, or, when
/// `true`, the Keeper refused.
struct Unwritable(PathBuf, bool);

impl Transport for Unwritable {
    fn call(&self, _verb: &str, _body: Option<Value>) -> Result<Value, String> {
        Err("unused".into())
    }
    fn send(
        &self,
        _verb: &str,
        _body: Option<Value>,
        _end: Option<Instant>,
    ) -> Result<Value, CallError> {
        let file = std::fs::read_dir(&self.0).unwrap().next().unwrap().unwrap();
        std::fs::remove_file(file.path()).unwrap();
        std::fs::create_dir(file.path()).unwrap();
        let error = if self.1 {
            "item_refused:epoch_stale"
        } else {
            "tick_deadline"
        };
        Err(CallError {
            sent: self.1,
            fault: false,
            error: error.into(),
        })
    }
}

#[test]
fn a_stop_before_sending_stays_capacity_when_it_cannot_be_written() {
    let state = reserved();
    let keeper = Unwritable(state.path().into(), false);
    let mut may_own = false;
    let error = dispatch(&keeper, state.path(), &claims(), "st", None, &mut may_own).unwrap_err();
    assert!(!may_own);
    assert_eq!(
        crate::feeder::receipts::outcome(&error).0,
        "capacity",
        "{error}"
    );
}

#[test]
fn reconciliation_gives_back_an_attempt_nothing_proves() {
    // Stopped before the dispatch, and a dispatch whose answer was lost.
    for dispatched in [false, true] {
        let state = reserved();
        if dispatched {
            grant(state.path(), &failing("keeper request timed out"), "st")
                .0
                .unwrap_err();
        }
        let sent = settlements(state.path(), &[]);
        assert_eq!(
            (&sent[0]["outcome"], &sent[0]["abandoned"]),
            (&json!("capacity"), &json!(true)),
            "{dispatched}: {sent:?}"
        );
    }
}

/// A request that never leaves: stopped by a local fault or by the deadline.
struct Unsendable(bool);

impl Transport for Unsendable {
    fn call(&self, _verb: &str, _body: Option<Value>) -> Result<Value, String> {
        Err("unused".into())
    }
    fn send(
        &self,
        _verb: &str,
        _body: Option<Value>,
        _end: Option<Instant>,
    ) -> Result<Value, CallError> {
        Err(CallError {
            sent: false,
            fault: self.0,
            error: "stopped".into(),
        })
    }
}

/// A reservation whose dispatch request never left.
fn stopped(fault: bool) -> tempfile::TempDir {
    let state = reserved();
    let keeper = Unsendable(fault);
    dispatch(&keeper, state.path(), &claims(), "st", None, &mut false).unwrap_err();
    state
}

#[test]
fn recovery_settles_a_stored_stop_as_what_stopped_it() {
    for (fault, stored, outcome) in [
        (false, "stopped_capacity", "capacity"),
        (true, "stopped_local_fault", "failure"),
    ] {
        let state = stopped(fault);
        assert_eq!(record(state.path())["dispatch"], stored);
        // Killed before the launch settled: the record is all that is left.
        let sent = settlements(state.path(), &[]);
        assert_eq!(
            (&sent[0]["outcome"], &sent[0]["abandoned"]),
            (&json!(outcome), &json!(true)),
            "{stored}: {sent:?}"
        );
    }
    // The launch cutoff passing afterwards does not give a proven fault back.
    let state = stopped(true);
    let settled = keeper(json!({"settled":true}));
    let late = ("capacity", "tick_deadline".into());
    abandon(&settled, state.path(), &claims(), late, None);
    assert_eq!(settled.1.borrow()[0]["outcome"], "failure");
}

#[test]
fn a_refused_dispatch_stays_a_failure_across_a_restart() {
    let state = reserved();
    let refusal = failing("item_refused:epoch_stale");
    grant(state.path(), &refusal, "st").0.unwrap_err();
    let sent = settlements(state.path(), &[]);
    assert_eq!(sent[0]["outcome"], "failure", "{sent:?}");
}

#[test]
fn an_unwritten_refusal_is_still_the_reason_given() {
    let state = reserved();
    let keeper = Unwritable(state.path().into(), true);
    let error = dispatch(&keeper, state.path(), &claims(), "st", None, &mut false).unwrap_err();
    assert!(
        error.to_string().contains("item_refused:epoch_stale"),
        "{error}"
    );
}
