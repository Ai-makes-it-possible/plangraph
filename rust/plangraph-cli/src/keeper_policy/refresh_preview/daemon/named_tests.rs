//! Exercise the named pass through the installed Keeper control.
mod deploy_scope;
mod fixture;
use super::{named, test_support::interpreter_for, Object, Python};
use serde_json::{json, Value};
use std::{fs, os::unix::fs::symlink};

/// Missing and dangling markers and strict decision scope use Keeper's real adapter.
#[test]
fn named_close_hold_requires_authority_for_exact_scope() {
    let Some(py) = interpreter_for(
        module_path!(),
        "named_close_hold_requires_authority_for_exact_scope",
    ) else {
        return;
    };
    let home = tempfile::tempdir().unwrap();
    let marker = home.path().join(".config/plangraph/merge-close.off");
    let decisions = home.path().join("decisions.md");
    fs::write(
        &decisions,
        "| D-41 | fixture | Closes: demo:A |\n| D-42 | fixture | Closes: demo:A demo:B |\n| D-43 | fixture | Closes: demo:C |\n| D-44 | fixture | withdraws D-40 and D-41 |\n",
    )
    .unwrap();
    let adapter = py
        .module("plangraph.keeper.evidence_decisions")
        .unwrap()
        .method(
            "DecisionsAdapter",
            &[&py.text(decisions.to_str().unwrap()).unwrap()],
        )
        .unwrap();
    let store = namespace(&py);
    store
        .set("_adapter", &py.select_page(&adapter).unwrap())
        .unwrap();
    let verify = |keys: &[&str], decision| {
        named::authorize_at(
            &py,
            &store,
            home.path(),
            &keys.iter().map(|key| (*key).to_owned()).collect::<Vec<_>>(),
            decision,
        )
    };
    assert!(verify(&["demo:A"], None).is_ok());
    assert_eq!(
        verify(&["demo:A"], Some("D-99")).unwrap_err(),
        "merge_close_decision_unrecorded"
    );
    assert_eq!(
        verify(&["demo:A"], Some("D-43")).unwrap_err(),
        "merge_close_decision_scope_mismatch: demo:A"
    );
    assert_eq!(
        verify(&["demo:A"], Some("D-41")).unwrap_err(),
        "merge_close_decision_superseded"
    );
    fs::create_dir_all(marker.parent().unwrap()).unwrap();
    symlink("absent", &marker).unwrap();
    for (keys, decision, expected) in [
        (&["demo:A"][..], None, "merge_close_held"),
        (
            &["demo:A"],
            Some("42"),
            "named close decision must match D-[0-9]+",
        ),
        (&["demo:A"], Some("D-99"), "merge_close_decision_unrecorded"),
        (
            &["demo:A"],
            Some("D-43"),
            "merge_close_decision_scope_mismatch",
        ),
        (
            &["demo:A", "demo:C"],
            Some("D-42"),
            "merge_close_decision_scope_mismatch",
        ),
    ] {
        assert!(verify(keys, decision).unwrap_err().contains(expected));
    }
    assert!(verify(&["demo:B", "demo:A"], Some("D-42")).is_ok());
    assert!(verify(&["demo:B"], Some("D-42")).is_ok());
    fs::write(
        &decisions,
        "| D-42 | fixture | Closes: demo:A |\n~~~\n```\n| D-44 | fixture | Withdraws D-42 |\n~~~\n",
    )
    .unwrap();
    assert_eq!(
        verify(&["demo:A"], Some("D-42")).unwrap_err(),
        "merge_close_decision_superseded"
    );
    fs::write(
        &decisions,
        "~~~\n```\n~~~\n| D-42 | fixture | Closes: demo:A |\n",
    )
    .unwrap();
    assert_eq!(
        verify(&["demo:A"], Some("D-42")).unwrap_err(),
        "merge_close_decision_unrecorded"
    );
    assert!(marker.symlink_metadata().is_ok());
    fs::remove_file(decisions).unwrap();
    assert!(verify(&["demo:A"], Some("D-42"))
        .unwrap_err()
        .contains("decisions_unavailable"));
    fs::remove_file(&marker).unwrap();
    fs::remove_dir(marker.parent().unwrap()).unwrap();
    fs::write(marker.parent().unwrap(), "").unwrap();
    assert_eq!(
        verify(&["demo:A"], Some("D-42")).unwrap_err(),
        "merge_close_hold_unreadable"
    );
}

