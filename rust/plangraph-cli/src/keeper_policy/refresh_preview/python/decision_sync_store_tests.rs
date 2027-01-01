//! One md-sync batch against Keeper's own Store: the item ends `done`, or stays in review.
use super::*;

/// A Store with a decision-only item, a task that needs a review, and one batch file.
pub(in crate::keeper_policy::refresh_preview::python) struct Keeper<'py> {
    py: &'py Python,
    pub(in crate::keeper_policy::refresh_preview::python) decisions: Decisions,
    root: tempfile::TempDir,
    pub(in crate::keeper_policy::refresh_preview::python) store: Object<'py>,
    pub(in crate::keeper_policy::refresh_preview::python) router: Object<'py>,
}

impl<'py> Keeper<'py> {
    pub(in crate::keeper_policy::refresh_preview::python) fn new(
        py: &'py Python,
        cell: &str,
    ) -> Self {
        let decisions = Decisions::new(cell);
        let root = tempfile::tempdir().unwrap();
        // Keeper's Store over its own tables, without PostgreSQL.
        let store = crate::keeper_policy::refresh_preview::python::lift::tests::world::sqlite(py);
        let conn = store.attr("conn").unwrap();
        let auth = py.module("plangraph.keeper.auth").unwrap();
        let none = py.module("builtins").unwrap().attr("None").unwrap();
        let token = auth
            .method(
                "add_principal",
                &[
                    &conn,
                    &py.text("router").unwrap(),
                    &py.text("router").unwrap(),
                    &py.json(&json!([])).unwrap(),
                    &none,
                ],
            )
            .unwrap();
        let router = auth.method("authenticate", &[&conn, &token]).unwrap();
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
        let paths = py
            .json(&json!({"decisions": decisions.clone_path()}))
            .unwrap();
        let git = py
            .module("plangraph.keeper.evidence_git")
            .unwrap()
            .method("GitAdapter", &[&paths])
            .unwrap();
        let context = py
            .module("types")
            .unwrap()
            .attr("SimpleNamespace")
            .unwrap()
            .call(&[], &[("decisions", &adapter), ("git", &git)])
            .unwrap();
        store.set("ctx", &context).unwrap();
        store
            .set("batch_roots", &py.json(&json!([root.path()])).unwrap())
            .unwrap();
        let define = |name: &str, deps: Value, fields: Value| {
            let mut item = json!({"project": "demo", "id": name, "title": name, "kind": "lane",
                "track": "T0", "owner": "tester", "estimate_h": 1, "depends_on": deps,
                "done_criteria": "applied", "evidence_kinds": ["decision"],
                "operator": false, "review_tier": "none", "note": ""});
            for (field, value) in fields.as_object().unwrap() {
                item[field] = value.clone();
            }
            item
        };
        let items = json!([
            define("A", json!([]), json!({})),
            define(
                "R",
                json!([]),
                json!({"review_tier": "standard", "evidence_kinds": ["any"]}),
            ),
            define(
                "S",
                json!([]),
                json!({"note": "no deploy needed: a setting"})
            ),
            define(
                "K",
                json!([]),
                json!({"evidence_kinds": ["decision", "commit"]})
            ),
            define(
                "B",
                json!(["demo:R"]),
                json!({"note": "no deploy needed: a setting"})
            ),
            define(
                "Q",
                json!([]),
                json!({"kind": "question", "choices": {"options": [{"id": "yes",
                    "label": "Yes"}, {"id": "no", "label": "No"}]}}),
            ),
            define(
                "GOAL",
                json!(["demo:A", "demo:R", "demo:S", "demo:K", "demo:B", "demo:Q"]),
                json!({"kind": "goal", "evidence_kinds": ["any"], "review_tier": "standard"}),
            ),
        ]);
        store
            .method("create_items", &[&router, &py.json(&items).unwrap()])
            .unwrap();
        Self {
            py,
            decisions,
            root,
            store,
            router,
        }
    }

    pub(in crate::keeper_policy::refresh_preview::python) fn item(&self, key: &str) -> Value {
        let mut item: Value = self
            .store
            .method("_item", &[&self.py.text(key).unwrap()])
            .unwrap()
            .decode_json()
            .unwrap();
        item["evidence"] = json!([]);
        item
    }

    /// Plan with md-sync and send its batch as `apply_batch` does.
    fn sync(&self, key: &str) -> Value {
        let py = self.py;
        let ops = planned(py, &self.decisions, &self.item(key));
        let batch = self.root.path().join("answers");
        fs::write(&batch, "answers").unwrap();
        let digest = py
            .module("hashlib")
            .unwrap()
            .method(
                "sha256",
                &[&py
                    .module("pathlib")
                    .unwrap()
                    .method("Path", &[&py.text(batch.to_str().unwrap()).unwrap()])
                    .unwrap()
                    .method("read_bytes", &[])
                    .unwrap()],
            )
            .unwrap()
            .method("hexdigest", &[])
            .unwrap();
        let reference = format!("{}@{}", batch.display(), py.decode(&digest).unwrap());
        let body = json!({"ops": ops, "batch": "md-sync", "batch_ref": reference});
        let need = py.module("operator").unwrap().attr("getitem").unwrap();
        py.module("plangraph.keeper.api_routes")
            .unwrap()
            .attr("ROUTER_VERBS")
            .unwrap()
            .method("__getitem__", &[&py.text("apply_ops").unwrap()])
            .unwrap()
            .call(
                &[&self.store, &self.router, &py.json(&body).unwrap(), &need],
                &[],
            )
            .unwrap()
            .decode_json()
            .unwrap()
    }
}

