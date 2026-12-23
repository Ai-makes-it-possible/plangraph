//! The Keeper reads the decisions once per request, outside its lock, and checks them at commit.
#![cfg(unix)]
#[allow(dead_code)]
#[path = "keeper_merge_refresh/prerequisites/daemon.rs"]
mod daemon;
#[allow(dead_code)]
#[path = "keeper_merge_refresh/prerequisites/fixture.rs"]
mod fixture;
#[path = "../../test_support/keeper_postgres.rs"]
mod keeper_postgres;
#[path = "../../test_support/python.rs"]
mod test_python;
#[path = "keeper_decision_reads/world.rs"]
mod world;

use serde_json::{json, Value};
use std::{
    thread,
    time::{Duration, Instant},
};
use world::{close_ops, closing, document, World, LANES};

const UNREADABLE: &str = "could not read the decisions file (DecisionsFetchFailed)";
const THREE_MOVES: &str = "the decisions changed three times while this request ran, send it again";
const UNCHECKED: &str = "the decisions could not be checked, send it again";

/// Hold the first fetch of `verb`, answer a second locked request, then let the first finish.
fn while_the_fetch_is_held(world: &World, verb: &'static str, body: Value) -> (u16, Value) {
    world.set("hold");
    let post = world.keeper.poster();
    let request = thread::spawn(move || post(verb, body));
    world.wait_until_held();
    let (status, reply) = world.post("set_priority", json!({"key":"demo:OTHER","n":3}));
    assert_eq!(status, 200, "a second request needs the lock: {reply}");
    world.release();
    request.join().unwrap()
}

/// Claim demo:OTHER and submit it on D-0001, so that it can be reopened.
fn put_in_review(world: &World) {
    let holder = |verb, body| {
        let (status, reply) = world.keeper.post_as_holder(verb, body);
        assert_eq!(status, 200, "{verb}: {reply}");
        reply
    };
    let epoch = holder("claim", json!({"key":"demo:OTHER"}))["epoch"].clone();
    let evidence =
        json!({"key":"demo:OTHER","epoch":epoch,"kind":"decision","ref":{"id":"D-0001"}});
    holder("add_evidence", evidence);
    holder("submit", json!({"key":"demo:OTHER","epoch":epoch}));
}

#[test]
fn four_ops_fetch_once_while_another_request_takes_the_lock() {
    let Some(world) = World::start(false) else {
        return;
    };
    world.seed(&["A", "B"]);
    let (status, reply) =
        while_the_fetch_is_held(&world, "apply_ops", world.close_batch(&["A", "B"]));
    assert_eq!((status, &reply["applied"]), (200, &json!(4)), "{reply}");
    assert_eq!(world.calls(), ["fetch", "ls-remote"]);
    assert_eq!(world.blob_reads(), ["cat-file"]);
}

#[test]
fn twenty_ops_fetch_once_and_a_batch_without_a_decision_never() {
    let Some(world) = World::start(false) else {
        return;
    };
    world.seed(&LANES[..10]);
    let ops: Vec<Value> = (0..20)
        .map(|n| json!({"op":"priority","key":format!("demo:K{}", n % 10),"priority":n % 9}))
        .collect();
    let (status, reply) = world.post("apply_ops", json!({ "ops": ops }));
    assert_eq!(status, 200, "{reply}");
    assert!(world.calls().is_empty(), "{:?}", world.calls());
    let (status, reply) = world.post("apply_ops", world.close_batch(&LANES[..10]));
    assert_eq!((status, &reply["applied"]), (200, &json!(20)), "{reply}");
    assert_eq!(world.calls(), ["fetch", "ls-remote"]);
}

#[test]
fn a_dry_run_fetches_once_before_the_lock_and_writes_nothing() {
    let Some(mut world) = World::start(false) else {
        return;
    };
    world.seed(&["A", "B"]);
    let mut body = world.close_batch(&["A", "B"]);
    body["dry_run"] = json!(true);
    let (status, reply) = while_the_fetch_is_held(&world, "apply_ops", body.clone());
    assert_eq!((status, &reply["dry_run"]), (200, &json!(true)), "{reply}");
    assert_eq!(world.calls(), ["fetch"]);
    let before = world.state();
    assert_eq!(world.post("apply_ops", body).0, 200);
    assert_eq!(world.state(), before);
}

