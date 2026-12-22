//! Seed graphs for the Keeper prerequisite daemon tests.

use super::daemon::{lane, row, Keeper};
use super::fixture::{declarations, scaffold};
use pyo3::prelude::*;
use pyo3::types::PyList;
use serde_json::{json, Value};
use std::path::Path;

/// Seed ungoverned work, cross-project aliases, and cancellation controls.
pub(super) fn definition_seed() -> Vec<Value> {
    let mut items = vec![lane("DEP"), lane("MANUAL"), lane("STOPPED")];
    for id in ["OLD", "SELF", "ONLY"] {
        let mut item = lane(id);
        item["project"] = json!("other");
        items.push(item);
    }
    with_goal("SEED-GOAL", items)
}

/// Use the same work definition for the preview and its subsequent create.
pub(super) fn work_definition() -> Vec<Value> {
    let mut work = lane("WORK");
    work["description"] = json!(concat!(
        "Why: Callers can name a required edge more than once through a bare key or an alias.\n",
        "How: Submit equivalent bare, qualified and aliased dependencies and compare the stored edges."
    ));
    work["depends_on"] = json!(["MANUAL", "DEP", "demo:DEP", "other:OLD", "demo:OLD"]);
    with_goal("WORK-GOAL", vec![work])
}

/// Seed lanes with different readiness outcomes and a train prerequisite.
pub(super) fn readiness_seed() -> Vec<Value> {
    let mut hold = lane("HOLD");
    hold["priority"] = json!(10);
    let mut goes = lane("GOES");
    goes["priority"] = json!(3);
    let mut wrong = lane("INVALID");
    wrong["design_ref"] = json!("docs/specs/HOLD.md");
    let mut train = lane("TRAIN");
    train["depends_on"] = json!(["DEP"]);
    with_goal(
        "READY-GOAL",
        vec![
            hold,
            train,
            lane("MISSING"),
            lane("CANCEL-BLOCKED"),
            wrong,
            goes,
            lane("DEP"),
            lane("DONE"),
            lane("STOPPED"),
            lane("LEGACY"),
            lane("BAD-DECLARATION"),
        ],
    )
}

/// Include a pre-rollout packet and a separately identified malformed declaration.
pub(super) fn compatibility_packets(root: &Path) {
    scaffold(root, "demo:LEGACY");
    declarations(root, "LEGACY", None, "");
    scaffold(root, "demo:BAD-DECLARATION");
    declarations(
        root,
        "BAD-DECLARATION",
        Some(json!([])),
        "- Held at dispatch false",
    );
}

/// An existing lane remains eligible and can be edited without dispatch declarations.
pub(super) fn check_legacy_ready(keeper: &Keeper, ready: &Value) {
    assert!(ready["items"]
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row["key"] == "demo:LEGACY"));
    assert_eq!(
        ready["spec_notices"],
        json!([{"key":"demo:LEGACY","code":"legacy_classification_needed"}])
    );
    keeper.json(
        "edit_definition",
        Some(json!({"key":"demo:LEGACY","fields":{"title":"Edited legacy fixture"}})),
    );
    assert_eq!(
        row(&keeper.snapshot(), "demo:LEGACY")["title"],
        "Edited legacy fixture"
    );
}

/// Give each proposed item a path to a goal without altering its own dependencies.
pub(super) fn with_goal(id: &str, mut items: Vec<Value>) -> Vec<Value> {
    let mut goal = lane(id);
    goal["kind"] = json!("goal");
    goal["description"] = json!(concat!(
        "Why: The proposed work must be reachable from a Keeper goal.\n",
        "How: Make this goal depend on each item in the fixture batch."
    ));
    goal["depends_on"] = json!(items
        .iter()
        .map(|row| {
            format!(
                "{}:{}",
                row["project"].as_str().unwrap(),
                row["id"].as_str().unwrap()
            )
        })
        .collect::<Vec<_>>());
    items.push(goal);
    items
}

/// Check row-level preview validation and the seed graph without starting Keeper.
pub(super) fn assert_valid_seed(rows: &[Value], preview: &[Value]) {
    Python::attach(|py| -> PyResult<()> {
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../src");
        py.import("sys")?
            .getattr("path")?
            .call_method1("insert", (0, source.to_str().unwrap()))?;
        let class = py.import("plangraph.keeper.store")?.getattr("Store")?;
        let store = class.call_method1("__new__", (&class,))?;
        // An empty graph has no aliases to resolve.
        store.setattr("resolve_key", py.import("builtins")?.getattr("str")?)?;
        let json = py.import("json")?;
        let principal = py
            .import("plangraph.keeper.auth")?
            .getattr("Principal")?
            .call1(("fixture-router", "router"))?;
        let preview = json.call_method1("loads", (serde_json::to_string(preview).unwrap(),))?;
        store.call_method1("_check_create_rows", (&principal, &preview))?;
        let raw = json.call_method1("loads", (serde_json::to_string(rows).unwrap(),))?;
        store.call_method1("_check_create_rows", (&principal, &raw))?;
        let normalized = PyList::empty(py);
        for row in raw.try_iter()? {
            normalized.append(store.call_method1("_normalise", (row?,))?)?;
        }
        let problems = py
            .import("plangraph.views")?
            .call_method1("validate", (normalized,))?;
        assert_eq!(problems.len()?, 0, "{problems}");
        Ok(())
    })
    .unwrap();
}
