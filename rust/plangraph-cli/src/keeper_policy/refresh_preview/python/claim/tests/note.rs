//! Read a router's no-deploy declaration through the installed show and close code.
use super::{git, Object, Python};
use serde_json::{json, Value};
use std::fs;

const NAME: &str = "STTC-STORE-COMPLETE";
const KEY: &str = "demo:STTC-STORE-COMPLETE";

/// Apply the decision tier to the lane and keep the goal's default evidence and tier.
fn definitions<'py>(py: &'py Python, fixture: &Object<'py>) -> Object<'py> {
    let defn = fixture.attr("defn").unwrap();
    let lane = defn
        .call(
            &[&py.text(NAME).unwrap()],
            &[
                ("evidence_kinds", &py.json(&json!(["decision"])).unwrap()),
                ("review_tier", &py.text("none").unwrap()),
                ("note", &py.text("").unwrap()),
            ],
        )
        .unwrap();
    let goal = defn
        .call(
            &[&py.text("GOAL").unwrap(), &py.json(&json!([NAME])).unwrap()],
            &[("kind", &py.text("goal").unwrap())],
        )
        .unwrap();
    py.arguments(&[&lane, &goal]).unwrap()
}

/// Check the definitions against Keeper's creation rules even without a test database.
pub(super) fn validate_definitions(py: &Python) {
    let builtins = py.module("builtins").unwrap();
    let store = py
        .module("plangraph.keeper.store")
        .unwrap()
        .method("Store", &[&builtins.attr("None").unwrap()])
        .unwrap();
    store
        .set("resolve_key", &builtins.attr("str").unwrap())
        .unwrap();
    let router = py
        .module("types")
        .unwrap()
        .attr("SimpleNamespace")
        .unwrap()
        .call(&[], &[("role", &py.text("router").unwrap())])
        .unwrap();
    let rows = definitions(py, &py.module("keeper_util").unwrap());
    let normalise = |index| {
        store
            .method(
                "_normalise_create",
                &[&rows.tuple_at(index).unwrap(), &router],
            )
            .unwrap()
            .decode_json::<Value>()
            .unwrap()
    };
    let lane = normalise(0);
    assert_eq!(lane["key"], KEY);
    assert_eq!(lane["review_tier"], "none");
    assert_eq!(lane["evidence_kinds"], json!(["decision"]));
    let goal = normalise(1);
    assert_eq!(goal["kind"], "goal");
    assert_eq!(goal["depends_on"], json!([KEY]));
    assert_eq!(goal["evidence_kinds"], json!(["any"]));
}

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
    let key = py.text(KEY).unwrap();
    store
        .method("create_items", &[&router, &definitions(py, &fixture)])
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
