//! The Keeper's scan and frozen close over two repositories, one of them with a lagging pull ref
//! or a listed head that nobody has.
use super::super::{batch::invoke, MethodCall, MethodDef, Object, Python, Raw};
use crate::keeper_policy::refresh_preview::{
    daemon::test_support::interpreter_with, scope::tests::delivery::harness::Harness,
};
use pg_worker_core::git_test_support;
use serde_json::{json, Value};
use std::{path::Path, ptr};

const HOSTED: &str = "https://github.com/demo/alpha\n";
static LIST_READS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

static FORGE: MethodDef = keywords(c"fake_forge_run", forge);
static ORIGIN: MethodDef = keywords(c"fake_origin_url", origin);

const fn keywords(
    name: &'static std::ffi::CStr,
    call: unsafe extern "C" fn(Raw, Raw, Raw) -> Raw,
) -> MethodDef {
    MethodDef {
        name: name.as_ptr(),
        call: MethodCall { keywords: call },
        flags: 3,
        doc: ptr::null(),
    }
}

/// `subprocess.run` that answers `gh pr list` with `state[1]` and runs everything else.
unsafe extern "C" fn forge(state: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(state, args, |py, state, args| {
        let command = args.tuple_at(0)?;
        let words: Vec<Value> = command.decode_json().unwrap_or_default();
        if words.first() != Some(&json!("gh")) {
            let original = state.method("__getitem__", &[&py.int(0)?])?;
            return original.forward_keywords(&args, kwargs);
        }
        if words.starts_with(
            &["gh", "pr", "list", "--state", "open", "--limit", "10000"].map(|arg| json!(arg)),
        ) {
            LIST_READS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        let listing = state.method("__getitem__", &[&py.int(1)?])?;
        completed(py, &command, &listing).map(Some)
    })
}

/// `GitAdapter._run` whose origin reads as hosted on GitHub, while it fetches from a path.
unsafe extern "C" fn origin(original: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let words = args.tuple_at(1)?;
        if words.decode_json::<Value>()? != json!(["remote", "get-url", "origin"]) {
            return original.forward_keywords(&args, kwargs);
        }
        let repo = py
            .module("builtins")?
            .method("str", &[&args.tuple_at(0)?])?;
        if !py.decode(&repo)?.ends_with("alpha") {
            return original.forward_keywords(&args, kwargs);
        }
        completed(py, &words, &py.text(HOSTED)?).map(Some)
    })
}

/// `GitAdapter._run` that cannot list the fetched pull refs.
unsafe extern "C" fn refless(original: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(original, args, |_, original, args| {
        let words: Value = args.tuple_at(1)?.decode_json()?;
        if words[0] == "for-each-ref" && words[2] == "refs/keeper/pull" {
            return Err("the pull refs timed out".into());
        }
        original.forward_keywords(&args, kwargs)
    })
}

static REFLESS: MethodDef = keywords(c"refless_git_run", refless);

/// `GitAdapter.ref_commit` that cannot read a ref of the first repository.
unsafe extern "C" fn unreadable(original: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let repo = py
            .module("builtins")?
            .method("str", &[&args.tuple_at(0)?])?;
        if py.decode(&repo)?.ends_with("alpha") {
            return Err("cannot read the ref".into());
        }
        original.forward_keywords(&args, kwargs)
    })
}

static UNREADABLE: MethodDef = keywords(c"unreadable_ref_commit", unreadable);

fn completed<'py>(
    py: &'py Python,
    command: &Object<'py>,
    stdout: &Object<'py>,
) -> super::super::Result<Object<'py>> {
    py.module("subprocess")?.method(
        "CompletedProcess",
        &[command, &py.int(0)?, stdout, &py.text("")?],
    )
}

fn git(repo: &Path, args: &[&str]) -> String {
    let output = git_test_support::command(repo).args(args).output().unwrap();
    assert!(output.status.success(), "{args:?} {output:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn commit(repo: &Path, file: &str, trailer: Option<&str>) -> String {
    std::fs::write(repo.join(file), file).unwrap();
    git(repo, &["add", "-A"]);
    let body = trailer.map_or_else(String::new, |key| format!("Plan-Item: {key}"));
    git(repo, &["commit", "-qm", file, "-m", &body]);
    git(repo, &["rev-parse", "HEAD"])
}

/// Merge one commit that delivers `key` into main.
fn land(repo: &Path, key: &str, number: u32) {
    git(repo, &["checkout", "-qb", "work"]);
    commit(repo, &format!("delivery-{number}.rs"), Some(key));
    git(repo, &["checkout", "-q", "main"]);
    let subject = format!("Merge pull request #{number} from demo/work");
    git(repo, &["merge", "--no-ff", "-qm", &subject, "work"]);
    git(repo, &["branch", "-qD", "work"]);
}

fn row(key: &str) -> Value {
    let (project, _) = key.split_once(':').unwrap();
    json!({"key":key, "project":project, "state":"open", "epoch":1, "kind":"lane",
        "review_tier":"none", "note":"no deploy needed: fixture"})
}

fn keys(rows: &Value) -> Vec<&str> {
    let mut keys: Vec<&str> = rows
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["key"].as_str().unwrap())
        .collect();
    keys.sort_unstable();
    keys
}

