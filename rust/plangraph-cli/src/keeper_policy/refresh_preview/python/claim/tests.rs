//! Exercise the native callbacks with the real Git adapter and Keeper store.
#[path = "../../../../../../test_support/keeper_postgres.rs"]
mod keeper_postgres;

use super::super::super::{shared_library, Python};
use crate::keeper_policy::refresh_preview::claim_landings::{project as partition, spec_hint};
use pg_worker_core::git_test_support;
use serde_json::json;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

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

/// Compare spec and delivery paths, and reuse prior work outside the read deadline.
#[test]
fn spec_paths_are_partitioned_from_mixed_and_code_landings() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path();
    git(repo, &["init", "-qb", "main"]);
    let spec = land(
        repo,
        "demo:SPEC",
        &["docs/specs/a.md", "changelog.d/a.md", "docs-map.d/a.map"],
    );
    let mixed = land(repo, "demo:MIXED", &["docs/specs/b.md", "src/b.rs"]);
    let code = land(repo, "demo:CODE", &["docs/specs-other/c.md"]);
    let metadata = [
        "docs-map.d/policy",
        "docs-map.d/unmapped.json",
        "docs-map.d/sub/a.map",
        ".docs-map",
    ]
    .map(|path| land(repo, "demo:METADATA", &[path]));
    fs::remove_file(repo.join("src/b.rs")).unwrap();
    let deletion = land(repo, "demo:DELETE", &["docs/specs/d.md"]);
    git(repo, &["commit", "--allow-empty", "-qm", "empty trailer"]);
    let empty = git(repo, &["rev-parse", "HEAD"]);
    let inputs = json!({
        "demo:SPEC": [{"sha": spec, "date": "today"}],
        "demo:MIXED": [{"sha": mixed}],
        "demo:CODE": [{"sha": code}],
        "demo:DELETE": [{"sha": deletion}],
        "demo:EMPTY": [{"sha": empty}],
        "demo:OLD": [{"sha": spec}, {"sha": mixed}],
        "demo:METADATA": metadata.map(|sha| json!({"sha": sha})),
    });
    let candidates = serde_json::from_value(inputs.clone()).unwrap();
    let before = partition(repo, candidates, Default::default(), Instant::now());
    assert!(before.known.is_empty());
    assert_eq!(
        before.deliveries["demo:SPEC"],
        inputs["demo:SPEC"].as_array().unwrap().clone()
    );
    let result = partition(
        repo,
        before.deliveries,
        before.known,
        Instant::now() + Duration::from_secs(4),
    );
    assert!(result.known[&spec]);
    assert!(!result.known[&mixed]);
    assert_eq!(
        spec_hint(&result.specs["demo:SPEC"]).unwrap(),
        format!("spec landed {}", &spec[..8])
    );
    assert!(result.deliveries["demo:SPEC"].is_empty());
    for key in [
        "demo:MIXED",
        "demo:CODE",
        "demo:DELETE",
        "demo:EMPTY",
        "demo:METADATA",
    ] {
        assert_eq!(
            result.deliveries[key],
            inputs[key].as_array().unwrap().clone()
        );
    }
    assert_eq!(
        result.deliveries["demo:OLD"],
        inputs["demo:MIXED"].as_array().unwrap().clone()
    );

    // An elapsed deadline must keep partial progress and preserve unresolved deliveries.
    let partial = partition(
        repo,
        serde_json::from_value(inputs.clone()).unwrap(),
        [(spec.clone(), true)].into(),
        Instant::now(),
    );
    assert!(partial.deliveries["demo:SPEC"].is_empty());
    assert_eq!(partial.known.len(), 1);
    assert!(!partial.deliveries["demo:MIXED"].is_empty());

    // A tight deadline must keep completed classifications and their original projection.
    let cached = partition(
        repo,
        serde_json::from_value(inputs).unwrap(),
        result.known.clone(),
        Instant::now(),
    );
    assert_eq!(cached.deliveries, result.deliveries);
    assert_eq!(cached.specs, result.specs);
    assert_eq!(cached.known, result.known);
}

