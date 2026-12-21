//! Exercise claim and readiness hints against real default-branch commits.

#[cfg(unix)]
#[path = "../../test_support/keeper_postgres.rs"]
mod keeper_postgres;
#[cfg(unix)]
#[path = "../../test_support/python.rs"]
mod test_python;

use pg_worker_core::git_test_support;
use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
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

/// Check the same JSON policy operation the Keeper index invokes.
#[test]
fn spec_paths_are_partitioned_from_mixed_and_code_landings() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path();
    git(repo, &["init", "-qb", "main"]);
    let spec = land(
        repo,
        "demo:SPEC",
        &[
            "docs/specs/a.md",
            "changelog.d/a.md",
            "docs-map.d/sub/a.map",
            ".docs-map",
        ],
    );
    let mixed = land(repo, "demo:MIXED", &["docs/specs/b.md", "src/b.rs"]);
    let code = land(repo, "demo:CODE", &["docs/specs-other/c.md"]);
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
    });
    let mut child = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .args(["keeper-policy", "claim-landings"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    write!(
        child.stdin.take().unwrap(),
        "{}",
        json!({"repo": repo, "commits": inputs})
    )
    .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    let result: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(result["claim_landings_complete"], true);
    assert_eq!(result["classified_landings"][&spec], true);
    assert_eq!(result["classified_landings"][&mixed], false);
    assert_eq!(
        result["spec_hints"]["demo:SPEC"],
        format!("spec landed {}", &spec[..8])
    );
    assert_eq!(result["claim_commits"]["demo:SPEC"], json!([]));
    assert_eq!(result["claim_commits"]["demo:MIXED"], inputs["demo:MIXED"]);
    assert_eq!(result["claim_commits"]["demo:CODE"], inputs["demo:CODE"]);
    assert_eq!(
        result["claim_commits"]["demo:DELETE"],
        inputs["demo:DELETE"]
    );
    assert_eq!(result["claim_commits"]["demo:EMPTY"], inputs["demo:EMPTY"]);
    assert_eq!(result["claim_commits"]["demo:OLD"], inputs["demo:MIXED"]);
}

/// Drive the real Keeper claim, ready and show entry points with the built Rust policy.
#[cfg(unix)]
#[test]
fn keeper_allows_spec_only_claims_and_surfaces_the_landing_sha() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path();
    git(repo, &["init", "-qb", "main"]);
    let mixed = land(repo, "demo:MIXED", &["docs/specs/mixed.md", "src/mixed.rs"]);
    let code = land(repo, "demo:CODE", &["src/code.rs"]);
    let earlier = land(repo, "demo:EARLIER", &["src/earlier.rs"]);
    for n in 0..6 {
        land(
            repo,
            "demo:EARLIER",
            &[&format!("docs/specs/earlier-{n}.md")],
        );
    }
    git(repo, &["checkout", "-qb", "spec-lane"]);
    let spec = land(repo, "SPEC", &["docs/specs/claim.md", ".docs-map"]);
    git(repo, &["checkout", "-q", "main"]);
    git(
        repo,
        &["merge", "--no-ff", "-qm", "Merge PR #42", "spec-lane"],
    );

    let bridge = r#"
import sys
from plangraph.keeper.context_sources import decision_book
from plangraph.keeper.errors import Refused
from plangraph.keeper.evidence_git import GitAdapter
from plangraph.keeper.store_context import ContextMixin

repo, spec, mixed, code, earlier = sys.argv[1:]
adapter = GitAdapter({"demo": {"path": repo, "ref": "main"}})
context = ContextMixin()
context._adapter = lambda name: adapter
indexes = context._work_indexes({"demo"}, fresh=True)
book = decision_book(None)
claim_inputs = {"book": book, "clock": {"carried": {}, "notes": {}, "last": {}, "reconfirmed": {}}}
for item_id, sha in (("SPEC", spec), ("MIXED", mixed), ("CODE", code), ("EARLIER", earlier)):
    item = {"key": f"demo:{item_id}", "project": "demo", "state": "open"}
    direct = context._work(item, False)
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
"#;
    let output = test_python::command()
        .args(["-c", bridge])
        .arg(repo)
        .args([&spec, &mixed, &code, &earlier])
        .env("PG_KEEPER_POLICY_BIN", env!("CARGO_BIN_EXE_plangraph"))
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");

    let Some(mut python) = keeper_postgres::command() else {
        return;
    };
    let tests = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests");
    let fixture = r#"
import sys
from pathlib import Path

sys.path.append(sys.argv[1])
from keeper_util import World, seed
from plangraph.keeper.errors import Refused
from plangraph.keeper.evidence_git import GitAdapter

repo, spec, mixed, code, earlier = sys.argv[2:]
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
    let output = python
        .args(["-c", fixture])
        .arg(tests)
        .arg(repo)
        .args([spec, mixed, code, earlier])
        .env("PG_KEEPER_POLICY_BIN", env!("CARGO_BIN_EXE_plangraph"))
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
}