#[test]
fn a_lagging_or_unread_pull_ref_stops_only_the_items_that_landed_there() {
    let Some(py) = interpreter_with(
        module_path!(),
        "a_lagging_or_unread_pull_ref_stops_only_the_items_that_landed_there",
        |child| {
            let policy = crate::test_python::cargo_binary("plangraph")
                .expect("build the checkout's plangraph binary for the Keeper close fixture");
            child.env("PG_KEEPER_POLICY_BIN", std::path::absolute(policy).unwrap());
        },
    ) else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let (remote, alpha, peer) = (
        dir.path().join("remote.git"),
        dir.path().join("alpha"),
        dir.path().join("peer"),
    );
    for repo in [&alpha, &peer] {
        std::fs::create_dir(repo).unwrap();
        git(repo, &["init", "-qb", "main"]);
        commit(repo, "base", None);
    }
    land(&peer, "peer:PEERITEM", 3);
    git(
        dir.path(),
        &["init", "-q", "--bare", remote.to_str().unwrap()],
    );
    git(
        &alpha,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    land(&alpha, "demo:LANDED", 4);
    git(&alpha, &["checkout", "-qb", "topic"]);
    let behind = commit(&alpha, "first", None);
    let head = commit(&alpha, "second", None);
    git(&alpha, &["push", "-q", "origin", "main", "topic"]);
    git(&remote, &["update-ref", "refs/pull/191/head", &behind]);
    git(&alpha, &["checkout", "-q", "main"]);

    let listing =
        |head: &str| json!([{"number":191, "headRefOid":head, "headRefName":"topic"}]).to_string();
    let lost = "f".repeat(40);
    let subprocess = py.module("subprocess").unwrap();
    let state = py.module("builtins").unwrap().attr("list").unwrap();
    let state = state.call(&[], &[]).unwrap();
    for value in [
        subprocess.attr("run").unwrap(),
        py.text(&listing(&lost)).unwrap(),
    ] {
        state.method("append", &[&value]).unwrap();
    }
    subprocess
        .set("run", &py.scoped_callable(&FORGE, &state).unwrap())
        .unwrap();
    let repos = json!({"demo":{"path":alpha}, "peer":{"path":peer}});
    let harness = Harness::new(&py, &peer, &repos, false);
    let run = harness.git.attr("_run").unwrap();
    harness
        .git
        .set("_run", &py.scoped_callable(&ORIGIN, &run).unwrap())
        .unwrap();
    let mock = py.module("unittest.mock").unwrap().attr("Mock").unwrap();
    harness
        .store
        .set("_snapshot_landing_decisions", &mock.call(&[], &[]).unwrap())
        .unwrap();
    let items = [row("demo:LANDED"), row("peer:PEERITEM")];

    let report = harness.pass_scanned(&items, false);
    let reason = format!(
        "PR head commit unavailable: PR #191 listed head {lost}, refs/pull/191/head {behind}"
    );
    assert_eq!(report["scan_errors"], json!({"demo":reason}), "{report}");
    assert_eq!(keys(&report["would_close"]), ["peer:PEERITEM"], "{report}");
    assert_eq!(keys(&report["listed"]), ["demo:LANDED"], "{report}");
    assert_eq!(
        report["listed"][0]["reason"],
        format!("evidence_unverified: {reason}: demo"),
        "{report}"
    );

    let run = harness.git.attr("_run").unwrap();
    harness
        .git
        .set("_run", &py.scoped_callable(&REFLESS, &run).unwrap())
        .unwrap();
    let report = harness.pass_scanned(&items, false);
    assert_eq!(
        report["scan_errors"],
        json!({"demo":"PR head commit unavailable"}),
        "{report}"
    );
    assert_eq!(keys(&report["would_close"]), ["peer:PEERITEM"], "{report}");
    harness.git.set("_run", &run).unwrap();

    let ref_commit = harness.git.attr("ref_commit").unwrap();
    harness
        .git
        .set(
            "ref_commit",
            &py.scoped_callable(&UNREADABLE, &ref_commit).unwrap(),
        )
        .unwrap();
    let report = harness.pass_scanned(&items, false);
    assert_eq!(report["scan_errors"], json!({"demo":reason}), "{report}");
    assert_eq!(keys(&report["would_close"]), [""; 0], "{report}");
    assert_eq!(
        keys(&report["listed"]),
        ["demo:LANDED", "peer:PEERITEM"],
        "{report}"
    );
    for row in report["listed"].as_array().unwrap() {
        assert_eq!(
            row["reason"],
            format!("evidence_unverified: {reason}: demo"),
            "{report}"
        );
    }
    harness.git.set("ref_commit", &ref_commit).unwrap();

    state
        .method(
            "__setitem__",
            &[&py.int(1).unwrap(), &py.text(&listing(&head)).unwrap()],
        )
        .unwrap();
    super::reuse::expire();
    let report = harness.pass_scanned(&items, false);
    assert_eq!(report["scan_errors"], json!({}), "{report}");
    assert_eq!(
        keys(&report["would_close"]),
        ["demo:LANDED", "peer:PEERITEM"],
        "{report}"
    );

    harness.pass_scanned(&items, false);
    let warmed = harness.store.attr("_warmed").unwrap();
    let index = warmed
        .method("__getitem__", &[&py.text("demo").unwrap()])
        .unwrap();
    assert!(index
        .method("__getitem__", &[&py.text("prs_unverified").unwrap()])
        .unwrap()
        .truth()
        .unwrap());

    state
        .method(
            "__setitem__",
            &[&py.int(1).unwrap(), &py.text("[]").unwrap()],
        )
        .unwrap();
    super::reuse::expire();
    let before = LIST_READS.load(std::sync::atomic::Ordering::Relaxed);
    harness.pass_scanned(&items, false);
    land(&alpha, "demo:SECOND", 8);
    git(&alpha, &["push", "-q", "origin", "main"]);
    let second = harness.pass_scanned(&[row("demo:SECOND")], false);
    assert_eq!(keys(&second["would_close"]), ["demo:SECOND"], "{second}");
    assert_eq!(
        LIST_READS.load(std::sync::atomic::Ordering::Relaxed),
        before + 1
    );
}