#[test]
fn an_unreachable_origin_refuses_as_before_and_waits_without_the_lock() {
    let (Some(plain), Some(native)) = (World::start(true), World::start(false)) else {
        return;
    };
    let attach = json!({"key":"demo:A","kind":"decision","ref":{"id":"D-0001"}});
    for world in [&plain, &native] {
        world.seed(&["A", "B"]);
        assert_eq!(world.post("add_evidence_router", attach.clone()).0, 200);
        put_in_review(world);
        world.set("offline");
        world.forget_calls();
    }
    let before = plain.post("apply_ops", plain.close_batch(&["A", "B"]));
    let after = while_the_fetch_is_held(&native, "apply_ops", native.close_batch(&["A", "B"]));
    assert_eq!(after, before);
    assert_eq!(after.0, 400, "{after:?}");
    let (old, new) = (plain.calls().len(), native.calls().len());
    assert!(
        new <= old + 1,
        "only the early read is extra: {old} then {new}"
    );

    // A strict reader's refusal is the same as well.
    let strict = [plain, native].map(|world| {
        let batch = world.batch_ref();
        let close = json!({"key":"demo:A","batch_ref":batch});
        let reopen = json!({"key":"demo:OTHER","reason":"x","decision_id":"D-0001"});
        [("close_on_decision", close), ("reopen", reopen)].map(|(verb, body)| {
            let (status, reply) = world.post(verb, body);
            (status, reply["error"].clone(), reply["msg"].clone())
        })
    });
    assert_eq!(strict[1], strict[0]);
    assert!(
        strict[1][0].2.as_str().unwrap().contains(UNREADABLE),
        "{strict:?}"
    );
    let reopened = strict[1][1].2.as_str().unwrap();
    assert!(
        reopened.contains("decision D-0001 is not in the decisions file"),
        "{reopened}"
    );
}

#[test]
fn a_short_fault_of_the_early_read_is_tried_again() {
    let Some(world) = World::start(false) else {
        return;
    };
    world.seed(&["A"]);
    world.set("blip");
    let (status, reply) = world.post("apply_ops", world.close_batch(&["A"]));
    assert_eq!(status, 200, "{reply}");
    assert_eq!(world.calls(), ["fetch", "fetch", "ls-remote"]);
}

#[test]
fn a_row_that_takes_the_decision_back_before_the_commit_refuses() {
    let Some(mut world) = World::start(false) else {
        return;
    };
    world.seed(&["A"]);
    let before = world.state();
    world.land_before_commit(&[document(&[
        closing(&["OTHER"]),
        ("D-0002", "Takes back D-0001 for demo:A.".to_owned()),
    ])]);
    let (status, reply) = world.post("apply_ops", world.close_batch(&["A"]));
    assert_eq!(status, 400, "{reply}");
    let message = reply["msg"].as_str().unwrap();
    assert!(
        message.contains("the decision closes ['demo:OTHER'], not demo:A"),
        "{message}"
    );
    assert_eq!(world.calls(), ["fetch", "ls-remote", "fetch"]);
    assert_eq!(
        world.state(),
        before,
        "the first attempt left something behind"
    );
}

#[test]
fn a_head_that_moves_is_run_again_and_three_moves_refuse() {
    let Some(mut world) = World::start(false) else {
        return;
    };
    world.seed(&["A", "B"]);
    let later = |count: usize| {
        let mut rows = vec![closing(&LANES)];
        rows.extend((0..count).map(|_| ("D-0002", "Something else.".to_owned())));
        document(&rows)
    };
    world.land_before_commit(&[later(1)]);
    let (status, reply) = world.post("apply_ops", world.close_batch(&["B"]));
    assert_eq!(status, 200, "{reply}");
    assert_eq!(world.calls(), ["fetch", "ls-remote", "fetch", "ls-remote"]);

    world.forget_calls();
    let before = world.state();
    world.land_before_commit(&[later(2), later(3), later(4)]);
    let (status, reply) = world.post("apply_ops", world.close_batch(&["A"]));
    assert_eq!(
        (status, reply["error"].as_str(), reply["msg"].as_str()),
        (409, Some("conflict"), Some(THREE_MOVES))
    );
    assert_eq!(world.calls(), ["fetch", "ls-remote"].repeat(3));
    assert_eq!(world.state(), before);
    let (status, reply) = world.post("apply_ops", world.close_batch(&["A"]));
    assert_eq!(status, 200, "{reply}");
}

