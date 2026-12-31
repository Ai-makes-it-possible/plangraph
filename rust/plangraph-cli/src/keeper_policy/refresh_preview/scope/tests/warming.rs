//! Count adapter reads through a complete native merge index publication.
use super::{delivery::harness::Harness, json, Object, Python};
use serde_json::Value;
use std::{collections::BTreeSet, path::Path};

/// Remove an input specific to the net diff after the first pass over the same merge.
pub(super) fn exercise_landing_diff_reuse(py: &Python) {
    let repo = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let output = pg_worker_core::git_test_support::command(repo.path())
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-qb", "main"]);
    git(&["commit", "--allow-empty", "-qm", "Fork"]);
    git(&["checkout", "-qb", "topic"]);
    std::fs::write(repo.path().join("work.txt"), "delivered\n").unwrap();
    git(&["add", "work.txt"]);
    git(&["commit", "-qm", "Topic\n\nPlan-Item: demo:WORK"]);
    let topic = git(&["rev-parse", "HEAD"]);
    git(&["checkout", "-q", "main"]);
    std::fs::write(repo.path().join("main.txt"), "first parent only\n").unwrap();
    git(&["add", "main.txt"]);
    git(&["commit", "-qm", "Advance main"]);
    let base = git(&["rev-parse", "HEAD"]);
    let tree = git(&["rev-parse", "HEAD^{tree}"]);
    let object = loose_object(repo.path(), &tree);
    let tree_bytes = std::fs::read(&object).unwrap();
    git(&["merge", "--no-ff", "-qm", "Land topic", "topic"]);
    let landing = git(&["rev-parse", "HEAD"]);
    let landing_tree = loose_object(repo.path(), &git(&["rev-parse", "HEAD^{tree}"]));
    let peer = tempfile::tempdir().unwrap();
    git(&["clone", "-q", "--local", ".", peer.path().to_str().unwrap()]);
    let repos = json!({"demo": {"path": repo.path()}, "peer": {"path": peer.path()}});
    let harness = Harness::new(py, repo.path(), &repos, false);
    let items = [json!({"key":"demo:WORK", "project":"demo", "state":"open", "kind":"lane"})];
    let warm = || {
        harness.warm(&items);
        harness
            .store
            .attr("_warmed")
            .unwrap()
            .method("get", &[&py.text("demo").unwrap()])
            .unwrap()
    };
    let delivered = json!(["demo:WORK"]);
    let before = py.net_diff_reads();
    assert_eq!(
        classes(py, &warm())[&landing]["code"],
        delivered,
        "cold landing diff"
    );
    assert_eq!(py.net_diff_reads() - before, 1, "one cold landing diff");
    std::fs::remove_file(&object).unwrap();
    let index = warm();
    assert_eq!(
        py.net_diff_reads() - before,
        1,
        "warm pass repeated the net-diff read"
    );
    assert_eq!(
        classes(py, &index)[&landing]["code"],
        delivered,
        "second pass lost the complete landing diff"
    );

    let peer_object = loose_object(peer.path(), &tree);
    std::fs::remove_file(&peer_object).unwrap();
    let requested = BTreeSet::from([landing.clone()]);
    assert!(classify(&harness, "peer", &index, &requested)[&landing].is_null());
    std::fs::write(peer_object, &tree_bytes).unwrap();
    assert_eq!(
        classify(&harness, "peer", &index, &requested)[&landing]["code"],
        delivered
    );

    py.bind_plain_merge_projects(&harness.store, &json!({
        "repos": {"demo": {"allow_plain_merge_landing":true, "plain_merge_landing_until":landing}}
    })).unwrap();
    assert_eq!(
        classify(&harness, "demo", &index, &requested)[&landing]["plain"]["early"],
        delivered
    );
    py.bind_plain_merge_projects(&harness.store, &json!({"repos":{}}))
        .unwrap();
    assert!(classify(&harness, "demo", &index, &requested)[&landing]["plain"].is_null());

    let pin = py
        .module("builtins")
        .unwrap()
        .method("dict", &[&index])
        .unwrap();
    pin.method(
        "__setitem__",
        &[&py.text("target").unwrap(), &py.text(&base).unwrap()],
    )
    .unwrap();
    assert!(classify(&harness, "demo", &pin, &requested)[&landing].is_null());

    std::fs::write(&object, &tree_bytes).unwrap();
    std::fs::write(repo.path().join("next.txt"), "new delivery\n").unwrap();
    git(&["add", "next.txt"]);
    git(&["commit", "-qm", "Next landing\n\nPlan-Item: demo:NEXT"]);
    let next = git(&["rev-parse", "HEAD"]);
    let fresh = || {
        py.module("plangraph.keeper.context_sources")
            .unwrap()
            .attr("work_index")
            .unwrap()
            .call(
                &[&harness.git, &py.text("demo").unwrap()],
                &[("fresh", &py.json(&true).unwrap())],
            )
            .unwrap()
    };
    let index = fresh();
    std::fs::remove_file(&object).unwrap();
    let both = BTreeSet::from([landing.clone(), next.clone()]);
    let reads = py.net_diff_reads();
    let after = classify(&harness, "demo", &index, &both);
    assert_eq!(after[&landing]["code"], delivered);
    assert_eq!(after[&next]["code"], json!(["demo:NEXT"]));
    assert_eq!(
        py.net_diff_reads() - reads,
        1,
        "only the new landing needs its diff"
    );

    let landing_tree_bytes = std::fs::read(&landing_tree).unwrap();
    std::fs::remove_file(&landing_tree).unwrap();
    let warm_advance = classify(&harness, "demo", &index, &both);
    assert_eq!(warm_advance[&next]["code"], json!(["demo:NEXT"]));
    assert_eq!(py.net_diff_reads() - reads, 1, "warm fast-forward landing");
    std::fs::write(landing_tree, landing_tree_bytes).unwrap();

    git(&["revert", "--no-edit", &topic]);
    let after_revert = classify(&harness, "demo", &fresh(), &both);
    assert_eq!(after_revert[&landing]["code"], json!([]));
    assert_eq!(after_revert[&next]["code"], json!(["demo:NEXT"]));
}

