//! Authority, roles and facts that change between the preparation of a close and its transaction.
use super::super::{invoke, MethodDef, Raw};
use super::*;
use crate::keeper_policy::refresh_preview::python::MethodCall;
use pg_worker_core::executable_test_support::write_executable;

static STEPS: MethodDef = MethodDef {
    name: c"stand_in_apply_ops".as_ptr(),
    call: MethodCall { keywords: steps },
    flags: 0x0001 | 0x0002, // METH_VARARGS | METH_KEYWORDS
    doc: std::ptr::null(),
};

/// A batch that changes a fact first and then runs every op through Keeper's own single step.
unsafe extern "C" fn steps(payload: Raw, args: Raw, _kwargs: Raw) -> Raw {
    invoke(payload, args, |py, data, args| {
        let change = data.tuple_at(1)?;
        if change.truth()? {
            change.call(&[], &[])?;
        }
        let (store, principal, ops) = (data.tuple_at(0)?, args.tuple_at(0)?, args.tuple_at(1)?);
        let run = py
            .module("plangraph.keeper.store_ops")?
            .attr("OpsMixin")?
            .attr("_run_op")?;
        let count: usize = ops.method("__len__", &[])?.decode_json()?;
        let none = py.module("builtins")?.attr("None")?;
        for index in 0..count {
            let op = ops.method("__getitem__", &[&py.int(index as _)?])?;
            let step = [&store, &principal, &op, &none, &py.int(1)?];
            if run.call_preserving_error(&step, || Ok(()))?.is_none() {
                return Ok(None);
            }
        }
        py.json(&applied(count)).map(Some)
    })
}

