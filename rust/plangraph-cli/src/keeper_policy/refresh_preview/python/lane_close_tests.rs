//! Drive Keeper's own close guard over real lanes through the installed binding.
use super::{annotate, invoke, judge, Lane, MethodCall, MethodDef, Object, Python, Raw};
use crate::keeper_policy::{
    lane_classification::{tests::Repo, Class},
    refresh_preview::daemon::test_support,
};
use serde_json::{json, Value};
use std::{collections::BTreeSet, ptr};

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

/// Ask the shared observation for the item's open lanes.
fn open_lanes<'py>(py: &'py Python, git: &Object<'py>, frozen: bool) -> Value {
    let builtins = py.module("builtins").unwrap();
    let frozen = builtins
        .attr(if frozen { "True" } else { "False" })
        .unwrap();
    py.module("plangraph.keeper.context_sources")
        .unwrap()
        .attr("open_lanes")
        .unwrap()
        .call(
            &[
                git,
                &py.text("demo").unwrap(),
                &py.text("demo:ITEM").unwrap(),
            ],
            &[("frozen", &frozen)],
        )
        .unwrap()
        .decode_json()
        .unwrap()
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
    let git = adapter(&py, &repo);
    let read = |frozen: bool| open_lanes(&py, &git, frozen);
    assert_eq!(read(true), Value::Null);
    assert_eq!(read(false), json!(["lane/item-wip"]));
    assert_eq!(read(true), json!(["lane/item-wip"]));
}

/// A close decision reads the current heads: a lane that moved after its proof stays open.
#[test]
fn a_frozen_close_sees_a_lane_that_moved_after_its_proof() {
    let Some(py) = interpreter("a_frozen_close_sees_a_lane_that_moved_after_its_proof") else {
        return;
    };
    let repo = leftover_lanes();
    py.bind_lane_classification().unwrap();
    let git = adapter(&py, &repo);
    assert_eq!(open_lanes(&py, &git, false), json!([]));
    assert_eq!(open_lanes(&py, &git, true), json!([]));
    repo.git(&["checkout", "-q", "lane/item-d6960"]);
    repo.write("late.txt", "pushed after the refresh\n");
    repo.commit("late");
    repo.main();
    assert_eq!(open_lanes(&py, &git, true), Value::Null);
}

/// A forge that gives no answer does not hold a close which Git alone proves.
#[test]
fn git_alone_decides_when_the_forge_does_not_answer() {
    let Some(py) = interpreter("git_alone_decides_when_the_forge_does_not_answer") else {
        return;
    };
    let repo = leftover_lanes();
    repo.git(&[
        "remote",
        "add",
        "origin",
        "https://github.com/fixture/lanes",
    ]);
    let none = py.module("builtins").unwrap().attr("None").unwrap();
    py.module("plangraph.keeper.context_sources")
        .unwrap()
        .set("_closed_lane_pr", &py.select_page(&none).unwrap())
        .unwrap();
    py.bind_lane_classification().unwrap();
    let git = adapter(&py, &repo);
    assert_eq!(open_lanes(&py, &git, false), json!([]));
    add_unmerged_lane(&repo);
    let git = adapter(&py, &repo);
    assert_eq!(open_lanes(&py, &git, false), Value::Null);
}

/// The scheduled pass keeps its list of closed keys and names their lanes beside it.
#[test]
fn a_scheduled_report_names_the_lanes_of_closed_keys() {
    let Some(py) = interpreter("a_scheduled_report_names_the_lanes_of_closed_keys") else {
        return;
    };
    let repo = leftover_lanes();
    py.bind_lane_classification().unwrap();
    guard(&py, &repo).unwrap();
    let mut report = json!({"closed": ["demo:ITEM"], "would_close": []});
    annotate(&mut report);
    assert_eq!(report["closed"], json!(["demo:ITEM"]));
    let lanes = &report["closed_lanes"]["demo:ITEM"];
    assert_eq!(lanes[0]["class"], "superseded", "{report}");
    assert_eq!(lanes[1]["class"], "merged", "{report}");
}

