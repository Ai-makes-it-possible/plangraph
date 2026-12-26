use super::fixture::Fixture;
use crate::keeper_policy::refresh_preview::daemon::test_support::{
    interpreter_for, start_daemon_without_serving,
};

#[test]
fn direct_review_write_refuses_missing_close_proof() {
    let Some(py) = interpreter_for(
        module_path!(),
        "direct_review_write_refuses_missing_close_proof",
    ) else {
        return;
    };
    start_daemon_without_serving(&py);
    let fixture = Fixture::unbound(&py);
    fixture.sql(
        "UPDATE items SET state='in_review', note='no deploy needed: fixture' WHERE key='demo:LAMPS'",
    );
    let store = &fixture.store;
    let key = py.text("demo:LAMPS").unwrap();
    let item = store.method("_item", &[&key]).unwrap();
    let write = store.method("_write", &[]).unwrap();
    let refusal = py
        .with(&write, |_| {
            let closed = store.attr("_pass")?.call_preserving_error(
                &[
                    &fixture.principal("router"),
                    &key,
                    &py.text("accepted")?,
                    &item,
                    &py.int(1)?,
                    &py.int(1)?,
                ],
                || Ok(()),
            )?;
            assert!(
                closed.is_none(),
                "the Keeper wrote done without close proof"
            );
            py.exception_summary()
        })
        .unwrap();
    assert!(refusal.contains("proof_missing:"), "{refusal}");
    assert_eq!(fixture.show("demo:LAMPS")["state"], "in_review");
}

#[cfg(target_os = "linux")]
use crate::keeper_policy::refresh_preview::close_proof::Prepared;
use crate::keeper_policy::refresh_preview::python;
#[cfg(target_os = "linux")]
use pg_worker_core::run::chain_record::{ChainRecord, Install, LandingQueue, Outcome};

#[cfg(target_os = "linux")]
pub(crate) fn fixture_watch_write(
    test: (&str, &str),
    plan: crate::close_proof::Acceptance,
    facts: crate::close_proof::Proofs,
    state: &std::path::Path,
    landing: ChainRecord<LandingQueue>,
    install: ChainRecord<Install>,
) {
    let Some(py) = interpreter_for(test.0, test.1) else {
        return;
    };
    start_daemon_without_serving(&py);
    let fixture = Fixture::unbound(&py);
    fixture.sql("UPDATE items SET state='in_review', done_criteria='Live: Release reports ready. Merged.', note='no deploy needed: fixture' WHERE key='demo:LAMPS'");
    let store = &fixture.store;
    let key = py.text("demo:LAMPS").unwrap();
    let row = store.method("_item", &[&key]).unwrap();
    let writer = landing.common.writer_run_id.clone();
    let merge = landing.step.0.merge_commit.clone().unwrap();
    let prepared = Prepared::fixture(
        row.decode_json().unwrap(),
        plan,
        facts,
        state.into(),
        landing,
        install,
    );
    python::close_proof::fixture_prepared("demo:LAMPS", prepared);
    let write = store.method("_write", &[]).unwrap();
    py.with(&write, |_| {
        let result = store.method(
            "_pass",
            &[
                &fixture.principal("router"),
                &key,
                &py.text("accepted")?,
                &row,
                &py.int(1)?,
                &py.int(1)?,
            ],
        )?;
        assert_eq!(result.decode_json::<serde_json::Value>()?["state"], "done");
        Ok(())
    })
    .unwrap();
    assert_eq!(fixture.show("demo:LAMPS")["state"], "done");
    python::close_proof::fixture_publish().unwrap();
    let outcome = ChainRecord::<Outcome>::read(state, &writer).unwrap();
    assert_eq!(outcome.step.entries[0].state, "done");
    assert_eq!(
        outcome.step.entries[0].proofs[0].point,
        "Release reports ready"
    );
    assert_eq!(
        outcome.step.entries[0].proofs[1].reference,
        format!("landing-queue.json {merge}")
    );
    let write = store.method("_write", &[]).unwrap();
    py.with(&write, |_| {
        let current = store.method("_item", &[&key])?;
        let reply = store.attr("_pass")?.call_preserving_error(
            &[
                &fixture.principal("router"),
                &key,
                &py.text("accepted")?,
                &current,
                &py.int(2)?,
                &py.int(1)?,
            ],
            || Ok(()),
        )?;
        assert!(reply.is_none());
        py.clear_exception();
        Ok(())
    })
    .unwrap();
    python::close_proof::fixture_publish().unwrap();
    assert_eq!(
        ChainRecord::<Outcome>::read(state, &writer).unwrap(),
        outcome
    );
}