/// Point at a loose object created by the scratch repository.
fn loose_object(repo: &Path, sha: &str) -> std::path::PathBuf {
    let (prefix, suffix) = sha.split_at(2);
    repo.join(".git/objects").join(prefix).join(suffix)
}

/// Read classes published on the pinned index by production warming.
fn classes(py: &Python, index: &Object<'_>) -> Value {
    index
        .method("get", &[&py.text("_native_landing_classes").unwrap()])
        .unwrap()
        .decode_json()
        .unwrap()
}

/// Request the same landing IDs under explicitly changed repository and index conditions.
fn classify(
    harness: &Harness<'_>,
    project: &str,
    index: &Object<'_>,
    shas: &BTreeSet<String>,
) -> Value {
    let py = harness.py;
    py.warm_delivery_classes(
        &harness.store,
        &harness.git,
        &py.text(project).unwrap(),
        index,
        shas,
    )
    .unwrap();
    classes(py, index)
}

/// Warm two repositories whose candidates share a single landing in each checkout.
pub(super) fn repository_reads_are_shared_by_twenty_four_candidates(py: &Python) {
    let root = tempfile::tempdir().unwrap();
    let mut repos = std::collections::BTreeMap::new();
    for project in ["demo", "peer"] {
        let repo = root.path().join(project);
        std::fs::create_dir(&repo).unwrap();
        let git = |args: &[&str]| {
            let result = pg_worker_core::git_test_support::command(&repo)
                .args(args)
                .output()
                .unwrap();
            assert!(result.status.success(), "{result:?}");
        };
        git(&["init", "-qb", "main"]);
        let trailers = (0..12)
            .map(|n| format!("Plan-Item: {project}:ITEM-{n:02}\n"))
            .collect::<String>();
        git(&[
            "commit",
            "--allow-empty",
            "-qm",
            &format!("Delivery\n\n{trailers}"),
        ]);
        git(&["checkout", "-qb", "lane/item-00"]);
        git(&["commit", "--allow-empty", "-qm", "Open lane"]);
        git(&["checkout", "-q", "main"]);
        repos.insert(project, repo);
    }
    let namespace = py.dict().unwrap();
    for (name, value) in [
        ("repos", py.json(&json!(repos)).unwrap()),
        (
            "install_native",
            py.daemon_ready(&py.dict().unwrap()).unwrap(),
        ),
    ] {
        namespace
            .method("__setitem__", &[&py.text(name).unwrap(), &value])
            .unwrap();
    }
    py.module("builtins")
        .unwrap()
        .method("exec", &[&py.text(SCAN).unwrap(), &namespace])
        .unwrap();
}

