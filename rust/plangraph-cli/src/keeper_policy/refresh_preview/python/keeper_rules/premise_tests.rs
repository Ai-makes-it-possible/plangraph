//! A claim is outdated when a later decision changes the item, not when it orders it.
use super::super::batch::{invoke, method};
use super::fixture::{lost_call, Fixture};
use super::{MethodDef, Raw};
use crate::keeper_policy::refresh_preview::daemon::test_support::interpreter_for;
use serde_json::{json, Value};
use std::io::Write;

/// Lanes defined while D-1 was the newest decision any item cited.
fn with_lanes(fixture: &Fixture<'_>, ids: &[&str]) {
    let cited = json!([{"project":"demo","id":"CITED","under":"GOAL","title":"Red lamps",
        "done_criteria":"The lamps stay red.","description":"Why: D-1.\nHow: paint them."}]);
    fixture.call("create_items", "router", &[cited]).unwrap();
    for id in ids {
        let lane = json!([{"project":"demo","id":id,"under":"GOAL","title":format!("Work {id}"),
            "done_criteria":"It works.","description":"Why: ordered.\nHow: build it."}]);
        fixture.call("create_items", "router", &[lane]).unwrap();
    }
}

fn decide(fixture: &Fixture<'_>, id: &str, text: &str) {
    let mut log = std::fs::OpenOptions::new()
        .append(true)
        .open(fixture.root.path().join("DECISIONS.md"))
        .unwrap();
    writeln!(log, "| {id} | demo | {text} | operator | as ordered |").unwrap();
}

fn claim(fixture: &Fixture<'_>, id: &str) -> Result<Value, String> {
    fixture.call("claim", "lead", &[json!(format!("demo:{id}"))])
}

const CASES: [&str; 4] = [
    "PROD-FROM-MAIN-ONLY",
    "SPAWNER-DEFAULT-EFFORT-MEDIUM",
    "PHASE-LINE-GREEN-1",
    "LE-LESSON-ONE",
];

#[test]
fn a_decision_that_orders_an_item_lets_it_be_claimed() {
    let Some(py) = interpreter_for(
        module_path!(),
        "a_decision_that_orders_an_item_lets_it_be_claimed",
    ) else {
        return;
    };
    let fixture = Fixture::bound(&py);
    with_lanes(&fixture, &CASES);
    decide(
        &fixture,
        "D-5862",
        "Orders-Item: demo:PROD-FROM-MAIN-ONLY. Production runs from main.",
    );
    decide(
        &fixture,
        "D-5858",
        "Defines-Item: demo:SPAWNER-DEFAULT-EFFORT-MEDIUM; medium effort.",
    );
    decide(
        &fixture,
        "D-5837",
        "Orders-Item: demo:PHASE-LINE-GREEN-1, demo:LE-LESSON-ONE",
    );
    decide(
        &fixture,
        "D-5842",
        "GO #1 merged. GO-KEYS [demo:PHASE-LINE-GREEN-1] done.",
    );
    decide(&fixture, "D-5853", "Defines-Item: demo:LE-LESSON-ONE.");
    for id in &CASES[..2] {
        claim(&fixture, id).unwrap();
    }
    let keys: Vec<String> = CASES[2..].iter().map(|id| format!("demo:{id}")).collect();
    let batch = fixture.call("claim_batch", "lead", &[json!(keys)]).unwrap();
    for (row, key) in batch["results"].as_array().unwrap().iter().zip(&keys) {
        assert_eq!(row["key"], key.as_str(), "{batch}");
        assert!(row.get("error").is_none(), "{batch}");
    }
    let shown = fixture.show("demo:PHASE-LINE-GREEN-1");
    assert_eq!(shown["linked_decisions"], json!(["D-5837", "D-5842"]));
    assert_eq!(shown["newer_decisions"], json!([]));
}

#[test]
fn a_later_change_of_scope_still_needs_a_reconfirm() {
    let Some(py) = interpreter_for(
        module_path!(),
        "a_later_change_of_scope_still_needs_a_reconfirm",
    ) else {
        return;
    };
    let fixture = Fixture::bound(&py);
    with_lanes(&fixture, &["LAMP-POSTS", "LAMP-OIL-STORE"]);
    decide(
        &fixture,
        "D-2",
        "Orders-Item: demo:LAMP-POSTS. demo:LAMP-OIL-STORE moves indoors.",
    );
    decide(
        &fixture,
        "D-3",
        "Orders-Item: demo:LAMP-POSTS now without paint.",
    );
    let refused = claim(&fixture, "LAMP-POSTS").unwrap_err();
    assert!(refused.contains("premise outdated: D-3 "), "{refused}");
    let other = claim(&fixture, "LAMP-OIL-STORE").unwrap_err();
    assert!(other.contains("premise outdated: D-2 "), "{other}");

    let args = [json!("demo:LAMP-POSTS"), json!("D-3")];
    let denied = fixture.call("reconfirm", "lead", &args).unwrap_err();
    assert!(denied.starts_with("forbidden"), "{denied}");
    assert!(claim(&fixture, "LAMP-POSTS").is_err());
    fixture.call("reconfirm", "router", &args).unwrap();
    let audited = fixture.text_of(
        "SELECT actor FROM events WHERE type='premise_reconfirmed' AND key='demo:LAMP-POSTS'",
    );
    assert_eq!(audited, "router");
    claim(&fixture, "LAMP-POSTS").unwrap();
    decide(&fixture, "D-4", "demo:LAMP-POSTS become taller.");
    let shown = fixture.show("demo:LAMP-POSTS");
    assert_eq!(shown["newer_decisions"], json!(["D-4"]));
    let args = [json!("demo:LAMP-POSTS"), shown["epoch"].clone()];
    fixture.call("release", "lead", &args).unwrap();
    let outdated = claim(&fixture, "LAMP-POSTS").unwrap_err();
    assert!(outdated.contains("premise outdated: D-4 "), "{outdated}");
}

