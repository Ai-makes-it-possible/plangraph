//! External question references and changes made while opening them.
use super::super::super::batch::{invoke, method};
use super::super::{MethodDef, Object, Raw};
use super::{complete, Fixture};
use crate::keeper_policy::refresh_preview::daemon::test_support::{
    interpreter_for, interpreter_with,
};
use serde_json::{json, Value};

#[test]
fn a_reference_must_open_and_a_live_reading_must_be_fresh() {
    let Some(py) = interpreter_for(
        module_path!(),
        "a_reference_must_open_and_a_live_reading_must_be_fresh",
    ) else {
        return;
    };
    let fixture = Fixture::bound(&py);
    let repo = repository(&fixture);
    configure_git(&fixture, &repo);
    let ask = |id: &str, reference: &str, live: &str| {
        let mut item = complete(id);
        item["description"] = json!(format!(
            "Why: ask.\nHow: pick.\n\nDecision parts:\nRef: {reference}\nNo default: The lamps stay dark until you choose.\n{live}"
        ));
        fixture.call("create_items", "router", &[json!([item])])
    };
    for (id, reference) in [
        ("I", "item:demo:MISSING"),
        ("D", "decision:D-99"),
        ("F", "doc:docs/absent.md"),
        ("P", "pr:999"),
        ("X", "a note on the desk"),
    ] {
        let message = ask(id, reference, "Live: no").unwrap_err();
        assert!(message.contains("reference:"), "{reference}: {message}");
    }
    for (id, reference) in [
        ("I2", "item:LAMPS"),
        ("D2", "D-1"),
        ("F2", "doc:docs/lamps.md"),
        ("P2", "#7"),
    ] {
        ask(id, reference, "Live: no").unwrap_or_else(|error| panic!("{reference}: {error}"));
    }
    let old = (chrono::Utc::now() - chrono::Duration::hours(25)).to_rfc3339();
    let fresh = (chrono::Utc::now() - chrono::Duration::hours(1)).to_rfc3339();
    for live in [
        format!("Live: read {old} the lamp log"),
        "Live: read today".into(),
    ] {
        let message = ask("OLD", "item:LAMPS", &live).unwrap_err();
        assert!(message.contains("live:"), "{message}");
    }
    ask(
        "NEW",
        "item:LAMPS",
        &format!("Live: read {fresh} the lamp log"),
    )
    .unwrap();
}