/// Create a private boundary double for the embedded interpreter.
fn namespace(py: &Python) -> Object<'_> {
    py.module("types")
        .unwrap()
        .method("SimpleNamespace", &[])
        .unwrap()
}

/// Reject malformed requests through the role-checked HTTP handler before any item read.
#[test]
fn named_close_scope_bounds_all_reads_and_writes() {
    let Some(py) = interpreter_for(
        module_path!(),
        "named_close_scope_bounds_all_reads_and_writes",
    ) else {
        return;
    };
    let server = namespace(&py);
    let store = namespace(&py);
    let builtins = py.module("builtins").unwrap();
    let none = builtins.attr("None").unwrap();
    let mock = py.module("unittest.mock").unwrap().attr("Mock").unwrap();
    let reader = mock.call(&[], &[]).unwrap();
    server.set("read_store", &reader).unwrap();
    store
        .set("_require_role", &py.select_page(&none).unwrap())
        .unwrap();
    server.set("store", &store).unwrap();
    let routes = py.module("plangraph.keeper.api_routes").unwrap();
    let refresh = routes.method("MergeRefresh", &[&server]).unwrap();
    server.set("merge_refresh", &refresh).unwrap();
    py.daemon_ready(&py.dict().unwrap())
        .unwrap()
        .call(&[&server], &[])
        .unwrap();
    let class = py
        .module("plangraph.keeper.api")
        .unwrap()
        .attr("KeeperHandler")
        .unwrap();
    let handler = builtins
        .attr("object")
        .unwrap()
        .method("__new__", &[&class])
        .unwrap();
    handler.set("server", &server).unwrap();
    for (invalid, reason) in [
        (
            json!({"keys":["demo:A"]}),
            "invalid named close request: keys and boolean apply are required",
        ),
        (
            json!({"keys":["demo:A"],"apply":0}),
            "invalid named close request: keys and boolean apply are required",
        ),
        (
            json!({"keys":[],"apply":false}),
            "named close requires qualified project:ITEM keys",
        ),
        (
            json!({"keys":["demo:A"],"apply":true,"decision":"42"}),
            "named close decision must match D-[0-9]+",
        ),
    ] {
        let report: Value = handler
            .method(
                "_write",
                &[
                    &py.text("close_merged_auto").unwrap(),
                    &py.json(&json!({"refresh":invalid})).unwrap(),
                    &none,
                ],
            )
            .unwrap()
            .decode_json()
            .unwrap();
        assert_eq!(report["scan"], "failed", "{report}");
        assert_eq!(report["reason"], reason, "{report}");
    }
    reader.method("assert_not_called", &[]).unwrap();
    let temp = tempfile::tempdir().unwrap();
    let home = py
        .module("pathlib")
        .unwrap()
        .method("Path", &[&py.text(temp.path().to_str().unwrap()).unwrap()])
        .unwrap();
    let patch = py
        .module("unittest.mock")
        .unwrap()
        .attr("patch")
        .unwrap()
        .method(
            "object",
            &[
                &py.module("pathlib").unwrap().attr("Path").unwrap(),
                &py.text("home").unwrap(),
                &py.select_page(&home).unwrap(),
            ],
        )
        .unwrap();
    py.with(&patch, |_| {
        let lock = py
            .module("plangraph.keeper.timing")?
            .method("KeeperLock", &[])?;
        server.set("lock", &lock)?;
        let request = py.json(&json!({"refresh":{"apply":true,"keys":["demo:A"]}}))?;
        let result: Value = handler
            .method("_write", &[&py.text("close_merged_auto")?, &request, &none])?
            .decode_json()?;
        assert_eq!(
            result["reason"],
            "named close requires committed transactional apply"
        );
        reader.method("assert_not_called", &[])?;
        fixture::exercise_valid_pass(&py, &server, &handler, temp.path());
        Ok(())
    })
    .unwrap();
}
