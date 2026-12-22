//! Drive the installed daemon over HTTP with a counting, slow `git` and watch the request lock.
mod fixture;
mod probes;
mod verbs;

use fixture::{git, interpreter, post, Keeper};
use serde_json::json;
use std::{
    fs,
    time::{Duration, Instant},
};

fn fetches(calls: &[String]) -> usize {
    calls
        .iter()
        .filter(|call| call.contains(" fetch origin "))
        .count()
}

#[test]
fn a_batch_of_four_fetches_the_decisions_once_and_holds_the_lock_briefly() {
    let Some((py, shims)) =
        interpreter("a_batch_of_four_fetches_the_decisions_once_and_holds_the_lock_briefly")
    else {
        return;
    };
    let keeper = Keeper::start(&py, shims);
    keeper.install();
    keeper.calls();
    let (status, reply) = keeper.post("router", "apply_ops", &keeper.close_batch());
    assert_eq!(status, 200, "{reply}");
    assert_eq!(reply["applied"], 4, "{reply}");
    assert_eq!(keeper.state("demo:B"), "done");
    let calls = keeper.calls();
    assert_eq!(fetches(&calls), 1, "{calls:#?}");
    assert_eq!(keeper.under_lock(), Vec::<String>::new());
    let held = keeper.longest_hold_ms("apply_ops");
    assert!(held < 250, "the request lock was held {held} ms");
    // Reads run in threads that never saw a write request and still start git.
    let (status, shown) = keeper.get("router", "show?key=demo:C&fmt=json");
    assert_eq!(status, 200, "{shown}");
    assert!(!keeper.calls().is_empty(), "{shown}");
}

#[test]
fn an_item_changed_while_the_reads_ran_is_refused() {
    let Some((py, shims)) = interpreter("an_item_changed_while_the_reads_ran_is_refused") else {
        return;
    };
    let keeper = Keeper::start(&py, shims.clone());
    keeper.install();
    let batch = keeper.close_batch();
    fs::write(shims.join("gate"), "log").unwrap();
    let token = keeper.tokens["router"].clone();
    let url = keeper.url.clone();
    let (refused, moved) = py.native(|| {
        let first = {
            let (url, token) = (url.clone(), token.clone());
            std::thread::spawn(move || post(&url, &token, "apply_ops", &batch))
        };
        let deadline = Instant::now() + Duration::from_secs(20);
        while !shims.join("waiting").exists() {
            assert!(Instant::now() < deadline, "the batch never reached git log");
            std::thread::sleep(Duration::from_millis(20));
        }
        // The lock is free while git runs, so another writer moves the item now.
        let started = Instant::now();
        let moved = post(
            &url,
            &token,
            "set_legacy_state",
            &json!({"key": "demo:B", "state": "claimed"}),
        );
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
    let keeper = Keeper::start(&py, shims);
    git(
        &keeper.root.path().join("decisions"),
        &["remote", "set-url", "origin", "/nonexistent/decisions.git"],
    );
    let today = keeper.post("router", "apply_ops", &keeper.close_batch());
    assert_ne!(today.0, 200, "{today:?}");
    keeper.under_lock();
    keeper.install();
    keeper.calls();
    let now = keeper.post("router", "apply_ops", &keeper.close_batch());
    assert_eq!(now, today);
    let calls = keeper.calls();
    assert_eq!(fetches(&calls), 1, "{calls:#?}");
    assert_eq!(keeper.under_lock(), Vec::<String>::new());
}
