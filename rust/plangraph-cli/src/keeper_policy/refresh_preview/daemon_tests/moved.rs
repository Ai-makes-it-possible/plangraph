/// A commit that is made but not yet on the default branch of `repo`.
fn unpushed(repo: &Path) -> String {
    git(
        repo,
        &["commit-tree", "HEAD^{tree}", "-p", "HEAD", "-m", "pushed"],
    )
}

/// Move the default branch while the pages of the next pass apply.
fn push_during_pages(fixture: &Fixture<'_>) {
    let py = fixture.py;
    let pushed = py.text(&unpushed(fixture._root.path())).unwrap();
    fixture
        .namespace
        .method("__setitem__", &[&py.text("pushed").unwrap(), &pushed])
        .unwrap();
    let script = r#"
import subprocess
_page = store.close_merged_auto
def _moving(*args, **kwargs):
    result = _page(*args, **kwargs)
    subprocess.run(["git", "-C", str(root), "update-ref", "refs/heads/main", pushed], check=True)
    return result
store.close_merged_auto = _moving
"#;
    py.module("builtins")
        .unwrap()
        .method("exec", &[&py.text(script).unwrap(), &fixture.namespace])
        .unwrap();
}

/// A branch that moves while the pages apply fails no pass; only its own cursor waits.
#[test]
fn a_branch_that_moves_during_the_pages_fails_no_pass() {
    let Some(py) = test_interpreter(
        module_path!(),
        "a_branch_that_moves_during_the_pages_fails_no_pass",
    ) else {
        return;
    };
    let fixture = Fixture::new(&py, true);
    commit(fixture.peer.path(), "peer tip");
    let peer_tip = git(fixture.peer.path(), &["rev-parse", "HEAD"]);
    fixture.warm(&json!({
        "demo":{"target":fixture.tip, "commits":{}},
        "peer":{"target":peer_tip, "commits":{}},
    }));
    push_during_pages(&fixture);
    let report = fixture.pass();
    assert_eq!(report["scan"], "ready", "{report}");
    assert_eq!(
        report["closed"],
        json!(["demo:NEW", "demo:WAIT"]),
        "{report}"
    );
    assert_eq!(
        report["scan_errors"],
        json!({"demo":"merge_index_tip_changed"}),
        "{report}"
    );
    let ledger = fixture.ledger();
    assert!(!ledger.repositories().contains_key("demo"), "{report}");
    assert_eq!(ledger.repositories()["peer"].tip, peer_tip);
}

/// A full rebuild whose branch moved settles no cursor for it and does not fail.
#[test]
fn a_full_rebuild_skips_the_branch_that_moved() {
    let Some(py) = test_interpreter(
        module_path!(),
        "a_full_rebuild_skips_the_branch_that_moved",
    ) else {
        return;
    };
    let fixture = Fixture::new(&py, false);
    fixture.no_pending_pages();
    push_during_pages(&fixture);
    let report = fixture.pass_request(&json!({"apply":true, "full":true}));
    assert_eq!(report["scan"], "ready", "{report}");
    assert_eq!(
        report["scan_errors"],
        json!({"demo":"merge_index_tip_changed"}),
        "{report}"
    );
    assert!(!fixture.ledger().repositories().contains_key("demo"));
}

/// A push between the fetch and the index leaves that repository to the next pass, by name.
#[test]
fn a_branch_that_moved_before_the_check_is_named() {
    let Some(py) = test_interpreter(module_path!(), "a_branch_that_moved_before_the_check_is_named")
    else {
        return;
    };
    let fixture = Fixture::new(&py, false);
    commit(fixture._root.path(), "pushed after the index");
    fixture.no_pending_pages();
    let report = fixture.pass();
    assert_eq!(report["scan"], "ready", "{report}");
    assert_eq!(
        report["scan_errors"],
        json!({"demo":"merge_index_tip_changed"}),
        "{report}"
    );
    assert_eq!(report["closed"], json!([]), "{report}");
    assert!(!fixture.ledger().repositories().contains_key("demo"));
}
