//! Seed graphs for the Keeper prerequisite daemon tests.

use super::daemon::{lane, row, Keeper};
use super::fixture::{declarations, git, govern, repo, scaffold};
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
    assert!(ready["spec_notices"]
        .as_array()
        .unwrap()
        .contains(&json!({"key":"demo:LEGACY","code":"legacy_classification_needed"})));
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

/// Exercise the same seven packet classes through authenticated create, ready and edit.
#[test]
fn packet_classes_preserve_definition_and_ready_compatibility() {
    let cases = [
        ("UNLINKED", Some("needs_spec")),
        ("MISSING", Some("needs_spec")),
        ("INCOMPLETE", Some("needs_spec")),
        ("BAD-DECLARATION", Some("unverified_packet")),
        ("LEGACY", Some("legacy_classification_needed")),
        ("MET", None),
        ("UNMET", None),
    ];
    let repo = repo();
    let root = repo.path();
    compatibility_packets(root);
    scaffold(root, "demo:INCOMPLETE");
    std::fs::remove_file(root.join("docs/specs/INCOMPLETE.tree.tsv")).unwrap();
    for (id, dep) in [("MET", "demo:FINISHED"), ("UNMET", "demo:WAITING")] {
        scaffold(root, &format!("demo:{id}"));
        govern(root, id, &[dep], &[], false);
    }
    git(root, &["add", "docs"]);
    git(root, &["commit", "-qm", "packet classes"]);
    let Some(mut keeper) = Keeper::start(root) else {
        return;
    };
    keeper.json(
        "import_items",
        Some(json!({"items": with_goal("DEPS", vec![
            lane("FINISHED"), lane("WAITING")
        ])})),
    );
    keeper
        .admin
        .execute(
            "UPDATE items SET state='done' WHERE key='demo:FINISHED'",
            &[],
        )
        .unwrap();

    let definitions = cases
        .iter()
        .enumerate()
        .map(|(i, (id, _))| {
            let mut def = lane(id);
            def["description"] = json!(
                "Why: Exercise the packet compatibility contract.
How: Create and edit this fixture lane."
            );
            def["priority"] = json!(6 - i);
            if *id != "UNLINKED" {
                def["design_ref"] = json!(format!("docs/specs/{id}.md"));
            }
            def
        })
        .collect();
    let create = keeper.json(
        "create_items",
        Some(json!({"items":with_goal("ALL-CLASSES", definitions)})),
    );
    let expected: Vec<_> = cases
        .iter()
        .filter_map(|(id, code)| Some(json!({"key":format!("demo:{id}"),"code":(*code)?})))
        .collect();
    assert_eq!(create["spec_notices"], json!(expected));

    let created = keeper.snapshot();
    assert_eq!(
        row(&created, "demo:MET")["depends_on"],
        json!(["demo:FINISHED"])
    );
    assert_eq!(
        row(&created, "demo:UNMET")["depends_on"],
        json!(["demo:WAITING"])
    );
    std::fs::write(root.join("docs/design.md"), "# Shared design guidance\n").unwrap();
    git(root, &["add", "docs/design.md"]);
    git(root, &["commit", "-qm", "shared docs update"]);
    // Reproduce an existing definition from before prerequisites were materialized.
    keeper
        .admin
        .execute("DELETE FROM edges WHERE src='demo:UNMET'", &[])
        .unwrap();
    let ready = keeper.json("ready?fmt=json&project=demo&all=1", None);
    let candidate_keys: Vec<_> = ready["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|row| row["key"].as_str())
        .collect();
    let projected: Vec<_> = candidate_keys
        .into_iter()
        .filter(|key| cases.iter().any(|(id, _)| *key == format!("demo:{id}")))
        .collect();
    assert_eq!(
        projected,
        [
            "demo:UNLINKED",
            "demo:MISSING",
            "demo:INCOMPLETE",
            "demo:BAD-DECLARATION",
            "demo:LEGACY",
            "demo:MET"
        ]
    );
    let notice_rows = ready["spec_notices"].as_array().unwrap();
    for expected in &expected {
        assert_eq!(
            notice_rows
                .iter()
                .filter(|notice| *notice == expected)
                .count(),
            1
        );
    }
    assert_eq!(
        ready["spec_blocked"],
        json!([{"key":"demo:UNMET","reasons":[
            {"code":"missing_edge","prerequisite":"demo:WAITING","state":"open"},
            {"code":"unmet_prerequisite","prerequisite":"demo:WAITING","state":"open"}
        ]}])
    );

    for (id, code) in cases {
        let key = format!("demo:{id}");
        let result = keeper.json(
            "edit_definition",
            Some(json!({
                "key":key,"fields":{"title":"Edited packet class"}
            })),
        );
        if let Some(code) = code {
            assert_eq!(result["spec_notices"], json!([{"key":key,"code":code}]));
        } else {
            assert!(result.get("spec_notices").is_none());
        }
    }
    let edited = keeper.snapshot();
    assert_eq!(
        row(&edited, "demo:UNMET")["depends_on"],
        json!(["demo:WAITING"])
    );
    assert_eq!(
        row(&edited, "demo:MET")["depends_on"],
        json!(["demo:FINISHED"])
    );
}
