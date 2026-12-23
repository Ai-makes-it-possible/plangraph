//! Repeats of one split review from other checkouts and after an upgrade.
use super::fixture::{Review, ITEMS, PRIMARY};
use serde_json::{json, Value};
use std::{
    fs, thread,
    time::{Duration, Instant},
};

fn sorted_attempts(review: &Review) -> Vec<Vec<String>> {
    let mut slots = review.saved_attempts();
    slots.sort();
    slots
}

fn blocked_item(review: &Review) -> Vec<Value> {
    let mut requests = review.requests();
    requests.retain(|request| request["key"] == ITEMS[0].0);
    requests
}

/// `plangraph review` cuts a fresh checkout for every call, and each call is the same review.
#[test]
fn a_repeat_from_another_checkout_joins_the_same_review() {
    let mut review = Review::start();
    let first = review.begin(60);
    let deadline = Instant::now() + Duration::from_secs(30);
    while review.running(PRIMARY).is_empty() {
        assert!(Instant::now() < deadline, "no seat started");
        thread::sleep(Duration::from_millis(20));
    }
    review.fresh_checkout();
    let second = review.begin(60);
    thread::sleep(Duration::from_millis(500));
    review.release(PRIMARY, "finding");
    let (first, second) = (Review::finish(first), Review::finish(second));
    assert_eq!(first["verdict"], "REQUEST_CHANGES", "{first}");
    assert_eq!(second["verdict"], "REQUEST_CHANGES", "{second}");
    let slots = sorted_attempts(&review);
    assert_eq!(slots.len(), 3, "{slots:?}");
    assert!(
        slots.iter().all(|attempts| attempts.len() == 1),
        "{slots:?}"
    );
    // A new seat would now pass, so only the saved dissent can block the next checkout.
    review.release(PRIMARY, "pass");
    review.fresh_checkout();
    let third = review.dispatch(false, 60);
    assert_eq!(third["verdict"], "REQUEST_CHANGES", "{third}");
    assert_eq!(sorted_attempts(&review), slots, "{third}");
    assert_eq!(blocked_item(&review).len(), 1, "{:?}", review.requests());
}

/// Main named a slot file after the whole card of one call, which no later call can recompute.
#[test]
fn a_dissent_saved_before_the_upgrade_blocks_fresh_passes() {
    let mut review = Review::start();
    let head = review.head().to_owned();
    let run = format!("run-{}", "a".repeat(32));
    let record = json!({"run_id":run,"role":"review","status":"completed","exit_code":0,
        "head_sha":head,"served_family":"deepseek","served_model":"fixture",
        "witness_kind":"response-side-gateway-call-log",
        "chosen_leg":{"id":"opencode-go-deepseek-v4-flash","family":"deepseek"},
        "review_group":{"index":1,"head":head,"manifest_digest":"b".repeat(64),
            "patch_digest":"c".repeat(64),"paths":["one.rs"]},
        "stdout_tail":format!("HEAD: {head}\nFILES READ: one.rs\nTEST-GAMING: no\n\
            FINDING: HIGH one.rs:1 - fixture\nVERDICT: REQUEST_CHANGES\n")});
    let state = review.path().join("state");
    let directory = state.join("runs").join(&run);
    fs::create_dir_all(&directory).unwrap();
    fs::write(directory.join("record.json"), record.to_string()).unwrap();
    let saved = json!({"attempts":[[{"id":run,"dispatched":0}],[],[]]});
    fs::create_dir_all(state.join("review-parts")).unwrap();
    let slot = state
        .join("review-parts")
        .join(format!("{}.json", "d".repeat(64)));
    fs::write(slot, saved.to_string()).unwrap();

    review.release(PRIMARY, "pass");
    let joined = review.dispatch(false, 60);
    assert_eq!(joined["verdict"], "REQUEST_CHANGES", "{joined}");
    let seats = joined["seats"].as_array().unwrap();
    assert_eq!(seats.len(), 4, "{joined}");
    assert!(seats.iter().any(|seat| seat["run_id"] == run.as_str()));
}