#[test]
fn each_of_the_four_paths_asks_the_gate() {
    let Some(py) = interpreter_for(module_path!(), "each_of_the_four_paths_asks_the_gate") else {
        return;
    };
    start_daemon_without_serving(&py);
    let fixture = Fixture::unbound(&py);
    let store = &fixture.store;
    let decisions = py.module("plangraph.keeper.store_decision_close").unwrap();
    let key = py.text("demo:LAMPS").unwrap();
    let principal = fixture.principal("router");
    let now = py.int(1).unwrap();
    let none = py.module("builtins").unwrap().attr("None").unwrap();
    let mock = py.module("unittest.mock").unwrap().attr("Mock").unwrap();
    let stub =
        |object: &python::Object<'_>, name: &str, value: serde_json::Value| -> python::Result<()> {
            object.set(
                name,
                &mock.call(&[], &[("return_value", &py.json(&value)?)])?,
            )
        };
    fixture.sql("UPDATE items SET state='in_review', review_tier='none', evidence_kinds='[\"decision\"]', note='no deploy needed: fixture' WHERE key='demo:LAMPS'");
    stub(store, "_decision_evidence", serde_json::json!([[], false])).unwrap();
    stub(store, "_closes_token_sha", serde_json::Value::Null).unwrap();
    stub(store, "_read_batch", serde_json::json!("digest")).unwrap();
    for (name, result) in [
        ("_authorize", serde_json::Value::Null),
        ("_evidence", serde_json::Value::Null),
        ("_row", serde_json::json!(["commit", "row"])),
        ("_proof", serde_json::json!("digest")),
    ] {
        stub(&decisions, name, result).unwrap();
    }
    let refuse = |path: &str, result: Option<_>| {
        assert!(result.is_none(), "{path}");
        let reason = py.exception_summary().unwrap();
        assert!(reason.contains("proof_missing:"), "{path}: {reason}");
        assert_eq!(fixture.show("demo:LAMPS")["state"], "in_review");
    };
    refuse(
        "batch decision",
        store
            .attr("_close_on_decision")
            .unwrap()
            .call_preserving_error(
                &[&principal, &key, &py.text("fixture").unwrap(), &now],
                || Ok(()),
            )
            .unwrap(),
    );
    let row = store.method("_item", &[&key]).unwrap();
    let epoch = row
        .method("__getitem__", &[&py.text("epoch").unwrap()])
        .unwrap();
    refuse(
        "single decision",
        decisions
            .attr("close_decision")
            .unwrap()
            .call_preserving_error(
                &[
                    store,
                    &principal,
                    &key,
                    &py.text("D-1000").unwrap(),
                    &epoch,
                    &none,
                    &now,
                ],
                || Ok(()),
            )
            .unwrap(),
    );
    let role = py
        .module("plangraph.keeper.evidence_types")
        .unwrap()
        .attr("Result")
        .unwrap();
    let evidence = py
        .arguments(&[
            &py.text("decision").unwrap(),
            &py.dict().unwrap(),
            &role
                .call(
                    &[&py.json(&true).unwrap(), &py.text("verified").unwrap()],
                    &[],
                )
                .unwrap(),
        ])
        .unwrap();
    for label in ["D-1000", "auto-fixture"] {
        let guard = store.method("_write", &[]).unwrap();
        py.with(&guard, |_| {
            refuse(
                label,
                store.attr("_land_merged")?.call_preserving_error(
                    &[
                        &principal,
                        &row,
                        &py.text("head")?,
                        &py.json(&Vec::<String>::new())?,
                        &py.json(&Vec::<String>::new())?,
                        &py.text(label)?,
                        &py.json(&false)?,
                        &evidence,
                        &py.text("merged")?,
                        &now,
                    ],
                    || Ok(()),
                )?,
            );
            Ok(())
        })
        .unwrap();
    }
}

