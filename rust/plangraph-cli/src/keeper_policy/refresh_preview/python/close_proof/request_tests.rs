use super::*;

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
