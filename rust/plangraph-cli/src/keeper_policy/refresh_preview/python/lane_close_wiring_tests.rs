//! Who installs the classes, who warms their proofs and which forge answers they trust.
use super::{adapter, add_unmerged_lane, guard, leftover_lanes, open_lanes, Python};
use crate::keeper_policy::refresh_preview::daemon::test_support;
use serde_json::{json, Value};

fn interpreter(name: &str) -> Option<Python> {
    test_support::interpreter_for(module_path!(), name)
}

/// The daemon and the preview bind lanes through the delivery gate, so the gate must install them.
#[test]
fn the_delivery_gate_installs_lane_classification() {
    let Some(py) = interpreter("the_delivery_gate_installs_lane_classification") else {
        return;
    };
    let repo = leftover_lanes();
    assert!(guard(&py, &repo).is_err());
    py.bind_delivery_gate().unwrap();
    assert_eq!(guard(&py, &repo).unwrap()[0]["subject"], "final");
}

/// A closed pull request is verified for one hosted repository; a changed origin keeps none of it.
#[test]
fn a_closed_pull_request_of_an_earlier_origin_excludes_nothing() {
    let Some(py) = interpreter("a_closed_pull_request_of_an_earlier_origin_excludes_nothing")
    else {
        return;
    };
    let repo = leftover_lanes();
    repo.git(&[
        "remote",
        "add",
        "origin",
        "https://github.com/fixture/lanes",
    ]);
    let none = py.module("builtins").unwrap().attr("None").unwrap();
    py.module("plangraph.keeper.context_sources")
        .unwrap()
        .set("_closed_lane_pr", &py.select_page(&none).unwrap())
        .unwrap();
    py.bind_lane_classification().unwrap();
    let git = adapter(&py, &repo);
    // The unfrozen read stores the content proof that the frozen reads below rely on.
    assert_eq!(open_lanes(&py, &git, false), json!([]));
    add_unmerged_lane(&repo);
    let tip = repo.git(&["rev-parse", "lane/item-wip"]);
    let read = |hosted: &str| {
        let text = |value: &str| py.text(value).unwrap();
        let identity = py
            .arguments(&[
                &text(repo.path().to_str().unwrap()),
                &text(hosted),
                &text("lane/item-wip"),
                &text(&tip),
            ])
            .unwrap();
        let cache = py.dict().unwrap();
        cache
            .method("__setitem__", &[&identity, &py.int(7).unwrap()])
            .unwrap();
        let yes = py.module("builtins").unwrap().attr("True").unwrap();
        py.module("plangraph.keeper.context_sources")
            .unwrap()
            .attr("open_lanes")
            .unwrap()
            .call(
                &[&git, &text("demo"), &text("demo:ITEM")],
                &[("frozen", &yes), ("cache", &cache)],
            )
            .unwrap()
            .decode_json::<Value>()
            .unwrap()
    };
    assert_eq!(read("fixture/lanes"), json!([]));
    assert_eq!(read("fixture/earlier"), Value::Null);
}

/// The refresh warm stores the content proofs that a frozen close after it relies on.
#[test]
fn the_lane_warm_leaves_proofs_for_a_frozen_close() {
    let Some(py) = interpreter("the_lane_warm_leaves_proofs_for_a_frozen_close") else {
        return;
    };
    let repo = leftover_lanes();
    py.bind_lane_classification().unwrap();
    let git = adapter(&py, &repo);
    assert_eq!(open_lanes(&py, &git, true), Value::Null);
    let index = py
        .json(&json!({"target": repo.git(&["rev-parse", "main"])}))
        .unwrap();
    crate::keeper_policy::refresh_preview::lanes::warm(
        &py,
        &py.dict().unwrap(),
        &git,
        &py.text("demo").unwrap(),
        &index,
        &["demo:ITEM"],
    )
    .unwrap();
    assert_eq!(open_lanes(&py, &git, true), json!([]));
}
