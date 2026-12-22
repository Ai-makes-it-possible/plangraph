//! A deferred call leaves no reference behind.
use super::super::super::Object;
use super::fixture::{interpreter, Keeper};
use serde_json::json;
use std::time::{Duration, Instant};

/// The references to each object, after a collection.
fn counts(keeper: &Keeper<'_>, objects: &[&Object<'_>]) -> Vec<i64> {
    let py = keeper.py;
    py.module("gc").unwrap().method("collect", &[]).unwrap();
    let sys = py.module("sys").unwrap();
    objects
        .iter()
        .map(|object| {
            sys.method("getrefcount", &[object])
                .unwrap()
                .decode_json()
                .unwrap()
        })
        .collect()
}

#[test]
fn a_hundred_deferred_calls_leave_the_reference_counts_as_they_were() {
    let Some((py, shims)) =
        interpreter("references::a_hundred_deferred_calls_leave_the_reference_counts_as_they_were")
    else {
        return;
    };
    let attribute = |module, name| py.module(module).unwrap().attr(name).unwrap();
    // The originals the recorder holds, and the class of every recorded process result.
    let run = attribute("subprocess", "run");
    let read = attribute("plangraph.keeper.evidence_decisions", "DecisionsAdapter")
        .attr("_read_document")
        .unwrap();
    let outcome = attribute("subprocess", "CompletedProcess");
    let keeper = Keeper::start(&py, shims);
    keeper.ready();
    // Every document a deferred decisions read returns holds a reference to its class.
    let document = attribute("plangraph.keeper.evidence_decisions", "DecisionsDocument");
    let commit = json!({"key": "demo:C", "kind": "commit", "ref": {"sha": keeper.sha}});
    let decision = json!({"key": "demo:F", "kind": "decision", "ref": {"id": "D-1000"}});
    let request = |body: &serde_json::Value| {
        let (status, reply) = keeper.post("router", "add_evidence_router", body);
        assert_eq!(status, 200, "{reply}");
        assert_eq!(reply["verified"], true, "{reply}");
        keeper.calls().len()
    };
    request(&commit);
    request(&decision);
    let let_go = || {
        // The reply is sent before the request thread is done with its objects.
        keeper.forget_holds();
        keeper.wait_until_unlocked();
    };
    let_go();
    let before = counts(&keeper, &[&run, &read, &outcome, &document]);
    // Both git calls of a commit request and the decisions read would start under the lock.
    let mut processes = 0;
    for _ in 0..50 {
        processes += request(&commit);
        request(&decision);
    }
    // At least: background refresh threads log their git calls beside these.
    assert!(processes >= 100, "{processes}");
    assert_eq!(keeper.under_lock(), Vec::<String>::new());
    let_go();
    // A background thread may be inside one of these calls; a leak never settles.
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        let after = counts(&keeper, &[&run, &read, &outcome, &document]);
        if after
            .iter()
            .zip(&before)
            .all(|(after, before)| after <= before)
        {
            break;
        }
        assert!(
            Instant::now() < until,
            "references grew: {before:?} to {after:?}"
        );
        py.native(|| std::thread::sleep(Duration::from_millis(100)));
    }
}