/// Drive the production native bindings in an isolated interpreter.
#[test]
fn keeper_allows_spec_only_claims_and_surfaces_the_landing_sha() {
    const CHILD: &str = "PG_NATIVE_CLAIM_LANDINGS_CHILD";
    const DB: &str = "PG_NATIVE_CLAIM_LANDINGS_DB";
    if std::env::var_os(CHILD).is_none() {
        let (_, module) = module_path!().split_once("::").unwrap();
        let selector =
            format!("{module}::keeper_allows_spec_only_claims_and_surfaces_the_landing_sha");
        let mut child = Command::new(std::env::current_exe().unwrap());
        child
            .args(["--exact", &selector, "--nocapture"])
            .env(CHILD, "1")
            .env_remove(DB);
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
        let output = child.output().unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("test result: ok. 1 passed;"),
            "{selector}\n{stdout}\n{}",
            String::from_utf8_lossy(&output.stderr),
        );
        return;
    }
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

    let command = crate::test_python::command();
    let interpreter = PathBuf::from(command.get_program());
    let py = Python::new(&shared_library(&interpreter).unwrap(), &interpreter).unwrap();
    let sources = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../src");
    let tests = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests");
    let sys_path = py.module("sys").unwrap().attr("path").unwrap();
    for path in [sources, tests] {
        sys_path
            .method(
                "insert",
                &[
                    &py.int(0).unwrap(),
                    &py.text(path.to_str().unwrap()).unwrap(),
                ],
            )
            .unwrap();
    }
    py.bind_claim_landings().unwrap();
    py.bind_claim_landings().unwrap();
    let namespace = py
        .json(&json!({"repo":repo, "spec":spec, "mixed":mixed, "code":code, "earlier":earlier}))
        .unwrap();
    let builtins = py.module("builtins").unwrap();
    builtins
        .method("exec", &[&py.text(BRIDGE).unwrap(), &namespace])
        .unwrap();
    if std::env::var_os(DB).is_some() {
        builtins
            .method("exec", &[&py.text(STORE).unwrap(), &namespace])
            .unwrap();
    }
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
assert pending["commits"] and "spec_landed" not in pending, pending
retried = context._indexed_delivery(indexes, "demo:SPEC", "demo", book)
assert retried["commits"] == [] and retried["spec_landed"] == f"spec landed {spec[:8]}", retried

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
assert adapter._native_claim_classes[repo] == {code: False, spec: True}

# A cached object remains classified when only the native object walk runs out of time.
timing.io_timeout = lambda seconds: 0 if seconds == 4 else timeout(seconds)
try:
    assert context._work({"key": "demo:CODE", "project": "demo"}, False)["commits"]
    shown = context._work({"key": "alias:SPEC", "project": "alias"}, False)
    assert shown["commits"] == [] and shown["spec_landed"] == f"spec landed {spec[:8]}", shown
finally:
    timing.io_timeout = timeout

malformed = context._indexed_delivery(scope("demo", "b:c", spec), "a:b:c", "demo", book)
assert "spec_landed" not in malformed, malformed

class SlottedGit:
    __slots__ = ()
    repo_path = staticmethod(adapter.repo_path)
    repo_ref = staticmethod(adapter.repo_ref)
context._adapter = lambda name: SlottedGit()
work = context._indexed_delivery(scope("demo", "demo:SPEC", spec), "demo:SPEC", "demo", book)
assert work["commits"] == [] and work["spec_landed"] == f"spec landed {spec[:8]}", work
context._adapter = lambda name: adapter

merge_reads = []
original_merge = context_sources._merge_of
def merge_of(*args):
    merge_reads.append(args[-1])
    return original_merge(*args)
context_sources._merge_of = merge_of
claim_inputs = {"book": book, "clock": {"carried": {}, "notes": {}, "last": {}, "reconfirmed": {}}}
for item_id, sha in (("SPEC", spec), ("MIXED", mixed), ("CODE", code), ("EARLIER", earlier)):
    item = {"key": f"demo:{item_id}", "project": "demo", "state": "open"}
    merge_reads.clear()
    direct = context._work(item, False)
    assert merge_reads == ([] if item_id == "SPEC" else [sha]), (item_id, merge_reads)
    indexed = context._indexed_delivery(indexes, item["key"], "demo", book)
    for work in (direct, indexed):
        ctx = dict(work_exists=work, superseded_premises={}, newer_decisions=[])
        hint = context._stale_reason(item, ctx)
        refusals = context._claim_staleness(ctx)
        if item_id == "SPEC":
            assert hint == f"spec landed {sha[:8]}" and not refusals, (hint, refusals)
        else:
            assert hint == f"already merged {sha[:8]}", (item_id, hint)
            assert refusals and sha[:8] in refusals[0], (item_id, refusals)
    for stale_checks in (True, False):
        try:
            context._claim_guard(item, None, shared=claim_inputs, stale_checks=stale_checks)
        except Refused as error:
            assert item_id != "SPEC" and sha[:8] in error.msg, (item_id, error)
        else:
            assert item_id == "SPEC", item_id
context_sources._merge_of = original_merge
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
assert ready["demo:SPEC"]["context"]["stale"] == f"spec landed {spec[:8]}", ready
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
    hint = f"spec landed {spec[:8]}"
    ready = store.ready_data(reader, project="demo", include_merged=True)
    rows = {row["key"]: row for row in ready["items"]}
    assert rows["demo:SPEC"]["context"]["stale"] == hint, ready
    assert not rows["demo:SPEC"]["merged_on_default"]
    assert hint in store.ready(reader, project="demo")
    info = store.show(reader, "demo:SPEC")
    assert info["stale"] == hint and info["work_exists"]["commits"] == [], info
    assert "merged" not in store.show(reader, "demo:SPEC", brief=True)
    assert store.claim(claimant, "demo:SPEC")["epoch"] == 1

    blocked = {row["key"]: row for row in ready["needs_reconcile"]}
    for item, sha in (("MIXED", mixed), ("CODE", code), ("EARLIER", earlier)):
        key = f"demo:{item}"
        assert sha[:8] in blocked[key]["reason"], blocked
        assert f"already merged {sha[:8]}" == store.show(reader, key)["stale"]
        try:
            store.claim(claimant, key)
        except Refused as error:
            assert "already merged: Plan-Item commit " + sha[:8] in error.msg, error
        else:
            raise AssertionError(f"{key} was claimable")
finally:
    world.close()
"#;
