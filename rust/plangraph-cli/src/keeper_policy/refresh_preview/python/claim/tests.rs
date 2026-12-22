//! Exercise the native callbacks with the real Git adapter and Keeper store.
#[path = "../../../../../../test_support/keeper_postgres.rs"]
mod keeper_postgres;
mod note;
mod paths;

use super::super::super::{daemon::test_support::interpreter_with, Object, Python};
use pg_worker_core::git_test_support;
use serde_json::{json, Value};
use std::{fs, path::Path};

/// Run Git in an isolated fixture checkout.
fn git(repo: &Path, args: &[&str]) -> String {
    let output = git_test_support::command(repo).args(args).output().unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// Land one immutable Plan-Item commit with the supplied changed files.
fn land(repo: &Path, item: &str, files: &[&str]) -> String {
    for file in files {
        let path = repo.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, item).unwrap();
    }
    git(repo, &["add", "-A"]);
    git(
        repo,
        &[
            "commit",
            "-qm",
            "land work",
            "-m",
            &format!("Plan-Item: {item}"),
        ],
    );
    git(repo, &["rev-parse", "HEAD"])
}

/// Drive the production native bindings in an isolated interpreter.
#[test]
fn keeper_allows_spec_only_claims_and_surfaces_the_landing_sha() {
    const DB: &str = "PG_NATIVE_CLAIM_LANDINGS_DB";
    let Some(py) = interpreter_with(
        module_path!(),
        "keeper_allows_spec_only_claims_and_surfaces_the_landing_sha",
        |child| {
            child.env_remove(DB);
            let postgres = keeper_postgres::command();
            if let Some(postgres) = &postgres {
                child.env(DB, "1");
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
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path();
    git(repo, &["init", "-qb", "main"]);
    let mixed = land(repo, "demo:MIXED", &["docs/specs/mixed.md", "src/mixed.rs"]);
    let code = land(repo, "demo:CODE", &["src/code.rs"]);
    let earlier = land(repo, "demo:EARLIER", &["src/earlier.rs"]);
    for n in 0..22 {
        land(
            repo,
            "demo:EARLIER",
            &[&format!("docs/specs/earlier-{n}.md")],
        );
    }
    land(repo, "demo:SPEC", &["docs/specs/older.md"]);
    git(repo, &["checkout", "-qb", "spec-lane"]);
    let spec = land(
        repo,
        "SPEC",
        &["docs/specs/claim.md", "docs-map.d/claim.map"],
    );
    git(repo, &["checkout", "-q", "main"]);
    git(
        repo,
        &["merge", "--no-ff", "-qm", "Merge PR #42", "spec-lane"],
    );

    py.bind_claim_landings().unwrap();
    py.bind_claim_landings().unwrap();
    let namespace = py
        .json(&json!({"repo":repo, "spec":spec, "mixed":mixed, "code":code, "earlier":earlier}))
        .unwrap();
    let builtins = py.module("builtins").unwrap();
    builtins
        .method("exec", &[&py.text(BRIDGE).unwrap(), &namespace])
        .unwrap();
    assert_projected_hints(&py, &namespace, &spec, &code);
    assert_single_pinned_merge_lookup(&py, &namespace, repo);
    if std::env::var_os(DB).is_some() {
        builtins
            .method("exec", &[&py.text(STORE).unwrap(), &namespace])
            .unwrap();
        let info: Value = namespace
            .method("__getitem__", &[&py.text("info").unwrap()])
            .unwrap()
            .decode_json()
            .unwrap();
        assert_eq!(info["work_exists"]["trailer_only"]["sha"], spec);
        assert_eq!(
            info["stale"],
            format!(
                "trailer only {} | land work | docs-map.d/claim.map, docs/specs/claim.md",
                &spec[..8]
            )
        );
        note::exercise(&py);
    }
}

/// Read back the installed hint, complete path observations, and retry result.
fn assert_projected_hints(py: &Python, namespace: &Object<'_>, spec: &str, code: &str) {
    let get = |key| {
        namespace
            .method("__getitem__", &[&py.text(key).unwrap()])
            .unwrap()
    };
    let pending: Value = get("pending").decode_json().unwrap();
    assert_eq!(pending["commits"], json!([]));
    assert!(pending["trailer_only"].is_null());
    let malformed: Value = get("malformed").decode_json().unwrap();
    assert!(malformed.get("trailer_only").is_none());
    assert_eq!(malformed["commits"], json!([]));
    for hint in ["retried", "shown", "work"] {
        let work: Value = get(hint).decode_json().unwrap();
        assert_eq!(work["commits"], json!([]));
        let trailer = &work["trailer_only"];
        assert_eq!(trailer["sha"], spec);
        assert_eq!(trailer["subject"], "land work");
        assert_eq!(
            trailer["changed_paths"],
            json!(["docs-map.d/claim.map", "docs/specs/claim.md"])
        );
    }
    let ready: Value = get("ready").decode_json().unwrap();
    assert_eq!(
        ready["demo:SPEC"]["context"]["stale"],
        format!(
            "trailer only {} | land work | docs-map.d/claim.map, docs/specs/claim.md",
            &spec[..8]
        )
    );
    assert_eq!(ready["demo:SPEC"]["merged_on_default"], false);
    assert_eq!(ready["demo:CODE"]["merged_on_default"], true);
    assert_eq!(
        ready["demo:CODE"]["context"]["stale"],
        format!("already merged {} | land work | src/code.rs", &code[..8])
    );
    assert_eq!(
        ready["demo:CODE"]["context"]["work_exists"]["commits"][0]["changed_paths"],
        json!(["src/code.rs"])
    );
    let cache: Value = get("adapter")
        .attr("_native_claim_classes")
        .unwrap()
        .decode_json()
        .unwrap();
    let by_repo = cache.as_object().unwrap().values().next().unwrap();
    assert_eq!(by_repo[code]["paths"], json!(["src/code.rs"]));
    assert_eq!(
        by_repo[spec]["paths"],
        json!(["docs-map.d/claim.map", "docs/specs/claim.md"])
    );
}

/// Compare the direct and indexed witnesses and count the display's exact merge lookup.
fn assert_single_pinned_merge_lookup(py: &Python, namespace: &Object<'_>, repo: &Path) {
    let get = |key| {
        namespace
            .method("__getitem__", &[&py.text(key).unwrap()])
            .unwrap()
    };
    let sources = get("context_sources");
    let merge = sources.attr("_merge_of").unwrap();
    let mocks = py.module("unittest.mock").unwrap();
    let recorded = mocks
        .attr("Mock")
        .unwrap()
        .call(&[], &[("wraps", &merge)])
        .unwrap();
    let patch = mocks
        .attr("patch")
        .unwrap()
        .method(
            "object",
            &[&sources, &py.text("_merge_of").unwrap(), &recorded],
        )
        .unwrap();
    let no = py.module("builtins").unwrap().attr("False").unwrap();
    let context = get("context");
    let head = git(repo, &["rev-parse", "main"]);
    py.with(&patch, |_| {
        for (id, name, field) in [
            ("SPEC", "spec", "trailer_only"),
            ("MIXED", "mixed", "commits"),
            ("CODE", "code", "commits"),
            ("EARLIER", "earlier", "commits"),
        ] {
            let key = py.text(&format!("demo:{id}"))?;
            let project = py.text("demo")?;
            let item =
                py.json(&json!({"key":format!("demo:{id}"), "project":"demo", "state":"open"}))?;
            recorded.method("reset_mock", &[])?;
            let direct: Value = context.method("_work", &[&item, &no])?.decode_json()?;
            let indexed: Value = context
                .method(
                    "_indexed_delivery",
                    &[&get("indexes"), &key, &project, &get("book")],
                )?
                .decode_json()?;
            let expected = py.decode(&get(name))?;
            for work in [&direct, &indexed] {
                let witness = if field == "commits" {
                    &work[field][0]
                } else {
                    &work[field]
                };
                assert_eq!(witness["sha"], expected);
                assert_eq!(witness["subject"], "land work");
            }
            assert_eq!(direct[field], indexed[field]);
            recorded.method("assert_called_once", &[])?;
            let args = recorded.attr("call_args")?.attr("args")?;
            assert_eq!(py.decode(&args.tuple_at(2)?)?, head);
            assert_eq!(py.decode(&args.tuple_at(3)?)?, expected);
        }
        Ok(())
    })
    .unwrap();
}

const BRIDGE: &str = r#"
from concurrent.futures import ThreadPoolExecutor
from threading import Barrier

from keeper_util import defn
from plangraph.keeper import context_sources, timing
from plangraph.keeper.errors import Refused
from plangraph.keeper.evidence_git import GitAdapter
from plangraph.keeper.store_context import ContextMixin

adapter = GitAdapter({"demo": {"path": repo, "ref": "main"},
                      "alias": {"path": repo, "ref": "spec-lane"}})
context = ContextMixin()
context._adapter = lambda name: adapter
indexes = context._work_indexes({"demo"}, fresh=True)
book = context_sources.decision_book(None)
with timing.io_budget(0):
    pending = context._indexed_delivery(indexes, "demo:SPEC", "demo", book)
retried = context._indexed_delivery(indexes, "demo:SPEC", "demo", book)

def scope(name, key, source):
    raw = {**indexes[name], "commits": {key: [{"sha": source}]}}
    raw.pop("_native_claim_projection", None)
    return {name: raw}

# Both workers read the same empty cache before either can publish its result.
adapter._native_claim_classes = {}
barrier, timeout = Barrier(2), timing.io_timeout
def paired_budget(seconds):
    barrier.wait(timeout=5)
    return timeout(seconds)
timing.io_timeout = paired_budget
try:
    with ThreadPoolExecutor(2) as pool:
        first = pool.submit(context._indexed_delivery, scope("demo", "demo:CODE", code),
                            "demo:CODE", "demo", book)
        second = pool.submit(context._indexed_delivery, scope("alias", "alias:SPEC", spec),
                             "alias:SPEC", "alias", book)
        assert first.result()["commits"] and second.result()["commits"] == []
finally:
    timing.io_timeout = timeout

# A cached object remains classified when only the native object walk runs out of time.
timing.io_timeout = lambda seconds: 0 if seconds == 4 else timeout(seconds)
try:
    assert context._work({"key": "demo:CODE", "project": "demo"}, False)["commits"]
    shown = context._work({"key": "alias:SPEC", "project": "alias"}, False)
finally:
    timing.io_timeout = timeout

malformed = context._indexed_delivery(scope("demo", "b:c", spec), "a:b:c", "demo", book)

class SlottedGit:
    __slots__ = ()
    repo_path = staticmethod(adapter.repo_path)
    repo_ref = staticmethod(adapter.repo_ref)
context._adapter = lambda name: SlottedGit()
work = context._indexed_delivery(scope("demo", "demo:SPEC", spec), "demo:SPEC", "demo", book)
context._adapter = lambda name: adapter

claim_inputs = {"book": book, "clock": {"carried": {}, "notes": {}, "last": {}, "reconfirmed": {}}}
for item_id, sha in (("SPEC", spec), ("MIXED", mixed), ("CODE", code), ("EARLIER", earlier)):
    item = {"key": f"demo:{item_id}", "project": "demo", "state": "open"}
    for stale_checks in (True, False):
        try:
            context._claim_guard(item, None, shared=claim_inputs, stale_checks=stale_checks)
        except Refused as error:
            assert item_id != "SPEC" and sha[:8] in error.msg, (item_id, error)
        else:
            assert item_id == "SPEC", item_id
assert indexes["demo"]["commits"]["SPEC"][0]["sha"] == spec
assert context._work({"key": "demo:SPEC", "project": "demo"}, False)["commits"] == []

context._all_items = lambda: [
    dict(defn(item), key=f"demo:{item}", state="open") for item in ("SPEC", "MIXED", "CODE", "EARLIER")
]
context._open_claim_trains = lambda: {}
context._claim_train = lambda *args: None
context._inputs = lambda *args: dict(claim_inputs, graph=({}, {}))
context._last_activity_map = lambda: {}
context._reasons = lambda *args: {}
ready = {row["key"]: row for row in context._ready_items("demo")}
assert ready["demo:SPEC"]["ready_status"] == "ready", ready
assert all(ready[f"demo:{item}"]["ready_status"] == "needs_reconcile"
           for item in ("MIXED", "CODE", "EARLIER")), ready
"#;

const STORE: &str = r#"
from pathlib import Path

from keeper_util import World, seed
from plangraph.keeper.errors import Refused
from plangraph.keeper.evidence_git import GitAdapter

world = World(Path(repo))
try:
    world.store.ctx = {"git": GitAdapter({"demo": {"path": repo, "ref": "main"}})}
    seed(world, [(item, []) for item in ("SPEC", "MIXED", "CODE", "EARLIER")])
    store, reader, claimant = world.store, world.p("reader"), world.p("l1main")
    ready = store.ready_data(reader, project="demo", include_merged=True)
    rows = {row["key"]: row for row in ready["items"]}
    assert not rows["demo:SPEC"]["merged_on_default"]
    info = store.show(reader, "demo:SPEC")
    assert "merged" not in store.show(reader, "demo:SPEC", brief=True)
    assert store.claim(claimant, "demo:SPEC")["epoch"] == 1

    blocked = {row["key"]: row for row in ready["needs_reconcile"]}
    for item, sha in (("MIXED", mixed), ("CODE", code), ("EARLIER", earlier)):
        key = f"demo:{item}"
        assert sha[:8] in blocked[key]["reason"], blocked
        try:
            store.claim(claimant, key)
        except Refused as error:
            assert "already merged: Plan-Item commit " + sha[:8] in error.msg, error
        else:
            raise AssertionError(f"{key} was claimable")
finally:
    world.close()
"#;
