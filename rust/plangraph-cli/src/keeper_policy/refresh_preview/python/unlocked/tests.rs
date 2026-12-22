//! Drive the installed daemon over HTTP with a counting, slow `git` and watch the request lock.
mod child;
mod client;
mod fixture;
mod handler;
mod probes;
mod references;
mod startup;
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
    // The log is read at the commit that was named for it, not at a ref that may move.
    let head = git(
        &keeper.root.path().join("decisions.git"),
        &["rev-parse", "main"],
    );
    let blob = format!("cat-file blob {head}:router/docs/decisions-log.md");
    assert!(calls.iter().any(|call| call.ends_with(&blob)), "{calls:#?}");
    // Reads run in threads that never saw a write request and still start git.
    let (status, shown) = keeper.get("router", "show?key=demo:C&fmt=json");
    assert_eq!(status, 200, "{shown}");
    assert!(!keeper.calls().is_empty(), "{shown}");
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

#[test]
fn a_decisions_read_past_its_configured_time_refuses_as_today() {
    let Some((py, shims)) =
        interpreter("a_decisions_read_past_its_configured_time_refuses_as_today")
    else {
        return;
    };
    let keeper = Keeper::configured(&py, shims.clone(), &json!({"go_row_read_timeout_s": 4}));
    // From here a fetch takes longer than one decisions read may.
    fs::write(shims.join("delay"), "6").unwrap();
    let today = keeper.post("router", "apply_ops", &keeper.close_batch());
    assert_ne!(today.0, 200, "{today:?}");
    crate::keeper_policy::refresh_preview::daemon::before_listening(&py).unwrap();
    keeper.under_lock();
    assert_eq!(
        keeper.post("router", "apply_ops", &keeper.close_batch()),
        today
    );
    assert_eq!(keeper.under_lock(), Vec::<String>::new());
    assert_eq!(keeper.state("demo:B"), "open");
}

#[test]
fn the_decisions_document_names_the_ref_and_commit_it_was_read_at() {
    let Some((py, shims)) =
        interpreter("the_decisions_document_names_the_ref_and_commit_it_was_read_at")
    else {
        return;
    };
    let keeper = Keeper::start(&py, shims);
    let log = keeper
        .root
        .path()
        .join("decisions/router/docs/decisions-log.md");
    let yes = py.module("builtins").unwrap().attr("True").unwrap();
    let adapter = py
        .module("plangraph.keeper.evidence_decisions")
        .unwrap()
        .attr("DecisionsAdapter")
        .unwrap()
        .call(
            &[&py.text(log.to_str().unwrap()).unwrap()],
            &[("from_origin", &yes)],
        )
        .unwrap();
    let document = adapter.method("_read_document", &[]).unwrap();
    let head = git(
        &keeper.root.path().join("decisions.git"),
        &["rev-parse", "main"],
    );
    let named = |name| py.decode(&document.attr(name).unwrap()).unwrap();
    assert_eq!(named("commit"), head);
    assert_eq!(named("ref"), "origin/main");
    assert_eq!(py.decode(&document).unwrap(), fixture::DECISIONS);
}

#[test]
fn a_request_that_keeps_needing_new_reads_is_asked_to_retry() {
    let Some((py, shims)) = interpreter("a_request_that_keeps_needing_new_reads_is_asked_to_retry")
    else {
        return;
    };
    let keeper = Keeper::start(&py, shims);
    keeper.ready();
    // Each unknown commit is a read of its own, more than one request repeats for.
    let ops: Vec<Value> = (0..70)
        .map(|n| {
            json!({"op": "add_evidence", "key": "demo:C", "kind": "commit",
                   "ref": {"sha": format!("{n:040x}")}})
        })
        .collect();
    let body = json!({"batch_ref": keeper.batch_ref(), "ops": ops});
    keeper.under_lock();
    let (status, reply) = keeper.post("router", "apply_ops", &body);
    assert_eq!(status, 409, "{reply}");
    assert_eq!(
        reply,
        json!({"error": "conflict", "msg": "keeper database is busy"})
    );
    assert_eq!(keeper.under_lock(), Vec::<String>::new());
    let kept = keeper
        .store
        .method("_evidence", &[&py.text("demo:C").unwrap()])
        .unwrap();
    assert!(!kept.truth().unwrap(), "an unwound attempt kept evidence");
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
        let add = || {
            let (url, token, body) = (url.clone(), token.clone(), body.clone());
            std::thread::spawn(move || post(&url, &token, "add_evidence_router", &body, None))
        };
        let held = add();
        wait_for(Duration::from_secs(20), "the first fetch", || {
            shims.join("waiting").exists()
        });
        // The first request has stamped the adapter's cooldown and its fetch is held.
        let other = add();
        std::thread::sleep(Duration::from_secs(2));
        fs::remove_file(shims.join("gate")).unwrap();
        (held.join().unwrap(), other.join().unwrap())
    });
    assert_eq!(other.1["verified"], true, "{other:?}");
    assert_eq!(held.1["verified"], true, "{held:?}");
    assert_eq!(keeper.under_lock(), Vec::<String>::new());
}