/// Run git in `repo` with a committer of its own.
fn git(repo: &str, args: &[&str]) {
    let status = std::process::Command::new("git")
        .arg("-C")
        .arg(repo)
        .args([
            "-c",
            "user.name=fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

/// A repository with one document and, on its remote, one pull request head.
pub(super) fn repository(fixture: &Fixture<'_>) -> String {
    let repo = fixture.root.path().join("repo");
    let origin = fixture.root.path().join("origin.git");
    std::fs::create_dir_all(repo.join("docs")).unwrap();
    std::fs::write(repo.join("docs/lamps.md"), "Lamps.\n").unwrap();
    let dir = repo.to_str().unwrap();
    git(dir, &["init", "-q", "-b", "main"]);
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-qm", "lamps"]);
    git(dir, &["init", "-q", "--bare", origin.to_str().unwrap()]);
    git(dir, &["remote", "add", "origin", origin.to_str().unwrap()]);
    git(
        dir,
        &["push", "-q", "origin", "main:main", "main:refs/pull/7/head"],
    );
    repo.to_str().unwrap().to_owned()
}

/// A question whose `Ref:` line is `reference`.
pub(super) fn referring(id: &str, reference: &str) -> Value {
    let mut item = complete(id);
    item["description"] = json!(format!(
        "Why: ask.\nHow: pick.\n\nDecision parts:\nRef: {reference}\nNo default: The lamps stay dark until you choose.\nLive: no"
    ));
    item
}

#[test]
fn a_dangling_choices_ref_is_not_rescued_by_a_ref_line() {
    let Some(py) = interpreter_for(
        module_path!(),
        "a_dangling_choices_ref_is_not_rescued_by_a_ref_line",
    ) else {
        return;
    };
    let fixture = Fixture::bound(&py);
    let mut item = referring("Q", "decision:D-1");
    item["choices"]["refs"] = json!(["decision:D-99"]);
    let message = fixture
        .call("create_items", "router", &[json!([item])])
        .unwrap_err();
    assert!(message.contains("reference:"), "{message}");
}

#[test]
fn a_document_removed_from_the_remote_branch_opens_nothing() {
    let Some(py) = interpreter_for(
        module_path!(),
        "a_document_removed_from_the_remote_branch_opens_nothing",
    ) else {
        return;
    };
    let fixture = Fixture::bound(&py);
    let repo = repository(&fixture);
    configure_git(&fixture, &repo);
    git(&repo, &["rm", "-q", "docs/lamps.md"]);
    git(&repo, &["commit", "-qm", "removed"]);
    git(&repo, &["push", "-q", "origin", "main:main"]);
    // The clone's own branch lags behind and still holds the file.
    git(&repo, &["reset", "-q", "--hard", "HEAD~1"]);
    let item = referring("Q", "doc:docs/lamps.md");
    let message = fixture
        .call("create_items", "router", &[json!([item])])
        .unwrap_err();
    assert!(message.contains("reference:"), "{message}");
}

static RENAME: MethodDef = method(c"test_rename_during_lookup", rename);

/// Stand in for the decisions log: while it is read, another writer retitles the question.
unsafe extern "C" fn rename(conn: Raw, _: Raw) -> Raw {
    invoke(conn, std::ptr::null_mut(), |py, conn, _| {
        let update = py.text("UPDATE items SET title='Other?' WHERE key='demo:Q'")?;
        conn.method("execute", &[&update])?;
        py.module("builtins")?.attr("True").map(Some)
    })
}

/// Replace the decisions log by one that changes `demo:Q` when it is asked.
fn rename_on_lookup<'py>(fixture: &Fixture<'py>) -> Object<'py> {
    let py = fixture.py;
    let adapter = py
        .module("types")
        .unwrap()
        .attr("SimpleNamespace")
        .unwrap()
        .call(&[], &[])
        .unwrap();
    let has = py.scoped_callable(&RENAME, &fixture.conn).unwrap();
    adapter.set("has", &has).unwrap();
    adapter
}

#[test]
fn an_edit_is_refused_when_the_question_changed_during_the_lookup() {
    let Some(py) = interpreter_for(
        module_path!(),
        "an_edit_is_refused_when_the_question_changed_during_the_lookup",
    ) else {
        return;
    };
    let fixture = Fixture::bound(&py);
    fixture
        .call(
            "create_items",
            "router",
            &[json!([referring("Q", "decision:D-1")])],
        )
        .unwrap();
    let ctx = fixture.store.attr("ctx").unwrap();
    ctx.set("decisions", &rename_on_lookup(&fixture)).unwrap();
    // A priority edit reads no reference, in a batch too.
    let priority = json!([{"op":"edit","key":"demo:Q","fields":{"priority":3}}]);
    fixture.call("apply_ops", "router", &[priority]).unwrap();
    assert_ne!(fixture.show("demo:Q")["title"], "Other?");
    // The edit also drops the `Live:` line: the other writer is reported before that.
    let incomplete = referring("Q", "D-1")["description"]
        .as_str()
        .unwrap()
        .replace("\nLive: no", "");
    let fields = json!({ "description": incomplete });
    let message = fixture
        .call("edit_definition", "router", &[json!("demo:Q"), fields])
        .unwrap_err();
    assert!(message.starts_with("conflict"), "{message}");
}

/// A `git` that cannot list or verify a ref, and waits on the remote longer than any request.
fn failing_git(child: &mut std::process::Command) -> tempfile::TempDir {
    let path = std::env::var_os("PATH").unwrap();
    let real = std::env::split_paths(&path)
        .map(|dir| dir.join("git"))
        .find(|git| git.is_file())
        .unwrap();
    let bin = tempfile::tempdir().unwrap();
    let script = format!(
        "#!/bin/sh\ncase \"$3\" in\nfor-each-ref|rev-parse) exit 1;;\nls-remote) exec sleep 30;;\nesac\nexec '{}' \"$@\"\n",
        real.display()
    );
    let git = bin.path().join("git");
    pg_worker_core::executable_test_support::write_executable(&git, script);
    let dirs = std::iter::once(bin.path().to_owned()).chain(std::env::split_paths(&path));
    child.env("PATH", std::env::join_paths(dirs).unwrap());
    bin
}

#[test]
fn a_git_that_fails_or_hangs_opens_nothing_and_says_so() {
    let Some(py) = interpreter_with(
        module_path!(),
        "a_git_that_fails_or_hangs_opens_nothing_and_says_so",
        failing_git,
    ) else {
        return;
    };
    let fixture = Fixture::bound(&py);
    let repo = repository(&fixture);
    configure_git(&fixture, &repo);
    // The local branch holds the file, but whether origin's does is not known.
    let item = referring("Q", "doc:docs/lamps.md");
    let message = fixture
        .call("create_items", "router", &[json!([item])])
        .unwrap_err();
    assert!(message.contains("reference:"), "{message}");
    // A batch reads before it writes; the writer still learns that the time ran out.
    let batch = json!([{"op":"create","item":referring("P", "pr:7")}]);
    let message = fixture.call("apply_ops", "router", &[batch]).unwrap_err();
    assert!(message.contains("ran out of time"), "{message}");
}

/// Point the Store at `repo` for every project.
pub(super) fn configure_git(fixture: &Fixture<'_>, repo: &str) {
    let py = fixture.py;
    let git = py
        .module("types")
        .unwrap()
        .attr("SimpleNamespace")
        .unwrap()
        .call(&[], &[])
        .unwrap();
    for (name, value) in [("repo_path", repo), ("repo_ref", "main")] {
        git.set(name, &py.select_page(&py.text(value).unwrap()).unwrap())
            .unwrap();
    }
    fixture.store.attr("ctx").unwrap().set("git", &git).unwrap();
}
