//! Exercise the deployment bindings against the existing, frozen Keeper store.
use super::super::keeper_postgres;
use super::*;
use crate::keeper_policy::refresh_preview::daemon::test_support::{
    interpreter_for, interpreter_with,
};

/// Field selection drops `state` from rows, so effective counts must come from the store.
#[test]
fn selected_snapshot_fields_keep_effective_counts() {
    const DSN: &str = "PG_DSN";
    const CHILD_DB: &str = "PG_DEPLOYMENT_SNAPSHOT_DB";
    let Some(py) = interpreter_with(
        module_path!(),
        "selected_snapshot_fields_keep_effective_counts",
        |child| {
            child.env_remove(CHILD_DB);
            let postgres = keeper_postgres::command();
            if let Some(postgres) = &postgres {
                child.env(CHILD_DB, "1");
                for (key, value) in postgres.get_envs() {
                    match value {
                        Some(value) => child.env(key, value),
                        None => child.env_remove(key),
                    };
                }
            }
            postgres
        },
    ) else {
        return;
    };
    if std::env::var_os(CHILD_DB).is_none() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let schema = format!("keeper_fields_{}", std::process::id());
    let yes = py.module("builtins").unwrap().attr("True").unwrap();
    let conn = py
        .module("plangraph.keeper.db")
        .unwrap()
        .attr("open_db")
        .unwrap()
        .call(
            &[&py.text(&dir.path().to_string_lossy()).unwrap()],
            &[("create", &yes), ("schema", &py.text(&schema).unwrap())],
        )
        .unwrap();
    let mut db = postgres::Client::connect(&std::env::var(DSN).unwrap(), postgres::NoTls).unwrap();
    db.batch_execute(&format!("SET search_path TO {schema}"))
        .unwrap();
    db.batch_execute(crate::keeper_deployment_schema::INSTALL)
        .unwrap();
    db.batch_execute(
        "INSERT INTO items(key,project,id,title,state) VALUES
           ('demo:SHIPPED','demo','SHIPPED','Shipped','done'),
           ('demo:MERGED','demo','MERGED','Merged','done'),
           ('demo:OPEN','demo','OPEN','Open','open');
         INSERT INTO keeper_deployment(key,epoch,close_seq,disposition)
           VALUES ('demo:SHIPPED',0,0,'deployed')",
    )
    .unwrap();
    py.bind_deployment().unwrap();
    let store = py
        .module("plangraph.keeper.store")
        .unwrap()
        .attr("Store")
        .unwrap()
        .call(&[&conn], &[])
        .unwrap();
    let snapshot: Value = store
        .attr("_snapshot")
        .unwrap()
        .call(
            &[&py.int(0).unwrap()],
            &[
                ("fields", &py.text("title").unwrap()),
                ("closed", &py.text("1").unwrap()),
            ],
        )
        .and_then(|reply| reply.decode_json())
        .unwrap();
    conn.method("close", &[]).unwrap();
    db.batch_execute(&format!("DROP SCHEMA {schema} CASCADE"))
        .unwrap();
    assert_eq!(
        snapshot["items"],
        json!([
            {"key":"demo:MERGED","title":"Merged"},
            {"key":"demo:SHIPPED","title":"Shipped"}
        ])
    );
    assert_eq!(
        snapshot["effective_counts"],
        json!({"states":{"deployed":1,"done":1},"done":1,"deployed":1,"completed":2})
    );
}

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
    let preview = close_with(&no);
    assert_eq!(preview["deployment"]["disposition"], "unknown");
    assert_eq!(preview["pinned_main"], tip);
    land.method("assert_not_called", &[]).unwrap();
    let applied = close_with(&yes);
    assert_eq!(applied["state"], "done");
    assert_eq!(applied["deployment"]["disposition"], "unknown");
    land.method("assert_called_once", &[]).unwrap();
}
