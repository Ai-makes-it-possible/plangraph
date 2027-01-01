//! Exercise the existing, frozen automatic close primitive through the named-only adapter.
use super::*;
use crate::keeper_policy::refresh_preview::{
    daemon::test_support::interpreter_for,
    release::closing::{
        tests::{index, receipt},
        FIXTURE,
    },
};

/// A verified merge with no live proof closes only when the named adapter is active.
#[test]
fn named_adapter_replaces_preview_deployment_guards() {
    let Some(py) = interpreter_for(
        module_path!(),
        "named_adapter_replaces_preview_deployment_guards",
    ) else {
        return;
    };
    let none = py.module("builtins").unwrap().attr("None").unwrap();
    let yes = py.module("builtins").unwrap().attr("True").unwrap();
    let no = py.module("builtins").unwrap().attr("False").unwrap();
    let store = py
        .module("types")
        .unwrap()
        .method("SimpleNamespace", &[])
        .unwrap();
    let item = py
        .json(&json!({"key":"demo:ITEM","project":"demo","state":"open",
        "review_tier":"none","epoch":1}))
        .unwrap();
    let tip = "1234567890abcdef1234567890abcdef12345678";
    let warm = py.json(&json!({"demo":{"target":tip}})).unwrap();
    store.set("_warmed", &warm).unwrap();
    store.set("_deploy_warm", &py.dict().unwrap()).unwrap();
    let mock = py.module("unittest.mock").unwrap().attr("Mock").unwrap();
    let conn = mock.call(&[], &[]).unwrap();
    let rows = conn
        .attr("execute")
        .unwrap()
        .attr("return_value")
        .unwrap()
        .attr("fetchone")
        .unwrap();
    rows.set("return_value", &py.json(&json!(["true"])).unwrap())
        .unwrap();
    store.set("conn", &conn).unwrap();
    let probes = [
        ("_merge_project", py.text("demo").unwrap()),
        (
            "_merge_repository",
            py.arguments(&[&py.text("demo").unwrap(), &none]).unwrap(),
        ),
        ("_card_requires_non_anthropic_seats", no.owned()),
        ("_assert_unlocked", none.owned()),
        ("_live_status", py.text("live_evidence_missing").unwrap()),
        ("_frozen_release_coverage", py.dict().unwrap()),
        (
            "_deploy_pending",
            py.json(&json!(["unit.service"])).unwrap(),
        ),
        (
            "_auto_deploy_scan",
            py.json(&json!([[tip, [], {}], []])).unwrap(),
        ),
        ("_deploy_scan_current", yes.owned()),
        (
            "_merged_auto_proofs",
            py.json(&json!([{"head":tip,"merge_sha":tip,"merged_at":null}]))
                .unwrap(),
        ),
        ("_landing_evidence", py.json(&json!({"flags":{}})).unwrap()),
        ("_get_or_refuse", item.owned()),
    ];
    for (field, value) in probes {
        store.set(field, &py.select_page(&value).unwrap()).unwrap();
    }
    store
        .set(
            "_landing_floor",
            &mock.call(&[], &[("return_value", &none)]).unwrap(),
        )
        .unwrap();
    let store_class = py
        .module("plangraph.keeper.store")
        .unwrap()
        .attr("Store")
        .unwrap();
    for field in ["_flags_of", "AUTO_STATES"] {
        store.set(field, &store_class.attr(field).unwrap()).unwrap();
    }
    let write = py
        .module("contextlib")
        .unwrap()
        .method("nullcontext", &[])
        .unwrap();
    store
        .set("_write", &py.select_page(&write).unwrap())
        .unwrap();
    let land = mock
        .call(
            &[],
            &[("return_value", &py.json(&json!({"state":"done"})).unwrap())],
        )
        .unwrap();
    store.set("_land_merged", &land).unwrap();
    let class = py
        .module("plangraph.keeper.store_waiver")
        .unwrap()
        .attr("WaiverMixin")
        .unwrap();
    store
        .set("_CLOSE_PINS", &class.attr("_CLOSE_PINS").unwrap())
        .unwrap();
    let original = class.attr("_auto_close_one").unwrap();
    let close = py.scoped_callable(&AUTO, &original).unwrap();
    let principal = py
        .module("types")
        .unwrap()
        .attr("SimpleNamespace")
        .unwrap()
        .call(&[], &[("name", &py.text("router").unwrap())])
        .unwrap();
    // The statement and arguments of the proof a close stores beside its item.
    let stored = |row: &Value| {
        py.arguments(&[
            &py.text(&row["install_proof"].to_string()).unwrap(),
            &py.text("demo:ITEM").unwrap(),
        ])
        .unwrap()
    };
    let proof_call = |row: &Value| {
        conn.attr("execute").unwrap().method(
            "assert_any_call",
            &[
                &py.text(crate::keeper_install_fault::PROOF).unwrap(),
                &stored(row),
            ],
        )
    };
    let close_with = |apply| {
        close
            .call(
                &[&store, &principal, &item, &no, apply, &py.int(0).unwrap()],
                &[],
            )
            .unwrap()
            .decode_json::<Value>()
            .unwrap()
    };
    assert!(close_with(&no)["deployment_pending"].is_object());
    land.method("assert_not_called", &[]).unwrap();
    store.set(POLICY, &py.text("demo:ITEM").unwrap()).unwrap();
    // The item's landing was installed and watched to its end: the close keeps that proof.
    FIXTURE.with(|rows| {
        *rows.borrow_mut() = Some(index(&[receipt(
            "run-a",
            "demo:ITEM",
            "installed",
            0,
            true,
        )]))
    });
    let preview = close_with(&no);
    assert_eq!(preview["install_proof"]["run"], "run-a");
    assert_eq!(preview["deployment"]["disposition"], "unknown");
    assert_eq!(preview["pinned_main"], tip);
    land.method("assert_not_called", &[]).unwrap();
    // A preview leaves the audit table unchanged.
    assert!(proof_call(&preview).is_err());
    let applied = close_with(&yes);
    assert_eq!(applied["state"], "done");
    assert_eq!(applied["deployment"]["disposition"], "unknown");
    assert_eq!(applied["install_proof"]["run"], "run-a");
    assert_eq!(applied["install_proof"]["state"], "installed");
    land.method("assert_called_once", &[]).unwrap();
    // The close stores its proof beside the item: the statement, then the proof text and key.
    proof_call(&applied).unwrap();
    // The proof is stored inside the landing write: a failing store aborts the close, and the
    // error reaches the caller instead of being raised after the transaction committed.
    let broken = py
        .module("builtins")
        .unwrap()
        .method("RuntimeError", &[&py.text("store is read only").unwrap()])
        .unwrap();
    let execute = conn.attr("execute").unwrap();
    execute.set("side_effect", &broken).unwrap();
    let failed = close.call(
        &[&store, &principal, &item, &no, &yes, &py.int(0).unwrap()],
        &[],
    );
    assert!(failed.is_err());
    execute
        .set(
            "side_effect",
            &py.module("builtins").unwrap().attr("None").unwrap(),
        )
        .unwrap();
    // An item no landing names closes without a proof.
    FIXTURE.with(|rows| *rows.borrow_mut() = Some(index(&[])));
    assert!(close_with(&yes).get("install_proof").is_none());
}
