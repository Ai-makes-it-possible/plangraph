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

/// A batch that runs every op through Keeper's own single step. The committing call changes a fact
/// first, and each close reads the decision as Keeper's close check does.
unsafe extern "C" fn steps(payload: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(payload, args, |py, data, args| {
        let (change, adapter) = (data.tuple_at(1)?, data.tuple_at(2)?);
        let (reads, committed) = (data.tuple_at(3)?, data.tuple_at(4)?);
        let (store, principal, ops) = (data.tuple_at(0)?, args.tuple_at(0)?, args.tuple_at(1)?);
        let dry = !kwargs.is_null() && {
            unsafe { (py.0.incref)(kwargs) };
            py.object(kwargs, "batch keywords")?
                .method("get", &[&py.text("dry_run")?])?
                .truth()?
        };
        if !dry {
            if change.truth()? {
                change.call(&[], &[])?;
            }
            committed.method("append", &[&ops])?;
        }
        let run = py
            .module("plangraph.keeper.store_ops")?
            .attr("OpsMixin")?
            .attr("_run_op")?;
        let count: usize = ops.method("__len__", &[])?.decode_json()?;
        let none = py.module("builtins")?.attr("None")?;
        for index in 0..count {
            let op = ops.method("__getitem__", &[&py.int(index as _)?])?;
            if op.decode_json::<Value>()?["op"] == "close_on_decision" {
                reads.method("append", &[&adapter.method("text", &[&py.text("D-7")?])?])?;
            }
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

/// What Keeper's steps saw: the decision each close read, and the ops of each committing call.
struct Seen<'py> {
    reads: Object<'py>,
    committed: Object<'py>,
}

/// Give the stand-in the steps that Keeper's `_run_op` calls, and run batches through them.
fn run_steps<'py>(py: &'py Python, store: &Store<'py>, change: &Object<'py>) -> Seen<'py> {
    for name in [
        "_edit_op",
        "_set_legacy_state",
        "_router_evidence",
        "_evidence_ref",
        "_close_on_decision",
    ] {
        store.store.set(name, &mock(py, &[])).unwrap();
    }
    let context = store.store.attr("_ctx").unwrap().call(&[], &[]).unwrap();
    let adapter = context.attr("decisions").unwrap();
    let list = || py.module("builtins").unwrap().method("list", &[]).unwrap();
    let seen = Seen {
        reads: list(),
        committed: list(),
    };
    let data = py
        .arguments(&[&store.store, change, &adapter, &seen.reads, &seen.committed])
        .unwrap();
    let apply = py.scoped_callable(&STEPS, &data).unwrap();
    store.store.set("apply_ops", &apply).unwrap();
    seen
}

/// Count the fetches of the decisions repository: the remote's upload command runs once for each.
fn count_fetches(decisions: &Decisions) -> std::path::PathBuf {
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
    upload.with_extension("log")
}

fn fetches(log: &std::path::Path) -> usize {
    fs::read_to_string(log).unwrap().lines().count()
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

/// A note that changed before the committing call drops the close and keeps the batch. A row that
/// is amended at that moment is not what Keeper's close reads: note and close come from one read.
#[test]
fn a_fact_that_changed_before_the_commit_never_closes_on_other_facts() {
    let Some(py) = interpreter_in(
        module_path!(),
        "a_fact_that_changed_before_the_commit_never_closes_on_other_facts",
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
                // The amendment waits on a branch; the change itself moves `origin/main` to it.
                let clone = decisions.clone_path();
                fs::write(
                    clone.join(LOG),
                    "| D-7 | 2026-12-23 | Closes: demo:A | router |\n",
                )
                .unwrap();
                git(&clone, &["commit", "-qam", "reason withdrawn"]);
                git(&clone, &["push", "-q", "origin", "HEAD:amended"]);
                let origin = decisions.root.path().join("origin.git");
                let update = py
                    .json(&json!([
                        "git",
                        "-C",
                        origin.to_str().unwrap(),
                        "update-ref",
                        "refs/heads/main",
                        "refs/heads/amended"
                    ]))
                    .unwrap();
                let run = py.module("subprocess").unwrap().attr("run").unwrap();
                let checked = py.module("builtins").unwrap().attr("True").unwrap();
                partial
                    .call(&[&run, &update], &[("check", &checked)])
                    .unwrap()
            }
        };
        let seen = run_steps(&py, &store, &change);
        let log = count_fetches(&decisions);
        let reply = store.send(&py, &ops, "router");
        assert_eq!(fetches(&log), 1, "{changed:?} {reply}");
        let reads: Vec<String> = seen.reads.decode_json().unwrap();
        let row_cell = NAMED.to_owned();
        assert!(
            !reads.is_empty() && reads.iter().all(|read| *read == row_cell),
            "{changed:?} {reads:?}"
        );
        let warning = reply["warnings"][0].as_str().unwrap();
        let committed: Vec<Vec<Value>> = seen.committed.decode_json().unwrap();
        if changed == Some("note") {
            assert_eq!(calls(&store, "_close_on_decision"), 1, "{reply}");
            assert_eq!(committed.len(), 2, "{committed:?}");
            assert_eq!(committed[1], ops, "the caller's own batch is applied");
            assert!(
                warning.starts_with("demo:A stays in review: ")
                    && warning.contains("the note changed while the close was prepared"),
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

/// A decisions repository that cannot be fetched keeps the item in review and applies the batch.
#[test]
fn an_unreachable_decisions_remote_keeps_the_planned_batch() {
    let Some(py) = interpreter_in(
        module_path!(),
        "an_unreachable_decisions_remote_keeps_the_planned_batch",
    ) else {
        return;
    };
    py.bind_decision_sync().unwrap();
    let decisions = Decisions::new(NAMED);
    let item = item(json!({}));
    let ops = planned(&py, &decisions, &item);
    let replies = py.json(&json!([applied(ops.len())])).unwrap();
    let store = Store::new(&py, &decisions, &item, &replies);
    fs::remove_dir_all(decisions.root.path().join("origin.git")).unwrap();
    let reply = store.send(&py, &ops, "router");
    assert_eq!(store.last_ops(), ops);
    assert_eq!(
        reply["warnings"][0],
        "demo:A stays in review: evidence_unverified: decisions origin/main fetch failed"
    );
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

/// Two held items, their evidence and their closes read one fetch of the decisions repository, so
/// a slow remote costs one time limit.
#[test]
fn one_fetch_serves_every_held_item_of_a_batch() {
    let Some(py) = interpreter_in(
        module_path!(),
        "one_fetch_serves_every_held_item_of_a_batch",
    ) else {
        return;
    };
    py.bind_decision_sync().unwrap();
    let decisions =
        Decisions::new("Closes: demo:A Closes: demo:B — done. no deploy needed: a host setting");
    let first = item(json!({}));
    let second = item(json!({"key": "demo:B", "id": "B"}));
    let rows = py
        .json(&json!({"demo:A": first, "demo:B": second}))
        .unwrap();
    let replies = py.json(&json!([])).unwrap();
    let store = Store::new(&py, &decisions, &first, &replies);
    let read = mock(&py, &[("side_effect", &rows.attr("get").unwrap())]);
    store.store.set("_item", &read).unwrap();
    let held = |key: &str| {
        json!({"op": "legacy_state", "key": key, "state": "in_review",
               "note": format!("router D-7: Closes {key}")})
    };
    let none = py.module("builtins").unwrap().attr("None").unwrap();
    let seen = run_steps(&py, &store, &none);
    let log = count_fetches(&decisions);
    let reply = store.send(&py, &[held("demo:A"), held("demo:B")], "router");
    assert_eq!(fetches(&log), 1, "{reply}");
    // Each of the two closes is read in the dry run and in the committing call.
    assert_eq!(
        seen.reads.decode_json::<Vec<String>>().unwrap().len(),
        4,
        "{reply}"
    );
    let warnings = reply["warnings"].as_array().unwrap();
    for (warning, key) in warnings.iter().zip(["demo:A", "demo:B"]) {
        let closed = format!("{key} closed on D-7: ");
        assert!(warning.as_str().unwrap().starts_with(&closed), "{reply}");
    }
    assert_eq!(warnings.len(), 2, "{reply}");
}