#[test]
fn one_batch_claims_the_ordered_item_and_refuses_the_changed_one() {
    let Some(py) = interpreter_for(
        module_path!(),
        "one_batch_claims_the_ordered_item_and_refuses_the_changed_one",
    ) else {
        return;
    };
    let fixture = Fixture::bound(&py);
    with_lanes(&fixture, &["LAMP-POSTS", "LAMP-OIL-STORE"]);
    decide(
        &fixture,
        "D-2",
        "Orders-Item: demo:LAMP-POSTS. demo:LAMP-OIL-STORE moves indoors.",
    );
    let keys = ["demo:LAMP-POSTS", "demo:LAMP-OIL-STORE"];
    let batch = fixture.call("claim_batch", "lead", &[json!(keys)]).unwrap();
    let results = batch["results"].as_array().unwrap();
    let answered: Vec<_> = results
        .iter()
        .map(|row| (row["key"].as_str(), row["error"].as_str()))
        .collect();
    assert_eq!(
        answered,
        [(Some(keys[0]), None), (Some(keys[1]), Some("bad_state"))],
        "{batch}"
    );
    let message = results[1]["msg"].as_str().unwrap();
    assert!(message.contains("premise outdated: D-2 "), "{batch}");
    assert_eq!(fixture.show(keys[0])["state"], "claimed");
    assert_eq!(fixture.show(keys[1])["state"], "open");
    for (key, ok) in [(keys[0], "1"), (keys[1], "0")] {
        let audited = fixture.text_of(&format!(
            "SELECT CAST(ok AS TEXT) FROM audit_log WHERE action='claim' AND key='{key}'"
        ));
        assert_eq!(audited, ok, "{key}");
    }
}

#[test]
fn keeper_alerts_count_the_claims_that_were_forced() {
    let Some(py) = interpreter_for(
        module_path!(),
        "keeper_alerts_count_the_claims_that_were_forced",
    ) else {
        return;
    };
    let fixture = Fixture::bound(&py);
    with_lanes(&fixture, &["LAMP-POSTS", "LAMP-OIL-STORE"]);
    let none = fixture.call("alerts", "router", &[]).unwrap();
    assert_eq!(none["force_stale_claims"], 0);
    decide(&fixture, "D-2", "demo:LAMP-POSTS become taller.");
    fixture
        .call(
            "claim",
            "lead",
            &[
                json!("demo:LAMP-POSTS"),
                Value::Null,
                json!("read it, unchanged"),
            ],
        )
        .unwrap();
    claim(&fixture, "LAMP-OIL-STORE").unwrap();
    let alerts = fixture.call("alerts", "router", &[]).unwrap();
    assert_eq!(alerts["force_stale_claims"], 1);
    let finding = alerts["findings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["code"] == "force_stale_claims")
        .unwrap();
    assert!(
        finding["msg"].as_str().unwrap().starts_with("1 claim"),
        "{alerts}"
    );
    let elsewhere = fixture.call("alerts", "router", &[json!("else")]).unwrap();
    assert_eq!(elsewhere["force_stale_claims"], 0);
}

static SWAP: MethodDef = method(c"test_lose_after_the_alert_rows", swap);

/// Stand in for the last read of the Store's alerts; the session is gone right after it.
unsafe extern "C" fn swap(payload: Raw, _: Raw) -> Raw {
    invoke(payload, std::ptr::null_mut(), |py, plan, _| {
        plan.tuple_at(0)?.set("conn", &plan.tuple_at(1)?)?;
        py.json(&json!([[], [], {}])).map(Some)
    })
}

#[test]
fn alerts_that_lose_the_connection_keep_its_class() {
    let Some(py) = interpreter_for(
        module_path!(),
        "alerts_that_lose_the_connection_keep_its_class",
    ) else {
        return;
    };
    let fixture = Fixture::bound(&py);
    let conn = py
        .module("types")
        .unwrap()
        .attr("SimpleNamespace")
        .unwrap()
        .call(&[], &[("execute", &lost_call(&py))])
        .unwrap();
    let plan = py.arguments(&[&fixture.store, &conn]).unwrap();
    let rows = py.scoped_callable(&SWAP, &plan).unwrap();
    fixture.store.set("_alert_rows", &rows).unwrap();
    let failed = fixture.call("alerts", "router", &[]).unwrap_err();
    assert_eq!(failed, "ConnectionLost: statement");
}
