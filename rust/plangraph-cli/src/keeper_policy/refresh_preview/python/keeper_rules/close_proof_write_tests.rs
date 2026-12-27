//! Exercise closing Store writes after the same preparation used by the request dispatcher.
use super::*;
use python::{Object, Python};
use serde_json::{json, Value};

/// Replace a fixture's external evidence input with a deterministic result.
fn stub(py: &Python, target: &Object<'_>, attribute: &str, result: &Value) {
    let mock = py.module("unittest.mock").unwrap().attr("Mock").unwrap();
    target
        .set(
            attribute,
            &mock
                .call(&[], &[("return_value", &py.json(result).unwrap())])
                .unwrap(),
        )
        .unwrap();
}

/// Give request preparation a committed fixture reader before invoking the Store writer.
fn prepare(fixture: &Fixture<'_>, verb: &str, body: &Value) {
    let py = fixture.py;
    let mock = py.module("unittest.mock").unwrap().attr("Mock").unwrap();
    let handler = mock.call(&[], &[]).unwrap();
    let reader = py
        .module("contextlib")
        .unwrap()
        .method("nullcontext", &[&fixture.store])
        .unwrap();
    let read = mock.call(&[], &[("return_value", &reader)]).unwrap();
    handler
        .attr("server")
        .unwrap()
        .set("read_store", &read)
        .unwrap();
    python::close_proof::begin(
        py,
        &handler,
        &py.text(verb).unwrap(),
        &py.json(body).unwrap(),
    )
    .unwrap();
}

/// Install an optional Git adapter, leaving the Store's decisions adapter intact.
fn git_adapter(fixture: &Fixture<'_>, repo: Option<&std::path::Path>) {
    let py = fixture.py;
    let ctx = fixture.store.attr("ctx").unwrap();
    let git = py
        .module("plangraph.keeper.evidence_git")
        .unwrap()
        .attr("GitAdapter")
        .unwrap()
        .call(
            &[&py
                .json(&repo.map_or_else(
                    || json!({}),
                    |path| json!({"demo": {"path": path, "ref": "refs/remotes/origin/main"}}),
                ))
                .unwrap()],
            &[],
        )
        .unwrap();
    ctx.set("git", &git).unwrap();
}

/// Real owner answers close when repository registration or the older landing is unavailable.
#[test]
fn close_proof_regression_owner_answer_with_no_landing() {
    let Some(py) = interpreter_for(
        module_path!(),
        "close_proof_regression_owner_answer_with_no_landing",
    ) else {
        return;
    };
    start_daemon_without_serving(&py);
    let repo = pg_worker_core::git_test_support::main_checkout();
    for case in ["no git adapter", "unregistered repository", "failed lookup"] {
        python::close_proof::reset();
        let fixture = Fixture::unbound(&py);
        std::fs::write(
            fixture.root.path().join("DECISIONS.md"),
            "| D-1 | demo | Owner picks red. Closes: demo:LAMPS | operator | recorded |\n",
        )
        .unwrap();
        fixture.sql("UPDATE items SET kind='decision', review_tier='none', evidence_kinds='[\"decision\"]', note='no deploy needed: fixture' WHERE key='demo:LAMPS'");
        if case != "no git adapter" {
            git_adapter(&fixture, (case == "failed lookup").then_some(repo.path()));
        }
        if case == "failed lookup" {
            let row = fixture
                .store
                .method("_item", &[&py.text("demo:LAMPS").unwrap()])
                .unwrap();
            stub(
                &py,
                &fixture.store,
                "_pin_close",
                &row.decode_json().unwrap(),
            );
            let error = py
                .module("plangraph.keeper.errors")
                .unwrap()
                .attr("Refused")
                .unwrap()
                .call(
                    &[
                        &py.text("evidence_unverified").unwrap(),
                        &py.text("unmerged_work_or_lanes_unknown").unwrap(),
                    ],
                    &[],
                )
                .unwrap();
            let mock = py.module("unittest.mock").unwrap().attr("Mock").unwrap();
            fixture
                .store
                .set(
                    "_merged_auto_proofs",
                    &mock.call(&[], &[("side_effect", &error)]).unwrap(),
                )
                .unwrap();
        }
        prepare(&fixture, "answer", &json!({"key": "demo:LAMPS"}));
        let result = fixture.call(
            "answer",
            "router",
            &[json!("demo:LAMPS"), json!("Red"), json!("D-1")],
        );
        assert_eq!(
            result.unwrap_or_else(|reason| panic!("{case}: {reason}"))["state"],
            "done"
        );
    }
}

