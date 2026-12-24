//! Exercise the release hooks through Keeper's existing automatic close transaction.
mod floor;
mod page;

use super::{json, Object, Python};

fn exercise_release_refusals(py: &Python) -> crate::keeper_policy::refresh_preview::Result<()> {
    let mock = py.module("unittest.mock")?.attr("Mock")?;
    let none = py.module("builtins")?.attr("None")?;
    let yes = py.module("builtins")?.attr("True")?;
    let project = py.text("demo")?;
    let store = py.module("types")?.attr("SimpleNamespace")?.call(
        &[],
        &[("_frozen_lanes", &yes), ("_release_project", &project)],
    )?;
    let gate = py.release_gate(&store, &py.select_page(&none)?)?;
    let item = py.json(&json!({"key":"demo:LIVE", "project":"demo", "state":"open"}))?;
    let errors = py.module("plangraph.keeper.errors")?;
    for (method, message) in [
        ("_merge_project", "fixture repository refusal"),
        (
            "_frozen_release_coverage",
            "fixture release coverage refusal",
        ),
    ] {
        let refusal = errors.method(
            "Refused",
            &[&py.text("evidence_unverified")?, &py.text(message)?],
        )?;
        store.set(method, &mock.call(&[], &[("side_effect", &refusal)])?)?;
        assert!(
            gate.call_preserving_error(&[&item], || Ok(()))?.is_none(),
            "{method}"
        );
        assert_eq!(
            py.exception_summary()?,
            format!("evidence_unverified: {message}")
        );
        store.set("_merge_project", &py.select_page(&project)?)?;
    }
    Ok(())
}

pub(super) fn exercise_host_sync_close<'py>(py: &'py Python) {
    exercise_release_refusals(py).unwrap();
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
    // The pairs decide: an item that owes some and lacks none gets nothing from this gate.
    let shipped = py
        .json(&json!([["M", "deploy/systemd/pg-feeder.service"]]))
        .unwrap();
    let scan = |changes: &Object<'py>| without(&py.arguments(&[&token, changes]).unwrap());
    store.set("_auto_deploy_scan", &scan(&shipped)).unwrap();
    assert_eq!(attempt()["state"], "done");
    assert_eq!(claims(&closed), 1);
    // The close left its transaction-local floor on the fixture item.
    item.method("pop", &[&py.text("_live_floor").unwrap()])
        .unwrap();
    let still = py.json(&json!(["two:pg-feeder.service"])).unwrap();
    let asked = without(&still);
    store.set("_deploy_pending", &asked).unwrap();
    assert_eq!(
        attempt()["deployment_pending"]["missing"],
        json!([
            "two:pg-feeder.service",
            "host_sync_release_receipt_unavailable: two"
        ])
    );
    // The gate asks for pairs with the floor its live check was given.
    let calls = asked.attr("call_args_list").unwrap();
    let first = calls
        .method("__getitem__", &[&py.int(0).unwrap()])
        .unwrap()
        .attr("args")
        .unwrap()
        .tuple_at(0)
        .unwrap();
    let floor = first
        .method("__getitem__", &[&py.text("_live_floor").unwrap()])
        .unwrap();
    assert_eq!(floor.decode_json::<serde_json::Value>().unwrap(), json!(1));
    store.set("_deploy_pending", &without(&pages)).unwrap();
    // A retired unit owes no pair, so the gate keeps its job.
    let retired = py
        .json(&json!([["D", "deploy/systemd/pg-land-train-tick.service"]]))
        .unwrap();
    store.set("_auto_deploy_scan", &scan(&retired)).unwrap();
    assert_eq!(
        attempt()["deployment_pending"]["missing"],
        json!(["host_sync_release_receipt_unavailable: two"])
    );
    store.set("_auto_deploy_scan", &scan(&pages)).unwrap();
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
    page::exercise(py, &store, &principal).unwrap();
    floor::exercise(py, &principal).unwrap();
}

/// Drive the legacy HTTP write with a verified receipt already stored in the item's epoch.
pub(super) fn exercise_legacy_frozen_close(py: &Python) {
    let namespace = py.dict().unwrap();
    namespace
        .method(
            "__setitem__",
            &[
                &py.text("install_native").unwrap(),
                &py.daemon_ready(&py.dict().unwrap()).unwrap(),
            ],
        )
        .unwrap();
    py.module("builtins")
        .unwrap()
        .method(
            "exec",
            &[&py.text(LEGACY_FROZEN_CLOSE).unwrap(), &namespace],
        )
        .unwrap();
}

