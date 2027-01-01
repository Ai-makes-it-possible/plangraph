//! Plan with the unchanged md-sync planner, then send its batch through Keeper's verb table.
use super::{Object, Python};
use crate::keeper_policy::refresh_preview::daemon::test_support;
use pg_worker_core::git_test_support;
use serde_json::{json, Value};
use std::{fs, path::Path};

#[path = "decision_guard_tests.rs"]
mod guard;
#[path = "decision_sync_store_tests.rs"]
pub(in crate::keeper_policy::refresh_preview::python) mod store;

pub(in crate::keeper_policy::refresh_preview::python) const LOG: &str =
    "router/docs/decisions-log.md";

fn interpreter(name: &str) -> Option<Python> {
    interpreter_in(module_path!(), name)
}

pub(in crate::keeper_policy::refresh_preview::python) fn interpreter_in(
    module: &str,
    name: &str,
) -> Option<Python> {
    let py = test_support::interpreter_for(module, name)?;
    let tools = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools");
    py.module("sys")
        .unwrap()
        .attr("path")
        .unwrap()
        .method(
            "insert",
            &[
                &py.int(0).unwrap(),
                &py.text(tools.to_str().unwrap()).unwrap(),
            ],
        )
        .unwrap();
    Some(py)
}

fn git(repo: &Path, args: &[&str]) {
    let output = git_test_support::command(repo).args(args).output().unwrap();
    assert!(output.status.success(), "{args:?} {output:?}");
}

/// A decisions repository whose `origin/main` holds one router row.
pub(in crate::keeper_policy::refresh_preview::python) struct Decisions {
    root: tempfile::TempDir,
}

impl Decisions {
    pub(in crate::keeper_policy::refresh_preview::python) fn new(cell: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        let origin = root.path().join("origin.git");
        let clone = root.path().join("data");
        fs::create_dir_all(&origin).unwrap();
        git(&origin, &["init", "-q", "--bare", "--initial-branch=main"]);
        git(
            root.path(),
            &["clone", "-q", origin.to_str().unwrap(), "data"],
        );
        fs::create_dir_all(clone.join("router/docs")).unwrap();
        fs::write(
            clone.join(LOG),
            format!("| D-7 | 2026-12-23 | {cell} | router |\n"),
        )
        .unwrap();
        git(&clone, &["add", "."]);
        git(&clone, &["commit", "-qm", "decision"]);
        git(&clone, &["push", "-q", "origin", "HEAD:main"]);
        Self { root }
    }

    pub(in crate::keeper_policy::refresh_preview::python) fn clone_path(
        &self,
    ) -> std::path::PathBuf {
        self.root.path().join("data")
    }

    /// Put `content` in place of the log on `branch` of the remote.
    pub(in crate::keeper_policy::refresh_preview::python) fn publish(
        &self,
        file: &str,
        content: &str,
        branch: &str,
    ) {
        let clone = self.clone_path();
        git(&clone, &["rm", "-q", LOG]);
        fs::create_dir_all(clone.join("router/docs")).unwrap();
        fs::write(clone.join(file), content).unwrap();
        git(&clone, &["add", "."]);
        git(&clone, &["commit", "-qm", "changed"]);
        git(&clone, &["push", "-q", "origin", &format!("HEAD:{branch}")]);
    }
}

fn item(extra: Value) -> Value {
    let mut item = json!({"key": "demo:A", "id": "A", "project": "demo", "state": "open",
        "review_tier": "none", "evidence_kinds": ["decision"], "evidence": [],
        "epoch": 0, "note": "", "description": "a setting", "done_criteria": "applied"});
    for (name, value) in extra.as_object().unwrap() {
        item[name] = value.clone();
    }
    item
}

/// What the unchanged md-sync plans for this row and item.
fn planned(py: &Python, decisions: &Decisions, item: &Value) -> Vec<Value> {
    let log = decisions.clone_path().join(LOG);
    let view = py
        .module("plangraph.keeper.evidence_decisions")
        .unwrap()
        .method(
            "DecisionsAdapter",
            &[&py.text(log.to_str().unwrap()).unwrap()],
        )
        .unwrap();
    let empty = py.json(&json!([])).unwrap();
    py.module("md_sync_plan")
        .unwrap()
        .attr("build_plan")
        .unwrap()
        .call(
            &[
                &empty,
                &empty,
                &empty,
                &empty,
                &py.json(&json!([item])).unwrap(),
            ],
            &[
                ("decisions_view", &view),
                (
                    "decisions_text",
                    &py.text(&fs::read_to_string(&log).unwrap()).unwrap(),
                ),
            ],
        )
        .unwrap()
        .attr("ops")
        .unwrap()
        .decode_json()
        .unwrap()
}

