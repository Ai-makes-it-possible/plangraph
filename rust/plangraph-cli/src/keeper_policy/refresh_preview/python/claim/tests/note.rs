//! Read a router's no-deploy declaration through the installed show and close code.
use super::{git, Python};
use serde_json::{json, Value};
use std::fs;

/// Preserve the note across an in-review edit and a verified decision close.
pub(super) fn exercise(py: &Python) {
    let root = tempfile::tempdir().unwrap();
    let path = root.path();
    let repo = path.join("data");
    let origin = path.join("origin.git");
    fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-qb", "main"]);
    let log = repo.join("router/docs/decisions-log.md");
    fs::create_dir_all(log.parent().unwrap()).unwrap();
    fs::write(&log, "| D-7420 | CLOSE demo:STTC-STORE-COMPLETE |\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "record the decision"]);
    git(
        path,
        &[
            "clone",
            "-q",
            "--bare",
            repo.to_str().unwrap(),
            origin.to_str().unwrap(),
        ],
    );
    git(
        &repo,
        &["remote", "add", "origin", origin.to_str().unwrap()],
    );

    let fixture = py.module("keeper_util").unwrap();
    let world = fixture
        .method("World", &[&py.text(path.to_str().unwrap()).unwrap()])
        .unwrap();
    let store = world.attr("store").unwrap();
    let router = world.method("p", &[&py.text("router").unwrap()]).unwrap();
    let reader = world.method("p", &[&py.text("reader").unwrap()]).unwrap();
    let worker = world.method("p", &[&py.text("workerA").unwrap()]).unwrap();
    let name = "STTC-STORE-COMPLETE";
    let key = py.text("demo:STTC-STORE-COMPLETE").unwrap();
    let seed = fixture.attr("seed").unwrap();
    seed.call(
        &[&world, &py.json(&json!([[name, []]])).unwrap()],
        &[
            ("evidence_kinds", &py.json(&json!(["decision"])).unwrap()),
            ("review_tier", &py.text("none").unwrap()),
            ("note", &py.text("").unwrap()),
        ],
    )
    .unwrap();
    let claimed: Value = store
        .method("claim", &[&worker, &key])
        .unwrap()
        .decode_json()
        .unwrap();
    let epoch = py.json(&claimed["epoch"]).unwrap();
    let reference = py.json(&json!({"id":"D-7420"})).unwrap();
    store
        .method(
            "add_evidence_router",
            &[&router, &key, &py.text("decision").unwrap(), &reference],
        )
        .unwrap();
    let submitted: Value = store
        .method("submit", &[&worker, &key, &epoch])
        .unwrap()
        .decode_json()
        .unwrap();
    assert_eq!(submitted["state"], "in_review");

    let adapter = py
        .module("plangraph.keeper.evidence_git")
        .unwrap()
        .method(
            "GitAdapter",
            &[&py
                .json(&json!({"decisions":{"path":repo,"ref":"origin/main"}}))
                .unwrap()],
        )
        .unwrap();
    let ctx = py.dict().unwrap();
    ctx.method("__setitem__", &[&py.text("git").unwrap(), &adapter])
        .unwrap();
    store.set("ctx", &ctx).unwrap();
    let show = || {
        store
            .method("show", &[&reader, &key])
            .unwrap()
            .decode_json::<Value>()
            .unwrap()
    };
    assert_eq!(show()["note"], "");

    let decision = py.text("D-7420").unwrap();
    let close = py
        .module("functools")
        .unwrap()
        .attr("partial")
        .unwrap()
        .call(
            &[&store.attr("close_on_decision").unwrap(), &router, &key],
            &[("decision_ref", &decision)],
        )
        .unwrap();
    assert!(close
        .call_preserving_error(&[], || Ok(()))
        .unwrap()
        .is_none());
    assert!(py
        .exception_summary()
        .unwrap()
        .contains("live_evidence_missing"));
    assert_eq!(show()["state"], "in_review");

    let note = "no deploy needed: repository code, tests and a committed census table only";
    let fields = py.json(&json!({"note":note})).unwrap();
    store
        .method("edit_definition", &[&router, &key, &fields])
        .unwrap();
    let persisted: Value = store
        .method("_item", &[&key])
        .unwrap()
        .decode_json()
        .unwrap();
    assert_eq!(persisted["note"], note);
    assert_eq!(show()["note"], note);
    let result: Value = close.call(&[], &[]).unwrap().decode_json().unwrap();
    assert_eq!(result["state"], "done");
    assert_eq!(show()["note"], note);
    world.method("close", &[]).unwrap();
}