/// The automatic Store reader recognizes a real default-branch trailer without a forge PR.
#[test]
fn close_proof_regression_direct_commit_is_a_landing() {
    let Some(py) = interpreter_for(
        module_path!(),
        "close_proof_regression_direct_commit_is_a_landing",
    ) else {
        return;
    };
    start_daemon_without_serving(&py);
    let fixture = Fixture::unbound(&py);
    let repo = pg_worker_core::git_test_support::main_checkout();
    let git = |args: &[&str]| {
        let output = pg_worker_core::git_test_support::command(repo.path())
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    std::fs::write(repo.path().join("lamps.rs"), "const LAMPS: u32 = 2;\n").unwrap();
    git(&["add", "lamps.rs"]);
    git(&["commit", "-qm", "Direct", "-m", "Plan-Item: demo:LAMPS"]);
    let head = git(&["rev-parse", "HEAD"]);
    git(&[
        "commit",
        "--allow-empty",
        "-qm",
        "Record the item",
        "-m",
        "Plan-Item: demo:LAMPS",
    ]);
    git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
    git_adapter(&fixture, Some(repo.path()));
    let row = fixture
        .store
        .method("_item", &[&py.text("demo:LAMPS").unwrap()])
        .unwrap();
    let pinned = fixture.store.method("_pin_close", &[&row]).unwrap();
    let proofs = fixture
        .store
        .attr("_merged_auto_proofs")
        .unwrap()
        .call_preserving_error(&[&pinned], || Ok(()))
        .unwrap()
        .unwrap_or_else(|| panic!("{:?}", py.exception_summary()));
    let proofs: Value = proofs.decode_json().unwrap();
    assert_eq!(proofs.as_array().unwrap().len(), 1, "{proofs}");
    assert_eq!(proofs[0]["merge_sha"], head);
    assert_eq!(proofs[0]["head"], head);
    assert_eq!(proofs[0]["pr"], Value::Null);
}

/// Both outbox routes deliver a passing verdict through Store.verdict and the bound close gate.
#[test]
fn close_proof_regression_outbox_verdict_writes() {
    let Some(py) = interpreter_for(
        module_path!(),
        "close_proof_regression_outbox_verdict_writes",
    ) else {
        return;
    };
    start_daemon_without_serving(&py);
    let repo = pg_worker_core::git_test_support::main_checkout();
    std::fs::write(repo.path().join("findings.md"), "Fixture research result").unwrap();
    for args in [
        &["add", "findings.md"][..],
        &["commit", "-qm", "Research result"][..],
        &["update-ref", "refs/remotes/origin/main", "HEAD"][..],
    ] {
        assert!(pg_worker_core::git_test_support::command(repo.path())
            .args(args)
            .status()
            .unwrap()
            .success());
    }
    for verb in ["write_receipt", "replay"] {
        python::close_proof::reset();
        let fixture = Fixture::unbound(&py);
        fixture.sql("UPDATE items SET kind='research', state='in_review', review_tier='standard', done_criteria='Read \x60findings.md\x60.', note='no deploy needed: fixture' WHERE key='demo:LAMPS'");
        fixture.sql("INSERT INTO principals(name,role,projects,active) VALUES('fixture-seat','reviewer','[\"demo\"]',1)");
        git_adapter(&fixture, Some(repo.path()));
        let row: Value = fixture
            .store
            .method("_item", &[&py.text("demo:LAMPS").unwrap()])
            .unwrap()
            .decode_json()
            .unwrap();
        for (method, output) in [
            ("_pin_close", row),
            ("_merged_auto_proofs", json!([])),
            ("_seat_delivery", Value::Null),
            ("_reviewer_family_ok", Value::Null),
            ("_check_coverage", Value::Null),
            ("_require_evidence", Value::Null),
            ("_landing_floor", Value::Null),
            ("_reverify_all", json!([])),
            ("_verified_evidence_ids", json!([])),
            ("_record_seat", Value::Null),
        ] {
            stub(&py, &fixture.store, method, &output);
        }
        let receipt = json!({
            "id": "a".repeat(32), "verb": "verdict",
            "body": {"key": "demo:LAMPS", "ok": true, "reason": "verified",
                "binding": {"head": "b".repeat(40), "seat_run": "fixture-seat-1", "key": "demo:LAMPS"}},
        });
        let body = if verb == "replay" {
            json!({"entries": [receipt.clone()]})
        } else {
            receipt.clone()
        };
        prepare(&fixture, verb, &body);
        let principal = py
            .module("plangraph.keeper.auth")
            .unwrap()
            .attr("Principal")
            .unwrap()
            .call(
                &[
                    &py.text("fixture-seat").unwrap(),
                    &py.text("reviewer").unwrap(),
                ],
                &[
                    ("family", &py.text("anthropic").unwrap()),
                    ("projects", &py.json(&json!(["demo"])).unwrap()),
                ],
            )
            .unwrap();
        let argument = if verb == "replay" {
            body["entries"].clone()
        } else {
            body
        };
        let reply = fixture
            .store
            .attr(verb)
            .unwrap()
            .call_preserving_error(&[&principal, &py.json(&argument).unwrap()], || Ok(()))
            .unwrap()
            .unwrap_or_else(|| panic!("{verb}: {:?}", py.exception_summary()));
        let reply: Value = reply.decode_json().unwrap();
        let verdict = if verb == "replay" {
            &reply["results"][0]
        } else {
            &reply
        };
        assert_eq!(verdict["reply"]["state"], "done", "{verb}: {reply}");
        assert_eq!(fixture.show("demo:LAMPS")["state"], "done");
    }
}

/// The real automatic close may add its pending probe note after pinning the item.
#[test]
fn close_proof_regression_shadow_automatic_close_with_receipts() {
    use crate::keeper_policy::refresh_preview::close_proof::Catalog;
    use crate::keeper_policy::refresh_preview::daemon::test_support::interpreter_with;
    let Some(py) = interpreter_with(
        module_path!(),
        "close_proof_regression_shadow_automatic_close_with_receipts",
        |child| {
            child.env("PG_CLOSE_PROOF", "shadow 2099-12-31");
        },
    ) else {
        return;
    };
    start_daemon_without_serving(&py);
    let fixture = Fixture::unbound(&py);
    fixture.sql("UPDATE items SET state='open', review_tier='none', done_criteria='Live: Lamps respond.' WHERE key='demo:LAMPS'");
    let row = fixture
        .store
        .method("_item", &[&py.text("demo:LAMPS").unwrap()])
        .unwrap();
    let repo = pg_worker_core::git_test_support::main_checkout();
    let catalog = Catalog::read(fixture.root.path().into(), None, false);
    let prepared = catalog.prepare(
        row.decode_json().unwrap(),
        Some(repo.path()),
        Ok(None),
        Default::default(),
        false,
    );
    python::close_proof::fixture_prepared("demo:LAMPS", prepared);
    let head = "a".repeat(40);
    for (method, result) in [
        ("_auto_deploy_scan", json!([[head], ["runtime.rs"]])),
        (
            "_merged_auto_proofs",
            json!([{"head": head, "merge_sha": head, "pr": 1, "merged_at": 1}]),
        ),
        ("_landing_floor", json!(1)),
        ("_frozen_release_coverage", json!({})),
        ("_deploy_pending", json!([])),
        ("_landing_evidence", json!({"flags": []})),
        ("_deploy_scan_current", json!(true)),
    ] {
        stub(&py, &fixture.store, method, &result);
    }
    let waiver = py.module("plangraph.keeper.store_waiver").unwrap();
    stub(
        &py,
        &waiver,
        "host_sync_deploy_ref",
        &json!({"source": "host-sync", "sha": head,
        "hosts": {"fixture": head}, "landings": [head]}),
    );
    let result = fixture
        .store
        .attr("_auto_close_one")
        .unwrap()
        .call_preserving_error(
            &[
                &fixture.principal("router"),
                &row,
                &py.json(&false).unwrap(),
                &py.json(&true).unwrap(),
                &py.int(2).unwrap(),
            ],
            || Ok(()),
        )
        .unwrap()
        .unwrap_or_else(|| panic!("{:?}", py.exception_summary()));
    assert_eq!(result.decode_json::<Value>().unwrap()["state"], "done");
    assert!(fixture
        .text_of("SELECT note FROM items WHERE key='demo:LAMPS'")
        .contains("live-probe: pending"));
    assert_eq!(
        python::close_proof::shadow_lines()[0]["state"],
        "would refuse"
    );
}
