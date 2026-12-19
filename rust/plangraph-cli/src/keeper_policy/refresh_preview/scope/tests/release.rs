//! Exercise the release hooks through Keeper's existing automatic close transaction.
use super::{json, Object, Python};

pub(super) fn exercise_host_sync_close<'py>(py: &'py Python) {
    let mock = py.module("unittest.mock").unwrap().attr("Mock").unwrap();
    let without = |value: &Object<'py>| mock.call(&[], &[("return_value", value)]).unwrap();
    let builtins = py.module("builtins").unwrap();
    let none = builtins.attr("None").unwrap();
    let no = builtins.attr("False").unwrap();
    let yes = builtins.attr("True").unwrap();
    let conn = mock.call(&[], &[]).unwrap();
    let store = py
        .module("plangraph.keeper.store")
        .unwrap()
        .method("Store", &[&conn])
        .unwrap();
    store.set("_frozen_lanes", &yes).unwrap();
    store
        .set("_release_project", &py.text("demo").unwrap())
        .unwrap();
    let merge = "a".repeat(40);
    let revision = "b".repeat(40);
    let item = py.json(&json!({
        "key":"demo:LIVE", "project":"demo", "state":"open", "epoch":1, "review_tier":"none",
        "claimed_by":null, "done_criteria":"Live: verify the running service.", "note":"Deploy-Hosts: for the rollout"
    })).unwrap();
    store.set("_get_or_refuse", &without(&item)).unwrap();
    let pages = py.json(&json!([])).unwrap();
    let read_rows = without(&pages);
    store.set("_evidence", &read_rows).unwrap();
    let record = mock.call(&[], &[]).unwrap();
    store
        .set(
            "_record_evidence",
            &py.release_record(&store, &record).unwrap(),
        )
        .unwrap();
    store
        .set(
            "_live_status",
            &py.release_gate(&store, &without(&none)).unwrap(),
        )
        .unwrap();
    for (name, value) in [
        ("_assert_unlocked", none.owned()),
        ("_card_requires_non_anthropic_seats", no.owned()),
        ("_deploy_scan_current", yes.owned()),
        ("_merge_project", py.text("demo").unwrap()),
        ("_frozen_release_coverage", py.dict().unwrap()),
        ("_deploy_pending", pages.owned()),
        ("_deploy_pending_result", none.owned()),
        ("_landing_floor", py.int(1).unwrap()),
        ("_landing_evidence", py.json(&json!({"flags":[]})).unwrap()),
        (
            "_merged_auto_proofs",
            py.json(&json!([{
                "head":merge, "merge_sha":merge, "pr":17, "merged_at":"2026-01-01T00:00:00Z"
            }]))
            .unwrap(),
        ),
    ] {
        store.set(name, &without(&value)).unwrap();
    }
    let token = py
        .arguments(&[&py.text(&merge).unwrap(), &none, &py.dict().unwrap()])
        .unwrap();
    store
        .set(
            "_auto_deploy_scan",
            &without(&py.arguments(&[&token, &pages]).unwrap()),
        )
        .unwrap();
    let closed = without(&py.json(&json!({"state":"done"})).unwrap());
    store.set("_land_merged", &closed).unwrap();
    let append = mock.call(&[], &[]).unwrap();
    store.set("_append", &append).unwrap();
    let touched = mock.call(&[], &[]).unwrap();
    touched.set("rowcount", &py.int(1).unwrap()).unwrap();
    conn.set("execute", &without(&touched)).unwrap();
    let principal = py
        .module("plangraph.keeper.auth")
        .unwrap()
        .method(
            "Principal",
            &[
                &py.text("system").unwrap(),
                &py.text("system").unwrap(),
                &pages,
                &none,
            ],
        )
        .unwrap();
    let waiver = py.module("plangraph.keeper.store_waiver").unwrap();
    let before = waiver.attr("host_sync_deploy_ref").unwrap();
    let now = py.int(1_800_000_000).unwrap();
    let attempt = || {
        let result = store
            .method("_auto_close_one", &[&principal, &item, &no, &yes, &now])
            .unwrap();
        result.decode_json::<serde_json::Value>().unwrap()
    };
    let claims = |spy: &Object<'_>| {
        spy.attr("call_count")
            .unwrap()
            .decode_json::<usize>()
            .unwrap()
    };

    let receipts = |second: Vec<String>| {
        let request: crate::keeper_policy::Deployment = serde_json::from_value(json!({
            "named": ["for", "the", "rollout"],
            "coverage": {
                "one": [&revision, vec![merge.clone()], Vec::<String>::new()],
                "two": [&revision, second, Vec::<String>::new()],
            },
            "landings": [merge],
            "targets": []
        }))
        .unwrap();
        request.proof()
    };
    waiver
        .set(
            "host_sync_deploy_ref",
            &py.select_page(&py.json(&receipts(vec![])).unwrap())
                .unwrap(),
        )
        .unwrap();
    assert_eq!(
        attempt()["deployment_pending"]["missing"],
        json!(["host_sync_release_pending"])
    );
    assert_eq!(claims(&record), 0);
    assert_eq!(claims(&closed), 0);
    let unavailable = py
        .json(&json!({"one":[revision,[merge],[]], "two":null}))
        .unwrap();
    store
        .set("_frozen_release_coverage", &without(&unavailable))
        .unwrap();
    assert_eq!(
        attempt()["deployment_pending"]["missing"],
        json!(["host_sync_release_receipt_unavailable: two"])
    );
    assert_eq!(claims(&closed), 0);
    store
        .set("_frozen_release_coverage", &without(&py.dict().unwrap()))
        .unwrap();

    let receipt = receipts(vec![merge.clone()]).unwrap();
    waiver
        .set(
            "host_sync_deploy_ref",
            &py.select_page(&py.json(&receipt).unwrap()).unwrap(),
        )
        .unwrap();
    assert_eq!(attempt()["state"], "done");
    assert_eq!(claims(&record), 1);
    let record_args = record.attr("call_args").unwrap().tuple_at(0).unwrap();
    assert_eq!(
        record_args
            .tuple_at(3)
            .unwrap()
            .decode_json::<serde_json::Value>()
            .unwrap(),
        receipt
    );
    assert!(record_args
        .tuple_at(5)
        .unwrap()
        .attr("ok")
        .unwrap()
        .truth()
        .unwrap());
    let append_args = append.attr("call_args").unwrap().tuple_at(0).unwrap();
    assert!(append_args
        .tuple_at(3)
        .unwrap()
        .decode_json::<serde_json::Value>()
        .unwrap()["note"]
        .as_str()
        .unwrap()
        .contains("live-probe: pending"));
    assert!(item.decode_json::<serde_json::Value>().unwrap()["claimed_by"].is_null());

    let prior = py
        .json(&json!([{"epoch":1,"kind":"deploy","verified":true,"ref":receipt}]))
        .unwrap();
    read_rows.set("return_value", &prior).unwrap();
    // A fresh read never carries the transaction-local floor added to the prior row.
    item.method("pop", &[&py.text("_live_floor").unwrap()])
        .unwrap();
    assert_eq!(attempt()["state"], "done");
    assert_eq!(claims(&record), 1);
    waiver.set("host_sync_deploy_ref", &before).unwrap();
}