#[test]
fn the_read_after_a_moved_head_leaves_the_lock_to_others() {
    let Some(world) = World::start(false) else {
        return;
    };
    world.seed(&["B"]);
    world.land_before_commit(&[document(&[
        closing(&LANES),
        ("D-0002", "Something else.".to_owned()),
    ])]);
    // The head question of the first attempt makes the next fetch wait.
    world.set("hold_next");
    let post = world.keeper.poster();
    let body = world.close_batch(&["B"]);
    let request = thread::spawn(move || post("apply_ops", body));
    world.wait_until_held();
    let (status, reply) = world.post("set_priority", json!({"key":"demo:OTHER","n":3}));
    assert_eq!(status, 200, "a second request needs the lock: {reply}");
    world.release();
    assert_eq!(request.join().unwrap().0, 200);
    assert_eq!(world.calls(), ["fetch", "ls-remote", "fetch", "ls-remote"]);
}

#[test]
fn a_head_that_cannot_be_read_refuses_like_an_unreadable_origin() {
    let Some(mut world) = World::start(false) else {
        return;
    };
    world.seed(&["A"]);
    let before = world.state();
    world.set("deaf");
    let (status, reply) = world.post("apply_ops", world.close_batch(&["A"]));
    assert_eq!(
        (status, reply["error"].as_str(), reply["msg"].as_str()),
        (400, Some("evidence_unverified"), Some(UNREADABLE))
    );
    assert_eq!(world.state(), before);
}

#[test]
fn a_decision_write_with_an_absolute_request_target_is_checked() {
    let Some(world) = World::start(false) else {
        return;
    };
    world.seed(&["A"]);
    let body = world.close_batch(&["A"]).to_string();
    let (status, reply) = world.post_raw(true, "apply_ops", &body);
    assert_eq!(status, 200, "{reply}");
    assert_eq!(world.calls(), ["fetch", "ls-remote"]);
}

