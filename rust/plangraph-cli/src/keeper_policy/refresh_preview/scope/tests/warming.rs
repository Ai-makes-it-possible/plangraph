//! Count adapter reads through a complete native merge index publication.
use super::{json, Python};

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
    # A legacy partial listing still resolves its missing object ID when needed.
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
        assert context_sources.open_lanes(git, project, f"{project}:ITEM-00", index, frozen=True,
                head=index["target"], cache=refresh._bundle["_lanes"]) == expected
    refresh.expires_at = time.monotonic() + 300
    refresh._consume()
    store._frozen_lanes = True
    for _ in range(2):
        for item in items:
            if item["key"] == "peer:ITEM-00":
                continue  # its hosted lane proof is intentionally unavailable
            assert store._merged_work_commits(item)
    assert lane_reads == Counter(dict.fromkeys(repos.values(), 1)), lane_reads
    assert len(branch_reads) == 2 and set(branch_reads.values()) == {1}, branch_reads
"#;