#[test]
fn a_failure_in_the_watch_raises_one_incident() {
    let Some(py) = interpreter_for(module_path!(), "a_failure_in_the_watch_raises_one_incident")
    else {
        return;
    };
    let fixture = Fixture::unbound(&py);
    let incident = "Acceptance check failed during the install watch for batch run-fixture.";
    for _ in 0..2 {
        let item = fixture.show("demo:LAMPS");
        if !python::close_proof::incident_present(&item["incidents"], incident) {
            fixture
                .call(
                    "incident",
                    "router",
                    &[serde_json::json!("demo:LAMPS"), serde_json::json!(incident)],
                )
                .unwrap();
        }
    }
    assert_eq!(
        fixture.text_of("SELECT CAST(count(*) AS TEXT) FROM events WHERE type='incident_appended'"),
        "1"
    );
    assert_eq!(fixture.show("demo:LAMPS")["state"], "open");
}

#[test]
/// A prepared owner decision is authorized when apply_ops calls the inner Store method.
#[cfg(target_os = "linux")]
fn close_proof_regression_batch_decision_write() {
    use crate::keeper_policy::refresh_preview::close_proof::Catalog;
    use serde_json::{json, Value};

    let Some(py) = interpreter_for(
        module_path!(),
        "close_proof_regression_batch_decision_write",
    ) else {
        return;
    };
    start_daemon_without_serving(&py);
    let fixture = Fixture::unbound(&py);
    fixture.sql("UPDATE items SET state='in_review', kind='question', review_tier='none', evidence_kinds='[\"decision\"]', note='no deploy needed: fixture' WHERE key='demo:LAMPS'");
    let store = &fixture.store;
    let key = py.text("demo:LAMPS").unwrap();
    let mock = py.module("unittest.mock").unwrap().attr("Mock").unwrap();
    for (name, value) in [
        ("_decision_evidence", json!([[], false])),
        ("_closes_token_sha", Value::Null),
        ("_read_batch", json!("digest")),
    ] {
        let stub = mock
            .call(&[], &[("return_value", &py.json(&value).unwrap())])
            .unwrap();
        store.set(name, &stub).unwrap();
    }
    let row = store
        .method("_item", &[&key])
        .unwrap()
        .decode_json()
        .unwrap();
    let catalog = Catalog::read(fixture.root.path().into(), None, false);
    let prepared = catalog.prepare(row, None, None, Default::default(), true);
    python::close_proof::fixture_prepared("demo:LAMPS", prepared);
    let result = store
        .attr("_run_op")
        .unwrap()
        .call_preserving_error(
            &[
                &fixture.principal("router"),
                &py.json(&json!({"op": "close_on_decision", "key": "demo:LAMPS"}))
                    .unwrap(),
                &py.text("fixture").unwrap(),
                &py.int(1).unwrap(),
            ],
            || Ok(()),
        )
        .unwrap();
    assert!(result.is_some(), "{:?}", py.exception_summary());
    assert_eq!(fixture.show("demo:LAMPS")["state"], "done");
}

#[test]
/// Exercise Keeper's own show dispatcher with its default and the explicit CLI format.
fn close_proof_regression_real_keeper_show_default() {
    use serde_json::{json, Value};
    let Some(py) = interpreter_for(
        module_path!(),
        "close_proof_regression_real_keeper_show_default",
    ) else {
        return;
    };
    let fixture = Fixture::unbound(&py);
    let class = py
        .module("plangraph.keeper.api")
        .unwrap()
        .attr("KeeperHandler")
        .unwrap();
    let handler = class.attr("__new__").unwrap().call(&[&class], &[]).unwrap();
    for (query, as_text) in [
        (json!({"key": ["demo:LAMPS"]}), true),
        (json!({"key": ["demo:LAMPS"], "fmt": ["json"]}), false),
    ] {
        let reply = handler
            .attr("_read")
            .unwrap()
            .call(
                &[
                    &py.text("show").unwrap(),
                    &py.text("").unwrap(),
                    &py.json(&query).unwrap(),
                    &fixture.principal("router"),
                ],
                &[("store", &fixture.store)],
            )
            .unwrap();
        assert_eq!(
            reply.tuple_at(1).unwrap().decode_json::<bool>().unwrap(),
            as_text
        );
        let item = reply.tuple_at(0).unwrap().decode_json::<Value>().unwrap();
        if as_text {
            assert!(item.as_str().unwrap().contains("demo:LAMPS"));
        } else {
            assert_eq!(item["key"], "demo:LAMPS");
        }
    }
}