fn mock<'py>(py: &'py Python, keywords: &[(&str, &Object<'py>)]) -> Object<'py> {
    py.module("unittest.mock")
        .unwrap()
        .attr("Mock")
        .unwrap()
        .call(&[], keywords)
        .unwrap()
}

/// Give the stand-in the steps that Keeper's `_run_op` calls, and run batches through them.
fn run_steps<'py>(py: &'py Python, store: &Store<'py>, change: &Object<'py>) {
    for name in [
        "_edit_op",
        "_set_legacy_state",
        "_router_evidence",
        "_evidence_ref",
        "_close_on_decision",
    ] {
        store.store.set(name, &mock(py, &[])).unwrap();
    }
    let data = py.arguments(&[&store.store, change]).unwrap();
    let apply = py.scoped_callable(&STEPS, &data).unwrap();
    store.store.set("apply_ops", &apply).unwrap();
}

fn calls(store: &Store<'_>, step: &str) -> u32 {
    store
        .store
        .attr(step)
        .unwrap()
        .attr("call_count")
        .unwrap()
        .decode_json()
        .unwrap()
}

/// A local edit that `origin/main` does not hold gives no authority, and only a router may use it.
#[test]
fn an_unmerged_row_and_another_role_add_nothing() {
    let Some(py) = interpreter_in(
        module_path!(),
        "an_unmerged_row_and_another_role_add_nothing",
    ) else {
        return;
    };
    py.bind_decision_sync().unwrap();
    let unmerged = Decisions::new("Closes: demo:A");
    fs::write(
        unmerged.clone_path().join(LOG),
        format!("| D-7 | 2026-12-23 | {NAMED} | router |\n"),
    )
    .unwrap();
    // The other role meets a row that would close the item for a router.
    let eligible = Decisions::new(NAMED);
    let item = item(json!({}));
    for (decisions, role) in [(&unmerged, "router"), (&eligible, "oversight")] {
        let ops = planned(&py, decisions, &item);
        let replies = py.json(&json!([applied(ops.len())])).unwrap();
        let store = Store::new(&py, decisions, &item, &replies);
        store.send(&py, &ops, role);
        assert_eq!(store.last_ops(), ops, "{role}");
    }
}

/// A close that Keeper refuses in the dry run leaves md-sync's own batch as it was.
#[test]
fn a_refused_close_falls_back_to_the_planned_batch() {
    let Some(py) = interpreter_in(
        module_path!(),
        "a_refused_close_falls_back_to_the_planned_batch",
    ) else {
        return;
    };
    py.bind_decision_sync().unwrap();
    let decisions = Decisions::new(NAMED);
    let item = item(json!({}));
    let ops = planned(&py, &decisions, &item);
    let replies = py.module("builtins").unwrap().method("list", &[]).unwrap();
    let refusal = py
        .module("plangraph.keeper.errors")
        .unwrap()
        .method(
            "Refused",
            &[
                &py.text("evidence_unverified").unwrap(),
                &py.text("op 4 close_on_decision demo:A: evidence_unverified no decision")
                    .unwrap(),
            ],
        )
        .unwrap();
    replies.method("append", &[&refusal]).unwrap();
    replies
        .method("append", &[&py.json(&applied(ops.len())).unwrap()])
        .unwrap();
    let store = Store::new(&py, &decisions, &item, &replies);
    let reply = store.send(&py, &ops, "router");
    assert_eq!(store.last_ops(), ops);
    assert!(
        reply["warnings"][0]
            .as_str()
            .unwrap()
            .contains("evidence_unverified"),
        "{reply}"
    );
}

/// Unchanged facts close the item in the dry run and in the batch, and md-sync logs the close.
/// A note or a row that changed after the preparation drops the close and keeps the batch.
#[test]
fn a_fact_that_changed_before_the_transaction_drops_the_close() {
    let Some(py) = interpreter_in(
        module_path!(),
        "a_fact_that_changed_before_the_transaction_drops_the_close",
    ) else {
        return;
    };
    py.bind_decision_sync().unwrap();
    for changed in [None, Some("note"), Some("row")] {
        let decisions = Decisions::new(NAMED);
        let item = item(json!({}));
        let ops = planned(&py, &decisions, &item);
        let replies = py.json(&json!([])).unwrap();
        let store = Store::new(&py, &decisions, &item, &replies);
        let none = py.module("builtins").unwrap().attr("None").unwrap();
        let partial = py.module("functools").unwrap().attr("partial").unwrap();
        let change = match changed {
            None => none,
            Some("note") => {
                let mut edited = item.clone();
                edited["note"] = json!("written meanwhile");
                let read = mock(&py, &[("return_value", &py.json(&edited).unwrap())]);
                let set = py.module("builtins").unwrap().attr("setattr").unwrap();
                let name = py.text("_item").unwrap();
                partial
                    .call(&[&set, &store.store, &name, &read], &[])
                    .unwrap()
            }
            Some(_) => {
                let clone = decisions.clone_path();
                fs::write(
                    clone.join(LOG),
                    "| D-7 | 2026-12-23 | Closes: demo:A@abc1234 | router |\n",
                )
                .unwrap();
                git(&clone, &["commit", "-qam", "keyed"]);
                let push = py
                    .json(&json!([
                        "git",
                        "-C",
                        clone.to_str().unwrap(),
                        "push",
                        "-q",
                        "origin",
                        "HEAD:main"
                    ]))
                    .unwrap();
                let run = py.module("subprocess").unwrap().attr("run").unwrap();
                // Pushed by the change itself, so that the preparation still reads the old row.
                partial.call(&[&run, &push], &[]).unwrap()
            }
        };
        run_steps(&py, &store, &change);
        let reply = store.send(&py, &ops, "router");
        let warning = reply["warnings"][0].as_str().unwrap();
        if let Some(changed) = changed {
            assert_eq!(calls(&store, "_close_on_decision"), 0, "{reply}");
            assert!(
                warning.starts_with("demo:A stays in review: ")
                    && warning.contains(changed)
                    && warning.contains("changed while the close was prepared"),
                "{warning}"
            );
        } else {
            assert_eq!(calls(&store, "_close_on_decision"), 2, "{reply}");
            assert_eq!(
                warning,
                "demo:A closed on D-7: no deploy needed: a host setting (D-7)"
            );
        }
    }
}

/// A lost database connection stays that error, so the server answers that it is unavailable.
#[test]
fn a_lost_connection_reaches_the_caller_as_itself() {
    let Some(py) = interpreter_in(
        module_path!(),
        "a_lost_connection_reaches_the_caller_as_itself",
    ) else {
        return;
    };
    py.bind_decision_sync().unwrap();
    let decisions = Decisions::new(NAMED);
    let item = item(json!({}));
    let ops = planned(&py, &decisions, &item);
    let replies = py.json(&json!([])).unwrap();
    let store = Store::new(&py, &decisions, &item, &replies);
    let lost = py
        .module("plangraph.keeper.errors")
        .unwrap()
        .method("ConnectionLost", &[&py.text("statement").unwrap()])
        .unwrap();
    store
        .store
        .set("_item", &mock(&py, &[("side_effect", &lost)]))
        .unwrap();
    let principal = mock(&py, &[("role", &py.text("router").unwrap())]);
    let body = py
        .json(&json!({"ops": ops, "batch": "md-sync", "batch_ref": "answers@0"}))
        .unwrap();
    let need = py.module("operator").unwrap().attr("getitem").unwrap();
    let reply = py
        .module("plangraph.keeper.api_routes")
        .unwrap()
        .attr("ROUTER_VERBS")
        .unwrap()
        .method("__getitem__", &[&py.text("apply_ops").unwrap()])
        .unwrap()
        .call_preserving_error(&[&store.store, &principal, &body, &need], || Ok(()))
        .unwrap();
    assert!(reply.is_none());
    assert_eq!(py.exception_summary().unwrap(), "ConnectionLost: statement");
}

/// Two held items read one fetch of the decisions repository, so a slow remote costs one limit.
#[test]
fn one_fetch_serves_every_held_item_of_a_batch() {
    let Some(py) = interpreter_in(
        module_path!(),
        "one_fetch_serves_every_held_item_of_a_batch",
    ) else {
        return;
    };
    py.bind_decision_sync().unwrap();
    let decisions = Decisions::new(NAMED);
    let first = item(json!({}));
    let second = item(json!({"key": "demo:B", "id": "B"}));
    let rows = py
        .json(&json!({"demo:A": first, "demo:B": second}))
        .unwrap();
    let replies = py.json(&json!([applied(4), applied(4)])).unwrap();
    let store = Store::new(&py, &decisions, &first, &replies);
    let read = mock(&py, &[("side_effect", &rows.attr("get").unwrap())]);
    store.store.set("_item", &read).unwrap();
    let held = |key: &str| {
        json!({"op": "legacy_state", "key": key, "state": "in_review",
               "note": format!("router D-7: Closes {key}")})
    };
    // The remote's upload command runs once per fetch, so its log counts the fetches.
    let upload = decisions.root.path().join("upload-pack");
    write_executable(
        &upload,
        "#!/bin/sh\necho fetch >> \"$0.log\"\nexec git upload-pack \"$@\"\n",
    );
    git(
        &decisions.clone_path(),
        &[
            "config",
            "remote.origin.uploadpack",
            upload.to_str().unwrap(),
        ],
    );
    let reply = store.send(&py, &[held("demo:A"), held("demo:B")], "router");
    let fetches = fs::read_to_string(upload.with_extension("log")).unwrap();
    assert_eq!(fetches.lines().count(), 1, "{reply}");
}