const SCAN: &str = r#"
import time
from collections import Counter
from types import SimpleNamespace
from unittest.mock import Mock, patch
from plangraph.keeper import context_sources
from plangraph.keeper.api_routes import MergeRefresh
from plangraph.keeper.evidence_git import GitAdapter
from plangraph.keeper.store import Store

items = [dict(key=f"{project}:ITEM-{i:02}", project=project, state="open", kind="lane")
         for project in repos for i in range(12)]
landing_warms, lane_reads, forge_reads, branch_reads = (Counter() for _ in range(4))
warm = Store._warm_landings
git_ok = context_sources._ok
def landings(self, project, commits, **kwargs):
    landing_warms[project] += 1
    return warm(self, project, commits, **kwargs)
def refs(git, repo, *_args, **_kwargs):
    lane_reads[repo] += 1
    names = ("refs/heads/lane/item-00", "refs/remotes/origin/lane/item-00")
    # The legacy reader resolves a branch lacking an object ID in the listing.
    if repo == repos["demo"]:
        return names[:1], {"origin"}, {}, {}
    return names, {"origin"}, {names[1]: git.ref_commit(repo, names[0])}, {}
def origin(git, repo, args):
    if lane_reads[repo] and args == ["remote", "get-url", "origin"]:
        return "https://github.com/fixture/repo"
    return git_ok(git, repo, args)
def closed_pr(_git, repo, _hosted, short, sha):
    branch_reads[repo, short, sha] += 1
    return 3 if repo == repos["demo"] else None
def merged_pr(project, sha, _ref):
    forge_reads[project, sha] += 1
    return None

git = GitAdapter(repos)
store = Store(None, ctx={"git": git, "ci": SimpleNamespace(merged_pr_for=merged_pr)})
store._all_items = lambda: items
server = SimpleNamespace(store=store, lock=__import__("threading").Lock())
refresh = server.merge_refresh = MergeRefresh(server)
install_native(server)
receipts = Mock(return_value=("demo", {"fixture-peer": None}))
with patch.object(refresh, "_read_release_coverage", receipts), \
     patch.object(Store, "_warm_landings", landings), \
     patch.object(context_sources, "_refs", refs), \
     patch.object(context_sources, "_ok", origin), \
     patch.object(context_sources, "_closed_lane_pr", closed_pr):
    refresh._build(0, time.monotonic())
    assert refresh.state == "ready", refresh.state
    receipts.assert_called_once()
    assert refresh._bundle["_release_coverage"] == {"fixture-peer": None}
    assert len(refresh._bundle["_deploy_warm"]) == 24
    assert (landing_warms, lane_reads) == (Counter(dict.fromkeys(repos, 1)),
                                          Counter(dict.fromkeys(repos.values(), 1))), (landing_warms, lane_reads)
    assert len(forge_reads) == 2 and set(forge_reads.values()) == {1}, forge_reads
    assert len(branch_reads) == 2 and set(branch_reads.values()) == {1}, branch_reads
    for project, expected in [("demo", []), ("peer", None)]:
        index = refresh._bundle["_warmed"][project]
        assert context_sources.open_lanes(git, project, f"{project}:ITEM-00", frozen=True,
                head=index["target"], cache=refresh._bundle["_lanes"]) == expected
    assert len(branch_reads) == 2 and set(branch_reads.values()) == {1}, branch_reads
"#;