/// The reply of a keeper that applied every op.
fn applied(count: usize) -> Value {
    json!({"applied": count, "results": vec![json!({"key": "demo:A"}); count]})
}

/// Stand in for the store's rows and batch verb; the decisions row, its parser and the
/// live-evidence rule are Keeper's own.
struct Store<'py> {
    store: Object<'py>,
    apply: Object<'py>,
}

impl<'py> Store<'py> {
    fn new(py: &'py Python, decisions: &Decisions, item: &Value, replies: &Object<'py>) -> Self {
        let mock = |name: &str, value: &Object<'py>| {
            py.module("unittest.mock")
                .unwrap()
                .attr("Mock")
                .unwrap()
                .call(&[], &[(name, value)])
                .unwrap()
        };
        let namespace = py.module("types").unwrap().attr("SimpleNamespace").unwrap();
        let log = decisions.clone_path().join(LOG);
        let adapter = py
            .module("plangraph.keeper.evidence_decisions")
            .unwrap()
            .attr("DecisionsAdapter")
            .unwrap()
            .call(
                &[&py.text(log.to_str().unwrap()).unwrap()],
                &[(
                    "from_origin",
                    &py.module("builtins").unwrap().attr("True").unwrap(),
                )],
            )
            .unwrap();
        let context = namespace.call(&[], &[("decisions", &adapter)]).unwrap();
        let apply = mock("side_effect", replies);
        let store = namespace
            .call(
                &[],
                &[
                    ("_item", &mock("return_value", &py.json(item).unwrap())),
                    (
                        "resolve_key",
                        &py.module("builtins").unwrap().attr("str").unwrap(),
                    ),
                    ("now", &mock("return_value", &py.int(1).unwrap())),
                    ("_ctx", &mock("return_value", &context)),
                    ("apply_ops", &apply),
                ],
            )
            .unwrap();
        Self { store, apply }
    }

    /// Send the batch the way `apply_batch` posts it for md-sync.
    fn send(&self, py: &'py Python, ops: &[Value], role: &str) -> Value {
        let body = json!({"ops": ops, "batch": "md-sync", "batch_ref": "answers@0"});
        self.post(py, &body, role)
    }

    fn post(&self, py: &'py Python, body: &Value, role: &str) -> Value {
        let principal = py
            .module("types")
            .unwrap()
            .attr("SimpleNamespace")
            .unwrap()
            .call(&[], &[("role", &py.text(role).unwrap())])
            .unwrap();
        let body = py.json(body).unwrap();
        // The route reads `ops` through `need`; reading the body key is what the server's does.
        let need = py.module("operator").unwrap().attr("getitem").unwrap();
        py.module("plangraph.keeper.api_routes")
            .unwrap()
            .attr("ROUTER_VERBS")
            .unwrap()
            .method("__getitem__", &[&py.text("apply_ops").unwrap()])
            .unwrap()
            .call(&[&self.store, &principal, &body, &need], &[])
            .unwrap()
            .decode_json()
            .unwrap()
    }

    /// The ops of every `apply_ops` call, with its dry-run flag.
    fn calls(&self) -> Vec<(Vec<String>, bool)> {
        let calls = self.apply.attr("call_args_list").unwrap();
        let count: usize = calls.method("__len__", &[]).unwrap().decode_json().unwrap();
        (0..count)
            .map(|index| {
                let py = calls.python;
                let call = calls
                    .method("__getitem__", &[&py.int(index as _).unwrap()])
                    .unwrap();
                let ops: Vec<Value> = call
                    .attr("args")
                    .unwrap()
                    .tuple_at(1)
                    .unwrap()
                    .decode_json()
                    .unwrap();
                let dry: Value = call
                    .attr("kwargs")
                    .unwrap()
                    .method("get", &[&py.text("dry_run").unwrap()])
                    .unwrap()
                    .decode_json()
                    .unwrap();
                (
                    ops.iter()
                        .map(|op| op["op"].as_str().unwrap().to_owned())
                        .collect(),
                    dry == true,
                )
            })
            .collect()
    }

    fn last_ops(&self) -> Vec<Value> {
        let args = self.apply.attr("call_args").unwrap().attr("args").unwrap();
        args.tuple_at(1).unwrap().decode_json().unwrap()
    }
}

const NAMED: &str = "Closes: demo:A — branch rule set. no deploy needed: a host setting";

