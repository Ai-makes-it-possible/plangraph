//! Seed graphs for the Keeper prerequisite daemon tests.

use super::daemon::lane;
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
        ],
    )
}

/// Give each proposed item a path to a goal without altering its own dependencies.
pub(super) fn with_goal(id: &str, mut items: Vec<Value>) -> Vec<Value> {
    let mut goal = lane(id);
    goal["kind"] = json!("goal");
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

/// Check the exact seed definitions with Keeper's normalization and graph validator.
pub(super) fn assert_valid_seed(rows: &[Value]) {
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
        let raw = json.call_method1("loads", (serde_json::to_string(rows).unwrap(),))?;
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