const LEGACY_FROZEN_CLOSE: &str = r#"
import os
import sqlite3
from contextlib import nullcontext
from types import SimpleNamespace
from unittest.mock import Mock, patch
from plangraph.keeper.api import KeeperHandler
from plangraph.keeper.api_routes import MergeRefresh
from plangraph.keeper.auth import Principal
from plangraph.keeper.evidence_types import Result
from plangraph.keeper.store import Store

with sqlite3.connect(":memory:") as conn:
    conn.row_factory = sqlite3.Row
    conn.execute("CREATE TABLE evidence (id INTEGER PRIMARY KEY, key, epoch, kind, ref, verified, detail, at)")
    store = Store(conn)
    store._append = Mock()
    now = 1_800_000_000
    key, merge, revision = "demo:LIVE", "a" * 40, "b" * 40
    item = dict(key=key, project="demo", state="open", epoch=1, review_tier="none",
                done_criteria="Live: verify the running service.", note="live-probe: pending")
    receipt = {"source": "host-sync", "id": f"host-sync:{revision}", "landings": [merge],
               "hosts": {"fixture-peer": revision}, "binaries": {}}
    principal = Principal("system", "system", [], None)
    proof = Result(True, "verified host-sync release receipts")
    store._record_evidence(principal, item, "deploy", receipt, now, proof)
    assert store._live_status(item, now - 1) is None
    store._run = lambda _principal, _action, _key, call, **_: call(now)
    store._write = nullcontext
    store._get_or_refuse = lambda _: dict(item)
    store._auto_merge_candidates = lambda *_: [dict(item)]
    store._close_pending_reasons = dict
    store._assert_unlocked = Mock()
    store._card_requires_non_anthropic_seats = lambda _: False
    store._scan_projects = lambda _: ["demo"]
    store._warm = lambda _: True
    store._auto_deploy_scan = lambda _: ((merge, (), {}), [])
    store._deploy_scan_current = lambda *_: True
    store._landing_floor = lambda *_args, **_kwargs: now - 1
    store._merged_auto_proofs = lambda _: [{"pr": 1, "merge_sha": merge, "head": merge}]
    store._landing_evidence = lambda *_: {"flags": {}}
    store._land_merged = Mock(return_value={"state": "done"})

    server = SimpleNamespace(store=store)
    refresh = server.merge_refresh = MergeRefresh(server)
    refresh.state = "ready"
    refresh.expires_at = float("inf")
    refresh._bundle = {"_warmed": {"demo": {"commits": {key: [{"sha": merge}]},
                                           "prs": {}, "branches": []}},
                       "_release_project": "demo", "_release_coverage": {
                           "fixture-peer": (revision, {merge}, set())}}
    handler = object.__new__(KeeperHandler)
    handler.server = server
    configured_registry = os.environ.get("PG_LANDING_HOSTS")
    os.environ["PG_LANDING_HOSTS"] = "fixture-registry"
    try:
        install_native(server)
    finally:
        if configured_registry is None:
            del os.environ["PG_LANDING_HOSTS"]
        else:
            os.environ["PG_LANDING_HOSTS"] = configured_registry
    with patch("plangraph.keeper.store_waiver.host_sync_deploy_ref", return_value=receipt):
        report = handler._write("close_merged_auto", {"apply": True}, principal)
        assert [row["key"] for row in report["closed"]] == [key], report
        rows = store._evidence(key)
        audits = [call.args for call in store._append.call_args_list if call.args[2] == "evidence_added"]
        assert (len(rows), len(audits)) == (1, 1), (len(rows), len(audits))
        assert rows[0]["ref"] == receipt and rows[0]["verified"]

        # The permanent hook shares the writer with the manual keyword-only evidence caller.
        store._record_evidence(principal, item, "deploy", {"source": "manual"}, now, proof,
                               merged_open=merge)
        assert len(store._evidence(key)) == 2
        assert store._append.call_args.args[3]["merged_open"] == merge
conn.close()
"#;