/// Without the binding the row only moves the item to review; with it the same pass closes it.
#[test]
fn a_closes_row_closes_the_stored_item_in_one_pass() {
    let Some(py) = interpreter_in(
        module_path!(),
        "a_closes_row_closes_the_stored_item_in_one_pass",
    ) else {
        return;
    };
    let before = Keeper::new(&py, NAMED);
    before.sync("demo:A");
    assert_eq!(before.item("demo:A")["state"], "in_review");
    py.bind_delivery_gate().unwrap();
    py.bind_decision_sync().unwrap();
    let keeper = Keeper::new(&py, NAMED);
    let reply = keeper.sync("demo:A");
    assert_eq!(keeper.item("demo:A")["state"], "done", "{reply}");
}

/// An item that needs seats, and a row that names no reason, stay in review with the reason.
#[test]
fn a_stored_item_that_lacks_a_proof_stays_in_review_with_the_reason() {
    let Some(py) = interpreter_in(
        module_path!(),
        "a_stored_item_that_lacks_a_proof_stays_in_review_with_the_reason",
    ) else {
        return;
    };
    py.bind_delivery_gate().unwrap();
    py.bind_decision_sync().unwrap();
    for (cell, key, expect) in [
        ("Closes: demo:A", "demo:A", "live_evidence_missing"),
        (
            "Closes: demo:R — done. no deploy needed: a host setting",
            "demo:R",
            "not a declared decision-only item (review_tier standard",
        ),
    ] {
        let keeper = Keeper::new(&py, cell);
        let reply = keeper.sync(key);
        assert_eq!(keeper.item(key)["state"], "in_review", "{reply}");
        let warnings = reply["warnings"].to_string();
        assert!(warnings.contains(expect), "{reply}");
    }
}

/// Every way the log or the item can fail to prove the close names its reason and adds nothing.
#[test]
fn an_unreadable_or_unfit_authority_refuses_with_its_reason() {
    let Some(py) = interpreter_in(
        module_path!(),
        "an_unreadable_or_unfit_authority_refuses_with_its_reason",
    ) else {
        return;
    };
    py.bind_decision_sync().unwrap();
    let row = format!("| D-7 | 2026-12-23 | {NAMED} | router |\n");
    let by_worker = row.replace("| router |", "| workerA |");
    let twice = format!("{row}{row}");
    let hold = json!({"op": "legacy_state", "key": "demo:A", "state": "in_review",
                      "note": "router D-7: Closes demo:A"});
    let refused = |decisions: &Decisions, item: &Value, adapter: Option<Value>| {
        let replies = py.json(&json!([applied(1)])).unwrap();
        let store = Store::new(&py, decisions, item, &replies);
        if let Some(fields) = adapter {
            let namespace = py.module("types").unwrap().attr("SimpleNamespace").unwrap();
            let build = |fields: &Value| {
                let out = namespace.call(&[], &[]).unwrap();
                for (name, value) in fields.as_object().unwrap() {
                    out.set(name, &py.json(value).unwrap()).unwrap();
                }
                out
            };
            let context = namespace
                .call(&[], &[("decisions", &build(&fields))])
                .unwrap();
            let read = py
                .module("unittest.mock")
                .unwrap()
                .attr("Mock")
                .unwrap()
                .call(&[], &[("return_value", &context)])
                .unwrap();
            store.store.set("_ctx", &read).unwrap();
        }
        let reply = store.send(&py, std::slice::from_ref(&hold), "router");
        assert_eq!(store.last_ops(), std::slice::from_ref(&hold), "{reply}");
        reply["warnings"][0].as_str().unwrap().to_owned()
    };
    let published = |file: &str, content: &str| {
        let decisions = Decisions::new(NAMED);
        decisions.publish(file, content, "main");
        decisions
    };
    let ready = item(json!({}));
    for (decisions, expect) in [
        (published(LOG, &by_worker), "is no router row"),
        (published(LOG, &twice), "missing or duplicated"),
        (published("router/docs/other.md", &row), "log is unreadable"),
    ] {
        let why = refused(&decisions, &ready, None);
        assert!(why.contains(expect), "{expect}: {why}");
    }
    let decisions = Decisions::new(NAMED);
    for (fields, expect) in [
        (
            json!({"_path": null, "_from_origin": true}),
            "decisions repository is not configured",
        ),
        (
            json!({"_path": "log", "_from_origin": false}),
            "decisions are not read from origin/main",
        ),
    ] {
        let why = refused(&decisions, &ready, Some(fields));
        assert!(why.contains(expect), "{why}");
    }
    let full = item(json!({"note": "n".repeat(1990)}));
    let why = refused(&decisions, &full, None);
    assert!(why.contains("no room for the reason"), "{why}");
}