#[test]
fn a_number_no_float_holds_in_an_unused_field_keeps_the_check() {
    let Some(world) = World::start(false) else {
        return;
    };
    world.seed(&["A"]);
    let body = world
        .close_batch(&["A"])
        .to_string()
        .replacen('{', r#"{"unused":1e999,"#, 1);
    let (status, reply) = world.post_raw(false, "apply_ops", &body);
    assert_eq!(status, 200, "{reply}");
    assert_eq!(world.calls(), ["fetch", "ls-remote"]);
}

#[test]
fn a_database_lost_during_the_roll_back_of_a_moved_head_is_not_run_again() {
    let Some(mut world) = World::start(false) else {
        return;
    };
    world.seed(&["B"]);
    world.land_before_commit(&[document(&[
        closing(&LANES),
        ("D-0002", "Something else.".to_owned()),
    ])]);
    let origin = world.base().join("origin.git");
    let before = fixture::git(&origin, &["rev-parse", "main"]);
    world.set("hold_answer");
    let post = world.keeper.poster();
    let body = world.close_batch(&["B"]);
    let request = thread::spawn(move || post("apply_ops", body));
    world.wait_until_held();
    let held = Instant::now();
    // The push succeeded and the probe returned it: only the guard for a moved head is left.
    let moved = fixture::git(&origin, &["rev-parse", "main"]);
    assert_ne!(moved, before);
    let answer = std::fs::read_to_string(world.base().join("ctl/answer")).unwrap();
    assert_eq!(answer, format!("{moved}\trefs/heads/main\n"));
    // End the session that holds the write lock, so the roll back cannot reach the database.
    let ended = world
        .keeper
        .admin
        .query(
            "SELECT pg_terminate_backend(pid, 3000) FROM pg_locks WHERE locktype = 'advisory' \
             AND granted AND database = (SELECT oid FROM pg_database WHERE datname = current_database()) \
             AND objsubid = 2 AND classid = 7366401 AND objid = hashtext(current_schema())::oid",
            &[],
        )
        .unwrap();
    assert_eq!(ended.len(), 1);
    world.release();
    assert!(
        held.elapsed() < Duration::from_secs(4),
        "the answer was too late"
    );
    let (status, reply) = request.join().unwrap();
    assert_eq!(status, 503, "{reply}");
    assert_eq!(world.calls(), ["fetch", "ls-remote"]);
}

#[test]
fn a_remote_that_hangs_at_the_commit_holds_the_lock_five_seconds() {
    let Some(world) = World::start(false) else {
        return;
    };
    world.seed(&["A"]);
    world.set("hang");
    let post = world.keeper.poster();
    let body = world.close_batch(&["A"]);
    let request = thread::spawn(move || post("apply_ops", body));
    let deadline = Instant::now() + Duration::from_secs(20);
    while !world.calls().contains(&"ls-remote".to_owned()) {
        assert!(Instant::now() < deadline, "the head was never asked for");
        thread::sleep(Duration::from_millis(10));
    }
    let started = Instant::now();
    let (status, reply) = world.post("set_priority", json!({"key":"demo:OTHER","n":3}));
    assert_eq!(status, 200, "{reply}");
    let waited = started.elapsed();
    assert!(waited < Duration::from_secs(7), "{waited:?}");
    let (status, reply) = request.join().unwrap();
    assert_eq!(
        (status, reply["error"].as_str(), reply["msg"].as_str()),
        (409, Some("conflict"), Some(UNCHECKED))
    );
    // The refused batch left nothing behind: it still applies.
    world.clear("hang");
    let (status, reply) = world.post("apply_ops", world.close_batch(&["A"]));
    assert_eq!(status, 200, "{reply}");
}

#[test]
fn a_right_answer_after_the_five_seconds_commits_nothing() {
    let Some(mut world) = World::start(false) else {
        return;
    };
    world.seed(&["A"]);
    let before = world.state();
    world.set("late");
    let body = world.close_batch(&["A"]).to_string();
    let (status, reply) = world.post_raw(false, "apply_ops", &body);
    assert_eq!(
        (status, reply["error"].as_str(), reply["msg"].as_str()),
        (409, Some("conflict"), Some(UNCHECKED))
    );
    assert_eq!(world.calls(), ["fetch", "ls-remote"]);
    assert_eq!(world.state(), before);
}

#[test]
fn evidence_that_does_not_use_the_document_is_recorded_while_origin_is_away() {
    let Some(world) = World::start(false) else {
        return;
    };
    world.seed(&["A"]);
    world.set("deaf");
    let attach = json!({"key":"demo:A","kind":"decision","ref":{"id":"unknown"}});
    let (status, reply) = world.post("add_evidence_router", attach);
    assert_eq!(status, 200, "{reply}");
    assert_eq!(reply["verified"], json!(false), "{reply}");
    assert_eq!(world.calls(), ["fetch"]);
}

#[test]
fn requests_on_other_threads_read_their_own_document() {
    let Some(world) = World::start(false) else {
        return;
    };
    world.seed(&["A", "B"]);
    world.set("hold");
    let post = world.keeper.poster();
    let body = world.close_batch(&["A"]);
    let first = thread::spawn(move || post("apply_ops", body));
    world.wait_until_held();
    let (status, reply) = world.post("apply_ops", world.close_batch(&["B"]));
    assert_eq!(status, 200, "{reply}");
    assert_eq!(world.calls(), ["fetch", "fetch", "ls-remote"]);
    world.release();
    assert_eq!(first.join().unwrap().0, 200);
}

#[test]
fn single_verbs_read_before_their_lock() {
    let Some(world) = World::start(false) else {
        return;
    };
    world.seed(&["A", "B"]);
    let attach = json!({"key":"demo:A","kind":"decision","ref":{"id":"D-0001"}});
    let (status, reply) = while_the_fetch_is_held(&world, "add_evidence_router", attach);
    assert_eq!(status, 200, "{reply}");
    assert_eq!(world.calls(), ["fetch", "ls-remote"]);

    world.forget_calls();
    let close = json!({"key":"demo:A","batch_ref":world.batch_ref()});
    let (status, reply) = while_the_fetch_is_held(&world, "close_on_decision", close);
    assert_eq!((status, &reply["state"]), (200, &json!("done")), "{reply}");
    assert_eq!(world.calls(), ["fetch", "ls-remote"]);

    let (status, claimed) = world
        .keeper
        .post_as_holder("claim", json!({"key":"demo:OTHER"}));
    assert_eq!(status, 200, "{claimed}");
    let epoch = claimed["epoch"].clone();
    let evidence =
        json!({"key":"demo:OTHER","epoch":epoch,"kind":"decision","ref":{"id":"D-0001"}});
    world.forget_calls();
    let (status, reply) = world.keeper.post_as_holder("add_evidence", evidence);
    assert_eq!(status, 200, "{reply}");
    assert_eq!(world.calls(), ["fetch", "ls-remote"]);
    let submit = json!({"key":"demo:OTHER","epoch":epoch});
    let (status, reply) = world.keeper.post_as_holder("submit", submit);
    assert_eq!(status, 200, "{reply}");

    // Another claimed lane answers the lock probe: OTHER is in review now.
    world.forget_calls();
    world.set("hold");
    let post = world.keeper.poster();
    let reopen = json!({"key":"demo:OTHER","reason":"again","decision_id":"D-0001"});
    let request = thread::spawn(move || post("reopen", reopen));
    world.wait_until_held();
    let (status, reply) = world.post("set_priority", json!({"key":"demo:B","n":2}));
    assert_eq!(status, 200, "{reply}");
    world.release();
    let (status, reply) = request.join().unwrap();
    assert_eq!(
        (status, &reply["state"]),
        (200, &json!("claimed")),
        "{reply}"
    );
    assert_eq!(world.calls(), ["fetch", "ls-remote"]);

    // A GO-row close reads its row early too; its refusal is its own: this project has no remote.
    world.forget_calls();
    let merged = json!({"key":"demo:OTHER","decision_id":"D-0001"});
    let (status, reply) = world.post("close_merged", merged);
    assert_eq!(
        (status, reply["error"].as_str(), reply["msg"].as_str()),
        (
            400,
            Some("evidence_unverified"),
            Some("merged_default_ref_refresh_failed")
        )
    );
    assert_eq!(world.calls(), ["fetch"]);
}

#[test]
fn answers_rows_and_events_match_the_keeper_without_the_hooks() {
    let (Some(plain), Some(native)) = (World::start(true), World::start(false)) else {
        return;
    };
    let [before, after] = [plain, native].map(|mut world| {
        world.seed(&["A", "B", "K0", "K1"]);
        let batch = world.batch_ref();
        let mut refused: Vec<Value> = close_ops("A", "D-0099").to_vec();
        refused.push(json!({"op":"close_on_decision","key":"demo:K0"}));
        refused.push(json!({"op":"priority","key":"demo:K1","priority":4}));
        let mut mixed: Vec<Value> = close_ops("A", "D-0001").to_vec();
        mixed.push(json!({"op":"priority","key":"demo:K1","priority":4}));
        mixed.push(
            json!({"op":"add_evidence","key":"demo:B","kind":"decision","ref":{"id":"D-0001"}}),
        );
        let mut replies = vec![
            world.post("apply_ops", json!({"ops":refused,"batch_ref":batch})),
            world.post(
                "apply_ops",
                json!({"ops":mixed,"batch_ref":batch,"dry_run":true}),
            ),
            world.post("apply_ops", json!({"ops":mixed,"batch_ref":batch})),
            world.post(
                "close_on_decision",
                json!({"key":"demo:B","batch_ref":batch}),
            ),
            world.post(
                "close_on_decision",
                json!({"key":"demo:K0","batch_ref":batch}),
            ),
            world.post(
                "reopen",
                json!({"key":"demo:K0","reason":"x","decision_id":"D-0001"}),
            ),
        ];
        let text = serde_json::to_string(&replies).unwrap();
        let base = world.base().display().to_string();
        replies = serde_json::from_str(&text.replace(&base, "ROOT")).unwrap();
        (replies, world.state())
    });
    assert_eq!(after.0, before.0);
    assert_eq!(after.1, before.1);
}