/// The row says nothing ships: note, evidence and close join md-sync's own move in one batch.
#[test]
fn a_named_reason_closes_the_item_in_the_same_pass() {
    let Some(py) = interpreter("a_named_reason_closes_the_item_in_the_same_pass") else {
        return;
    };
    let decisions = Decisions::new(NAMED);
    let item = item(json!({}));
    let ops = planned(&py, &decisions, &item);
    let names: Vec<_> = ops.iter().map(|op| op["op"].as_str().unwrap()).collect();
    assert_eq!(names, ["legacy_state"], "md-sync holds the close: {ops:?}");
    let replies = py.json(&json!([applied(4), applied(4)])).unwrap();
    let store = Store::new(&py, &decisions, &item, &replies);
    py.bind_decision_sync().unwrap();
    py.bind_decision_sync().unwrap();
    let reply = store.send(&py, &ops, "router");
    let full = ["edit", "legacy_state", "add_evidence", "close_on_decision"].map(String::from);
    assert_eq!(
        store.calls(),
        [(full.to_vec(), true), (full.to_vec(), false)]
    );
    let sent = store.last_ops();
    assert_eq!(sent[2]["ref"]["id"], "D-7");
    let note = sent[0]["fields"]["note"].as_str().unwrap();
    assert_eq!(note, "no deploy needed: a host setting (D-7)");
    let mut closed = item.clone();
    closed["note"] = json!(note);
    let held = py
        .module("plangraph.keeper.evidence_types")
        .unwrap()
        .method(
            "live_evidence_status",
            &[&py.json(&closed).unwrap(), &py.json(&json!([])).unwrap()],
        )
        .unwrap();
    assert_eq!(held.decode_json::<Value>().unwrap(), Value::Null);
    assert_eq!(reply["applied"], 1, "the caller sent one op: {reply}");
    assert_eq!(reply["results"].as_array().unwrap().len(), 1);

    // A preview rolls back, so it must not report a close.
    let replies = py.json(&json!([applied(4), applied(4)])).unwrap();
    let store = Store::new(&py, &decisions, &item, &replies);
    let body = json!({"ops": ops, "batch": "md-sync", "batch_ref": "answers@0", "dry_run": true});
    let reply = store.post(&py, &body, "router");
    assert_eq!(
        reply["warnings"],
        json!(["demo:A would close on D-7: no deploy needed: a host setting (D-7)"])
    );
}

/// md-sync closes an item that already names a reason itself; that batch passes through unchanged.
#[test]
fn md_syncs_own_close_passes_through_unchanged() {
    let Some(py) = interpreter("md_syncs_own_close_passes_through_unchanged") else {
        return;
    };
    let decisions = Decisions::new("Closes: demo:A");
    let item = item(json!({"description": "no deploy needed: a host setting"}));
    let ops = planned(&py, &decisions, &item);
    let replies = py.json(&json!([applied(3), applied(3)])).unwrap();
    let store = Store::new(&py, &decisions, &item, &replies);
    py.bind_decision_sync().unwrap();
    let reply = store.send(&py, &ops, "router");
    let names: Vec<_> = ops.iter().map(|op| op["op"].as_str().unwrap()).collect();
    assert_eq!(names, ["legacy_state", "add_evidence", "close_on_decision"]);
    assert_eq!(store.last_ops(), ops, "{reply}");
}

/// Without a named reason, or with a deploy to prove, nothing is added and the code is reported.
#[test]
fn missing_proof_is_reported_with_its_code_and_nothing_is_added() {
    let Some(py) = interpreter("missing_proof_is_reported_with_its_code_and_nothing_is_added")
    else {
        return;
    };
    py.bind_decision_sync().unwrap();
    for (cell, extra, expect) in [
        ("Closes: demo:A", json!({}), "live_evidence_missing"),
        (
            NAMED,
            json!({"done_criteria": "Live: the host shows it"}),
            "live_evidence_missing",
        ),
        (
            NAMED,
            json!({"evidence_kinds": ["deploy"]}),
            "not a declared decision-only item",
        ),
        (
            NAMED,
            json!({"review_tier": "standard"}),
            "not a declared decision-only item (review_tier standard",
        ),
    ] {
        let decisions = Decisions::new(cell);
        let item = item(extra);
        let ops = planned(&py, &decisions, &item);
        let replies = py.json(&json!([applied(ops.len())])).unwrap();
        let store = Store::new(&py, &decisions, &item, &replies);
        let reply = store.send(&py, &ops, "router");
        assert_eq!(store.calls().len(), 1, "{reply}");
        assert_eq!(store.last_ops(), ops, "{cell}");
        let warning = reply["warnings"][0].as_str().unwrap();
        assert!(
            warning.starts_with("demo:A stays in review: ") && warning.contains(expect),
            "{warning}"
        );
    }
}
