//! Drive the installed daemon over HTTP with a counting, slow `git` and watch the request lock.
mod child;
mod client;
mod fixture;
mod probes;
mod references;
mod verbs;

use super::super::super::daemon::test_support::git;
use fixture::{fetches, interpreter, post, Keeper};
use serde_json::{json, Value};
use std::{
    fs,
    time::{Duration, Instant},
};

fn wait_for(deadline: Duration, what: &str, done: impl Fn() -> bool) {
    let until = Instant::now() + deadline;
    while !done() {
        assert!(Instant::now() < until, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_batch_of_four_fetches_the_decisions_once_and_holds_the_lock_briefly() {
    let Some((py, shims)) =
        interpreter("a_batch_of_four_fetches_the_decisions_once_and_holds_the_lock_briefly")
    else {
        return;
    };
    let keeper = Keeper::start(&py, shims);
    keeper.ready();
    keeper.calls();
    keeper.forget_holds();
    let (status, reply) = keeper.post("router", "apply_ops", &keeper.close_batch());
    assert_eq!(status, 200, "{reply}");
    assert_eq!(reply["applied"], 4, "{reply}");
    let held = keeper.longest_hold_ms("apply_ops");
    assert!(held < 250, "the request lock was held {held} ms");
    assert_eq!(keeper.state("demo:B"), "done");
    let calls = keeper.calls();
    assert_eq!(fetches(&calls), 1, "{calls:#?}");
    assert_eq!(keeper.under_lock(), Vec::<String>::new());
    // Reads run in threads that never saw a write request and still start git.
    let (status, shown) = keeper.get("router", "show?key=demo:C&fmt=json");
    assert_eq!(status, 200, "{shown}");
    assert!(!keeper.calls().is_empty(), "{shown}");
}

#[test]
fn writes_before_the_ready_hook_and_with_a_stray_refresh_field_are_recorded() {
    let Some((py, shims)) =
        interpreter("writes_before_the_ready_hook_and_with_a_stray_refresh_field_are_recorded")
    else {
        return;
    };
    let keeper = Keeper::start(&py, shims);
    // The listener is up and the ready hook has not run, as during a daemon start.
    let mut batch = keeper.close_batch();
    batch["refresh"] = json!("status");
    keeper.calls();
    let (status, reply) = keeper.post("router", "apply_ops", &batch);
    assert_eq!(status, 200, "{reply}");
    assert!(!keeper.calls().is_empty());
    assert_eq!(keeper.under_lock(), Vec::<String>::new());
}

#[test]
fn refused_and_replayed_requests_fetch_nothing() {
    let Some((py, shims)) = interpreter("refused_and_replayed_requests_fetch_nothing") else {
        return;
    };
    let keeper = Keeper::start(&py, shims);
    keeper.ready();
    keeper.calls();
    let (status, reply) = keeper.post("reviewer", "apply_ops", &keeper.close_batch());
    assert_eq!(status, 403, "{reply}");
    let invalid = json!({"ops": [{"op": "close_on_decision"}]});
    let (status, reply) = keeper.post("router", "apply_ops", &invalid);
    assert_eq!(status, 400, "{reply}");
    assert_eq!(keeper.calls(), Vec::<String>::new());

    let claim = json!({"key": "demo:A"});
    let keyed = || {
        let token = &keeper.tokens["l1"];
        py.native(|| post(&keeper.url, token, "claim", &claim, Some("claim-once")))
    };
    let first = keyed();
    assert_eq!(first.0, 200, "{first:?}");
    assert!(fetches(&keeper.calls()) > 0);
    assert_eq!(keyed(), first);
    assert_eq!(keeper.calls(), Vec::<String>::new());
}

#[test]
fn an_item_changed_while_the_reads_ran_is_refused() {
    let Some((py, shims)) = interpreter("an_item_changed_while_the_reads_ran_is_refused") else {
        return;
    };
    let keeper = Keeper::start(&py, shims.clone());
    keeper.ready();
    let batch = keeper.close_batch();
    fs::write(shims.join("gate"), "log").unwrap();
    let token = keeper.tokens["router"].clone();
    let url = keeper.url.clone();
    let (refused, moved) = py.native(|| {
        let first = {
            let (url, token) = (url.clone(), token.clone());
            std::thread::spawn(move || post(&url, &token, "apply_ops", &batch, None))
        };
        wait_for(Duration::from_secs(20), "git log", || {
            shims.join("waiting").exists()
        });
        // The lock is free while git runs, so another writer moves the item now.
        let started = Instant::now();
        let body = json!({"key": "demo:B", "state": "claimed"});
        let moved = post(&url, &token, "set_legacy_state", &body, None);
        assert!(started.elapsed() < Duration::from_secs(5));
        fs::remove_file(shims.join("gate")).unwrap();
        (first.join().unwrap(), moved)
    });
    assert_eq!(moved.0, 200, "{moved:?}");
    assert_eq!(refused.0, 409, "{refused:?}");
    assert_eq!(
        refused.1,
        json!({"error": "conflict", "msg": "demo:B changed under the transaction"})
    );
    assert_eq!(keeper.state("demo:B"), "claimed");
}

#[test]
fn a_failed_fetch_refuses_with_the_code_and_text_of_today() {
    let Some((py, shims)) = interpreter("a_failed_fetch_refuses_with_the_code_and_text_of_today")
    else {
        return;
    };
    let keeper = Keeper::unrecorded(&py, shims);
    git(
        &keeper.root.path().join("decisions"),
        &["remote", "set-url", "origin", "/nonexistent/decisions.git"],
    );
    let today = keeper.post("router", "apply_ops", &keeper.close_batch());
    assert_ne!(today.0, 200, "{today:?}");
    keeper.under_lock();
    crate::keeper_policy::refresh_preview::daemon::before_listening(&py).unwrap();
    keeper.ready();
    keeper.calls();
    let now = keeper.post("router", "apply_ops", &keeper.close_batch());
    assert_eq!(now, today);
    let calls = keeper.calls();
    assert_eq!(fetches(&calls), 1, "{calls:#?}");
    assert_eq!(keeper.under_lock(), Vec::<String>::new());
}

/// Push a commit for `demo:C` to the code origin that the keeper's checkout does not have.
fn commit_on_origin(keeper: &Keeper<'_>) -> String {
    let root = keeper.root.path();
    git(root, &["clone", "-q", "code.git", "elsewhere"]);
    let elsewhere = root.join("elsewhere");
    let message = "late\n\nPlan-Item: demo:C";
    git(&elsewhere, &["commit", "--allow-empty", "-qm", message]);
    git(&elsewhere, &["push", "-q", "origin", "main"]);
    git(&elsewhere, &["rev-parse", "HEAD"])
}

fn commit_evidence(sha: &str) -> Value {
    json!({"key": "demo:C", "kind": "commit", "ref": {"sha": sha}})
}

#[test]
fn a_commit_that_exists_only_after_the_fetch_is_verified_in_the_same_request() {
    let Some((py, shims)) =
        interpreter("a_commit_that_exists_only_after_the_fetch_is_verified_in_the_same_request")
    else {
        return;
    };
    let keeper = Keeper::start(&py, shims);
    keeper.ready();
    let sha = commit_on_origin(&keeper);
    keeper.calls();
    let (status, reply) = keeper.post("router", "add_evidence_router", &commit_evidence(&sha));
    assert_eq!(status, 200, "{reply}");
    assert_eq!(reply["verified"], true, "{reply}");
    let calls = keeper.calls();
    assert_eq!(fetches(&calls), 1, "{calls:#?}");
    assert_eq!(keeper.under_lock(), Vec::<String>::new());
}

#[test]
fn a_fetch_another_request_has_on_its_way_does_not_leave_a_commit_unverified() {
    let Some((py, shims)) =
        interpreter("a_fetch_another_request_has_on_its_way_does_not_leave_a_commit_unverified")
    else {
        return;
    };
    let keeper = Keeper::start(&py, shims.clone());
    keeper.ready();
    let body = commit_evidence(&commit_on_origin(&keeper));
    fs::write(shims.join("gate"), "fetch").unwrap();
    let token = keeper.tokens["router"].clone();
    let url = keeper.url.clone();
    let (held, other) = py.native(|| {
        let held = {
            let (url, token, body) = (url.clone(), token.clone(), body.clone());
            std::thread::spawn(move || post(&url, &token, "add_evidence_router", &body, None))
        };
        wait_for(Duration::from_secs(20), "the first fetch", || {
            shims.join("waiting").exists()
        });
        // The first request has stamped the adapter's cooldown and its fetch is held.
        let other = post(&url, &token, "add_evidence_router", &body, None);
        fs::remove_file(shims.join("gate")).unwrap();
        (held.join().unwrap(), other)
    });
    assert_eq!(other.1["verified"], true, "{other:?}");
    assert_eq!(held.1["verified"], true, "{held:?}");
    assert_eq!(keeper.under_lock(), Vec::<String>::new());
}
