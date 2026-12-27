use super::*;
use crate::keeper_policy::refresh_preview::daemon::test_support::{
    interpreter_for, start_daemon_without_serving,
};
use serde_json::json;

#[test]
/// The Store can return one merged proof per accepted head of an item.
fn close_proof_regression_reads_two_legacy_merges() {
    use crate::keeper_policy::refresh_preview::daemon::test_support::interpreter_for;
    use serde_json::json;

    let Some(py) = interpreter_for(
        module_path!(),
        "close_proof_regression_reads_two_legacy_merges",
    ) else {
        return;
    };
    let mock = py.module("unittest.mock").unwrap().attr("Mock").unwrap();
    let view = mock.call(&[], &[]).unwrap();
    for (name, response) in [
        ("_pin_close", json!({})),
        (
            "_merged_auto_proofs",
            json!([
                {"merge_sha": "a".repeat(40), "head": "c".repeat(40)},
                {"merge_sha": "b".repeat(40), "head": "d".repeat(40)},
            ]),
        ),
        ("now", json!(1)),
    ] {
        let method = mock
            .call(&[], &[("return_value", &py.json(&response).unwrap())])
            .unwrap();
        view.set(name, &method).unwrap();
    }
    let seats = py.json(&json!([{"verdict": "pass"}])).unwrap();
    let none = py.module("builtins").unwrap().attr("None").unwrap();
    let review = py.arguments(&[&seats, &none]).unwrap();
    view.set(
        "_auto_seats",
        &mock.call(&[], &[("return_value", &review)]).unwrap(),
    )
    .unwrap();
    let landing = legacy_landing(&py, &view, &py.dict().unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(landing.merges, ["a".repeat(40), "b".repeat(40)]);
    assert!(landing.reviewed);

    let repo = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    REQUEST.with_borrow_mut(|request| {
        request.catalog = Some(Rc::new(Catalog::read(state.path().into(), None, false)));
    });
    let item = py
        .json(&json!({"key": "fixture:CASE", "kind": "operator_task"}))
        .unwrap();
    let adapter = view
        .method("_adapter", &[&py.text("git").unwrap()])
        .unwrap();
    let path = py.text(repo.path().to_str().unwrap()).unwrap();
    adapter
        .set(
            "repo_path",
            &mock.call(&[], &[("return_value", &path)]).unwrap(),
        )
        .unwrap();
    prepare(&py, &view, &item, &item, true, None).unwrap();
    let calls = view
        .attr("_merged_auto_proofs")
        .unwrap()
        .attr("call_count")
        .unwrap();
    assert_eq!(calls.decode_json::<u64>().unwrap(), 2);
}

#[test]
/// A failed Store lookup differs from a known empty merged-work list.
fn close_proof_regression_legacy_lookup_failure_is_reported() {
    use crate::keeper_policy::refresh_preview::daemon::test_support::interpreter_for;
    let Some(py) = interpreter_for(
        module_path!(),
        "close_proof_regression_legacy_lookup_failure_is_reported",
    ) else {
        return;
    };
    let mock = py.module("unittest.mock").unwrap().attr("Mock").unwrap();
    let view = mock.call(&[], &[]).unwrap();
    let failure = py
        .module("plangraph.keeper.errors")
        .unwrap()
        .attr("Refused")
        .unwrap()
        .call(
            &[
                &py.text("evidence_unverified").unwrap(),
                &py.text("merged_pr_missing").unwrap(),
            ],
            &[],
        )
        .unwrap();
    view.set(
        "_merged_auto_proofs",
        &mock.call(&[], &[("side_effect", &failure)]).unwrap(),
    )
    .unwrap();
    let reason = legacy_landing(&py, &view, &py.dict().unwrap())
        .err()
        .expect("failed lookup");
    assert!(reason.contains("merged_pr_missing"), "{reason}");
}

#[test]
/// A failed key cannot stop later preparation, and split reconciles prepare their key.
fn close_proof_regression_request_prepares_later_and_split_keys() {
    use crate::keeper_policy::refresh_preview::daemon::test_support::interpreter_for;
    use serde_json::json;
    let Some(py) = interpreter_for(
        module_path!(),
        "close_proof_regression_request_prepares_later_and_split_keys",
    ) else {
        return;
    };
    let mock = py
        .module("unittest.mock")
        .unwrap()
        .attr("MagicMock")
        .unwrap();
    let handler = mock.call(&[], &[]).unwrap();
    let server = handler.attr("server").unwrap();
    let reader = server.method("read_store", &[]).unwrap();
    let view = reader.method("__enter__", &[]).unwrap();
    let late = py
        .json(&json!({"key": "fixture:LATER", "kind": "lane"}))
        .unwrap();
    let failure = py
        .module("builtins")
        .unwrap()
        .attr("RuntimeError")
        .unwrap()
        .call(&[], &[])
        .unwrap();
    let values = py.arguments(&[&failure, &late]).unwrap();
    view.attr("_item")
        .unwrap()
        .set("side_effect", &values)
        .unwrap();
    let keys = py.json(&json!(["fixture:FIRST", "fixture:LATER"])).unwrap();
    view.attr("resolve_key")
        .unwrap()
        .set("side_effect", &keys)
        .unwrap();
    view.attr("_adapter")
        .unwrap()
        .set("return_value", &py.json(&json!(false)).unwrap())
        .unwrap();
    let request = py.json(&json!({"ops": [
        {"op": "close_on_decision", "key": "fixture:FIRST"}, {"op": "close_on_decision", "key": "fixture:LATER"}
    ]})).unwrap();
    let verb = |verb| py.text(verb).unwrap();
    let batch = begin(&py, &handler, &verb("apply_ops"), &request);
    batch.unwrap();
    REQUEST.with_borrow(|r| {
        assert!(r.preparation_errors.contains_key("fixture:FIRST"));
        assert!(r.prepared.contains_key("fixture:LATER"));
    });
    super::reset();
    view.attr("_item")
        .unwrap()
        .set("side_effect", &py.arguments(&[&late]).unwrap())
        .unwrap();
    view.attr("resolve_key")
        .unwrap()
        .set("side_effect", &py.json(&json!(["fixture:LATER"])).unwrap())
        .unwrap();
    begin(
        &py,
        &handler,
        &verb("part_review_reconcile"),
        &py.json(&json!({"key":"fixture:LATER"})).unwrap(),
    )
    .unwrap();
    assert!(REQUEST.with_borrow(|r| r.prepared.contains_key("fixture:LATER")));
}
/// Exercise a frozen Store whose work rows include both delivery and spec-only landings.
fn delivery_proofs(py: &Python, delivered: bool, gate_first: bool) -> Result<Option<Value>> {
    if gate_first {
        py.bind_delivery_gate()?;
    }
    start_daemon_without_serving(py);
    if !gate_first {
        py.bind_delivery_gate()?;
    }
    let mock = py.module("unittest.mock")?.attr("Mock")?;
    let store = py
        .module("plangraph.keeper.store")?
        .method("Store", &[&mock.call(&[], &[])?])?;
    let direct = "a".repeat(40);
    let excluded = "b".repeat(40);
    let key = "demo:LIGHT";
    let rows = json!([{"sha": direct}, {"sha": excluded}]);
    let commits = py.json(&rows)?;
    let landing = py.json(&json!([null, direct, 1, null]))?;
    let other = py.json(&json!([51, excluded, 2, excluded]))?;
    let landings = py.arguments(&[&landing, &landing, &other])?;
    store.set(
        "_commit_landing",
        &mock.call(&[], &[("side_effect", &landings)])?,
    )?;
    store.set("_merged_work_commits", &py.select_page(&commits)?)?;
    store.set("_merge_project", &py.select_page(&py.text("demo")?)?)?;
    store.set("_frozen_lanes", &py.json(&true)?)?;
    let code = if delivered { vec![key] } else { vec![] };
    store.set(
        "_warmed",
        &py.json(&json!({"demo": {"_native_landing_classes": {
            direct: {"code": code, "reverted": []}, excluded: {"code": [], "reverted": []}
        }}}))?,
    )?;
    let item = py.json(&json!({"key": key, "project": "demo"}))?;
    let Some(proofs) = store
        .attr("_merged_auto_proofs")?
        .call_preserving_error(&[&item], || Ok(()))?
    else {
        assert_eq!(
            py.exception_summary()?,
            "evidence_unverified: spec_only_landing"
        );
        return Ok(None);
    };
    proofs.decode_json().map(Some)
}

/// A daemon that starts before delivery is bound still refuses spec-only landings.
#[test]
fn close_proof_delivery_cannot_be_hidden_by_daemon_binding() {
    let Some(py) = interpreter_for(
        module_path!(),
        "close_proof_delivery_cannot_be_hidden_by_daemon_binding",
    ) else {
        return;
    };
    assert_eq!(delivery_proofs(&py, false, false).unwrap(), None);
}

/// The missing-PR fallback never includes work excluded by the delivery gate.
#[test]
fn close_proof_direct_fallback_contains_only_delivered_rows() {
    let Some(py) = interpreter_for(
        module_path!(),
        "close_proof_direct_fallback_contains_only_delivered_rows",
    ) else {
        return;
    };
    assert_eq!(
        delivery_proofs(&py, true, true).unwrap(),
        Some(json!([
            {"pr": null, "head": "a".repeat(40), "decision_id": null, "merge_sha": "a".repeat(40), "merged_at": 1}
        ]))
    );
}
