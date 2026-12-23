//! Drive Keeper's own close guard over real lanes through the installed binding.
use super::{invoke, MethodCall, MethodDef, Object, Python, Raw};
use crate::keeper_policy::{
    lane_classification::tests::Repo, refresh_preview::daemon::test_support,
};
use serde_json::{json, Value};
use std::ptr;

static STAND_IN: MethodDef = MethodDef {
    name: c"stand_in_close".as_ptr(),
    call: MethodCall { keywords: stand_in },
    flags: 0x0001 | 0x0002, // METH_VARARGS | METH_KEYWORDS
    doc: ptr::null(),
};

/// A store whose close reports the lanes the shared observation leaves open.
unsafe extern "C" fn stand_in(git: Raw, args: Raw, _kwargs: Raw) -> Raw {
    invoke(git, args, |py, git, args| {
        let key = args.tuple_at(1)?;
        let lanes: Value = py
            .module("plangraph.keeper.context_sources")?
            .method("open_lanes", &[&git, &py.text("demo")?, &key])?
            .decode_json()?;
        let open = lanes.as_array().is_some_and(Vec::is_empty);
        py.json(&json!({"key": key.decode_json::<Value>()?, "would_close": open}))
            .map(Some)
    })
}

fn interpreter(name: &str) -> Option<Python> {
    test_support::interpreter_for(module_path!(), name)
}

/// The historical case: a spec lane already on main and an older draft of the same files.
fn leftover_lanes() -> Repo {
    let repo = Repo::new();
    repo.git(&["branch", "lane/item-spec"]);
    repo.lane("lane/item-d6960");
    repo.write("shared.txt", "draft\n");
    repo.commit("draft");
    repo.main();
    repo.write("shared.txt", "final\n");
    repo.commit("final\n\nPlan-Item: demo:ITEM");
    repo
}

/// A lane with work that main never received.
fn add_unmerged_lane(repo: &Repo) {
    repo.lane("lane/item-wip");
    repo.write("wip.txt", "not landed\n");
    repo.commit("wip");
    repo.main();
}

fn adapter<'py>(py: &'py Python, repo: &Repo) -> Object<'py> {
    py.module("plangraph.keeper.context_sources")
        .unwrap()
        .attr("_REFS")
        .unwrap()
        .method("clear", &[])
        .unwrap();
    py.module("plangraph.keeper.evidence_git")
        .unwrap()
        .method(
            "GitAdapter",
            &[&py.json(&json!({"demo": repo.path()})).unwrap()],
        )
        .unwrap()
}

/// Ask the store's guard, exactly as the close verbs do.
fn guard(py: &Python, repo: &Repo) -> std::result::Result<Value, String> {
    let ctx = py.dict().unwrap();
    ctx.method(
        "__setitem__",
        &[&py.text("git").unwrap(), &adapter(py, repo)],
    )
    .unwrap();
    let store = py
        .module("plangraph.keeper.store")
        .unwrap()
        .attr("Store")
        .unwrap()
        .call(
            &[&py.module("builtins").unwrap().attr("None").unwrap()],
            &[("ctx", &ctx)],
        )
        .unwrap();
    let item = py
        .json(&json!({"project": "demo", "key": "demo:ITEM", "description": "", "note": ""}))
        .unwrap();
    store
        .method("_merged_work_commits", &[&item])?
        .decode_json()
}

/// Real unmerged work refuses; finished lanes alone let the guard through.
#[test]
fn close_guard_refuses_unmerged_work_and_passes_finished_lanes() {
    let Some(py) = interpreter("close_guard_refuses_unmerged_work_and_passes_finished_lanes")
    else {
        return;
    };
    let repo = leftover_lanes();
    let before = guard(&py, &repo);
    assert!(before.is_err(), "{before:?}");
    py.bind_lane_classification().unwrap();
    py.bind_lane_classification().unwrap();
    assert_eq!(guard(&py, &repo).unwrap()[0]["subject"], "final");
    add_unmerged_lane(&repo);
    assert!(guard(&py, &repo).is_err());
}

/// The manual close reply names both lanes with their classes.
#[test]
fn close_reply_names_each_lane_with_its_class() {
    let Some(py) = interpreter("close_reply_names_each_lane_with_its_class") else {
        return;
    };
    let repo = leftover_lanes();
    let builtins = py.module("builtins").unwrap();
    // Only the store is a stand-in; the verb table and the observation are the real ones.
    let close = py.scoped_callable(&STAND_IN, &adapter(&py, &repo)).unwrap();
    let store = py
        .module("types")
        .unwrap()
        .attr("SimpleNamespace")
        .unwrap()
        .call(&[], &[("close_merged", &close)])
        .unwrap();
    py.bind_lane_classification().unwrap();
    let none = builtins.attr("None").unwrap();
    let reply: Value = py
        .module("plangraph.keeper.api_routes")
        .unwrap()
        .attr("ROUTER_VERBS")
        .unwrap()
        .method("__getitem__", &[&py.text("close_merged").unwrap()])
        .unwrap()
        .call(
            &[
                &store,
                &none,
                &py.json(&json!({"key": "demo:ITEM", "decision_id": "D-1"}))
                    .unwrap(),
                &none,
            ],
            &[],
        )
        .unwrap()
        .decode_json()
        .unwrap();
    assert_eq!(reply["would_close"], true, "{reply}");
    let classes: Vec<_> = reply["lanes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|lane| {
            (
                lane["ref"].as_str().unwrap(),
                lane["class"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        classes,
        [
            ("lane/item-d6960", "superseded"),
            ("lane/item-spec", "merged")
        ]
    );
}

/// A list cut at the limit never hides a further lane with work, and frozen reads need a proof.
#[test]
fn capped_lists_and_unproven_frozen_reads_stay_open() {
    let Some(py) = interpreter("capped_lists_and_unproven_frozen_reads_stay_open") else {
        return;
    };
    let repo = leftover_lanes();
    for number in 0..6 {
        repo.git(&["branch", &format!("lane/item-{number}"), "lane/item-d6960"]);
    }
    add_unmerged_lane(&repo);
    py.bind_lane_classification().unwrap();
    let sources = py.module("plangraph.keeper.context_sources").unwrap();
    let git = adapter(&py, &repo);
    let read = |frozen: bool| -> Value {
        let yes = py.module("builtins").unwrap();
        let yes = yes.attr(if frozen { "True" } else { "False" }).unwrap();
        sources
            .attr("open_lanes")
            .unwrap()
            .call(
                &[
                    &git,
                    &py.text("demo").unwrap(),
                    &py.text("demo:ITEM").unwrap(),
                ],
                &[("frozen", &yes)],
            )
            .unwrap()
            .decode_json()
            .unwrap()
    };
    assert_eq!(read(true), Value::Null);
    assert_eq!(read(false), json!(["lane/item-wip"]));
    assert_eq!(read(true), json!(["lane/item-wip"]));
}