/// A lane the list leaves out must still be proven. A verified closed pull request takes out the
/// head it was verified for, not another copy of the branch.
#[test]
fn only_a_verified_closed_pull_request_takes_a_lane_out_of_the_proof() {
    let lane = |name: &str, branch: &str, tip: &str| Lane {
        name: name.to_owned(),
        branch: branch.to_owned(),
        tip: tip.to_owned(),
    };
    let none = BTreeSet::new();
    let omitted = judge(&[], &[lane("a", "a", "1")], &[Class::Unknown], &none, 5);
    assert_eq!(omitted.0, None);
    // A list cut at its limit keeps the exclusions it had already verified.
    let closed = BTreeSet::from([("closed".to_owned(), "1".to_owned())]);
    let (kept, report) = judge(
        &["open".to_owned()],
        &[lane("closed", "closed", "1"), lane("open", "open", "2")],
        &[Class::Unmerged, Class::Unmerged],
        &closed,
        1,
    );
    assert_eq!(kept, Some(vec!["open".to_owned()]));
    assert_eq!(report[0]["class"], "closed_pr");
    // The remote copy moved on past the closed head, and the cut list does not name it.
    let (kept, report) = judge(
        &[],
        &[
            lane("closed", "closed", "1"),
            lane("origin/closed", "closed", "3"),
        ],
        &[Class::Unmerged, Class::Unmerged],
        &closed,
        5,
    );
    assert_eq!(kept, Some(vec!["origin/closed".to_owned()]));
    assert_eq!(report[1]["class"], "unmerged");
}

/// A close that cannot list the current heads is unknown, never the answer of an older listing.
#[test]
fn a_close_without_a_fresh_listing_is_unknown() {
    let Some(py) = interpreter("a_close_without_a_fresh_listing_is_unknown") else {
        return;
    };
    let repo = leftover_lanes();
    py.bind_lane_classification().unwrap();
    let git = adapter(&py, &repo);
    assert_eq!(open_lanes(&py, &git, false), json!([]));
    let sources = py.module("plangraph.keeper.context_sources").unwrap();
    let path = py.text(repo.path().to_str().unwrap()).unwrap();
    let no = py.module("builtins").unwrap().attr("False").unwrap();
    let older = sources.method("_refs", &[&git, &path, &no]).unwrap();
    add_unmerged_lane(&repo);
    let none = py.module("builtins").unwrap().attr("None").unwrap();
    let answers = py.module("builtins").unwrap().method("list", &[]).unwrap();
    for answer in [&none, &older, &older] {
        answers.method("append", &[answer]).unwrap();
    }
    let listing = py
        .module("unittest.mock")
        .unwrap()
        .attr("Mock")
        .unwrap()
        .call(&[], &[("side_effect", &answers)])
        .unwrap();
    sources.set("_refs", &listing).unwrap();
    assert_eq!(open_lanes(&py, &git, true), Value::Null);
}

/// `show` asks for current heads by position; a branch that moved is read, not called unknown.
/// A ref outside the shared grammar is skipped, as the observation itself skips it.
#[test]
fn a_fresh_read_follows_the_moved_heads_and_skips_refs_it_cannot_name() {
    let Some(py) =
        interpreter("a_fresh_read_follows_the_moved_heads_and_skips_refs_it_cannot_name")
    else {
        return;
    };
    let repo = leftover_lanes();
    py.bind_lane_classification().unwrap();
    let git = adapter(&py, &repo);
    assert_eq!(open_lanes(&py, &git, false), json!([]));
    add_unmerged_lane(&repo);
    repo.git(&["branch", "-m", "lane/item-wip", "lane/item+try"]);
    let fresh = || {
        let yes = py.module("builtins").unwrap().attr("True").unwrap();
        py.module("plangraph.keeper.context_sources")
            .unwrap()
            .method(
                "open_lanes",
                &[
                    &git,
                    &py.text("demo").unwrap(),
                    &py.text("demo:ITEM").unwrap(),
                    &yes,
                ],
            )
            .unwrap()
            .decode_json::<Value>()
            .unwrap()
    };
    assert_eq!(fresh(), json!([]));
    repo.git(&["branch", "lane/item-next", "lane/item+try"]);
    assert_eq!(fresh(), json!(["lane/item-next"]));
}
