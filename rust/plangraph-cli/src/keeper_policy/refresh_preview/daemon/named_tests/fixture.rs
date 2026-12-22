//! Exercise a named pass against real Git and the existing Store policy.
use super::{namespace, Object, Python, Value};
use serde_json::json;
use std::{fs, os::unix::fs::symlink};

/// Build two landings and record item reads, pending queries and writer transactions.
pub(super) fn exercise_valid_pass<'py>(
    py: &'py Python,
    server: &Object<'py>,
    handler: &Object<'py>,
    root: &std::path::Path,
) {
    let git = |args: &[&str]| {
        let out = pg_worker_core::git_test_support::command(root)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-qb", "main"]);
    git(&["commit", "--allow-empty", "-qm", "base"]);
    for (number, branch, paths) in [
        (
            1,
            "delivered",
            &[("A", "src/a.rs"), ("NEIGHBOR", "src/neighbor.rs")][..],
        ),
        (2, "spec", &[("S", "docs/specs/s.md")][..]),
    ] {
        git(&["checkout", "-qb", branch]);
        for (key, path) in paths {
            let file = root.join(path);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, "fixture\n").unwrap();
            git(&["add", path]);
            git(&["commit", "-qm", &format!("work\n\nPlan-Item: demo:{key}")]);
        }
        git(&["checkout", "-q", "main"]);
        git(&[
            "merge",
            "--no-ff",
            "-qm",
            &format!("Merge pull request #{number} from fixture/{branch}"),
            branch,
        ]);
    }
    let tip = git(&["rev-parse", "HEAD"]);
    let adapter = py
        .module("plangraph.keeper.evidence_git")
        .unwrap()
        .method("GitAdapter", &[&py.json(&json!({"demo": root})).unwrap()])
        .unwrap();
    let mocks = py.module("unittest.mock").unwrap();
    let mock = |value: &Object<'py>| {
        mocks
            .attr("Mock")
            .unwrap()
            .call(&[], &[("return_value", value)])
            .unwrap()
    };
    let builtins = py.module("builtins").unwrap();
    let none = builtins.attr("None").unwrap();
    let writer_conn = mock(&none);
    writer_conn.set("execute", &mock(&none)).unwrap();
    writer_conn
        .set("lost", &builtins.attr("False").unwrap())
        .unwrap();
    let reader_conn = mock(&none);
    let cursor = namespace(py);
    cursor
        .set("fetchone", &py.select_page(&none).unwrap())
        .unwrap();
    let pending = mock(&cursor);
    reader_conn.set("execute", &pending).unwrap();
    let ctx = py.dict().unwrap();
    ctx.method("__setitem__", &[&py.text("git").unwrap(), &adapter])
        .unwrap();
    let decisions = root.join("decisions.md");
    fs::write(
        &decisions,
        "| D-42 | fixture | Closes: demo:A demo:S demo:MISSING demo:FINISHED |\n",
    )
    .unwrap();
    let decisions = py
        .module("plangraph.keeper.evidence_decisions")
        .unwrap()
        .method(
            "DecisionsAdapter",
            &[&py.text(decisions.to_str().unwrap()).unwrap()],
        )
        .unwrap();
    ctx.method("__setitem__", &[&py.text("decisions").unwrap(), &decisions])
        .unwrap();
    let store = py
        .module("plangraph.keeper.store")
        .unwrap()
        .attr("Store")
        .unwrap()
        .call(&[&writer_conn], &[("ctx", &ctx)])
        .unwrap();
    let row = |key, state| {
        json!({"key":key, "state":state, "kind":"lane", "project":"demo",
        "epoch":1,"review_tier":"none","note":"no deploy needed: fixture"})
    };
    let rows = py.json(&json!({
        "demo:A":row("demo:A","open"), "demo:S":row("demo:S","open"),
        "demo:FINISHED":row("demo:FINISHED","done"), "demo:NEIGHBOR":row("demo:NEIGHBOR","open"),
    })).unwrap();
    let item_reads = mocks
        .attr("Mock")
        .unwrap()
        .call(&[], &[("side_effect", &rows.attr("get").unwrap())])
        .unwrap();
    let warm = mock(&none);
    store.set("_landing_decisions", &none).unwrap();
    let writes = mock(&py.json(&json!({"state":"done"})).unwrap());
    for (name, method) in [
        ("_item", item_reads.owned()),
        ("_check_principal", mock(&none)),
        ("_assert_unlocked", mock(&none)),
        ("_audit", mock(&none)),
        ("_evidence", mock(&py.json(&json!([])).unwrap())),
        ("_landing_floor", mock(&none)),
        ("_live_status", mock(&none)),
        (
            "_landing_evidence",
            mock(&py.json(&json!({"flags":{}})).unwrap()),
        ),
        (
            "_auto_deploy_scan",
            mock(&py.json(&json!([[tip, [], []], []])).unwrap()),
        ),
        (
            "_deploy_scan_current",
            mock(&builtins.attr("True").unwrap()),
        ),
        (
            "_card_requires_non_anthropic_seats",
            mock(&builtins.attr("False").unwrap()),
        ),
        (
            "_refresh_merged_default_ref",
            mock(&builtins.attr("True").unwrap()),
        ),
        ("_snapshot_landing_decisions", warm.owned()),
        ("_land_merged", writes.owned()),
    ] {
        store.set(name, &method).unwrap();
    }
    let managers = builtins.method("list", &[]).unwrap();
    for _ in 0..9 {
        let view = py
            .module("copy")
            .unwrap()
            .method("copy", &[&store])
            .unwrap();
        view.set("conn", &reader_conn).unwrap();
        let manager = py
            .module("contextlib")
            .unwrap()
            .method("nullcontext", &[&view])
            .unwrap();
        managers.method("append", &[&manager]).unwrap();
    }
    let reader = mocks
        .attr("Mock")
        .unwrap()
        .call(&[], &[("side_effect", &managers)])
        .unwrap();
    let principal = py
        .module("plangraph.keeper.auth")
        .unwrap()
        .method(
            "Principal",
            &[
                &py.text("system").unwrap(),
                &py.text("system").unwrap(),
                &py.json(&json!([])).unwrap(),
                &none,
            ],
        )
        .unwrap();
    let snapshots = namespace(py);
    snapshots.set("mark", &mock(&none)).unwrap();
    server.set("store", &store).unwrap();
    server.set("read_store", &reader).unwrap();
    server.set("snapshot_writer", &snapshots).unwrap();
    server.set("system", &principal).unwrap();
    let lock = py
        .module("plangraph.keeper.timing")
        .unwrap()
        .method("KeeperLock", &[])
        .unwrap();
    server.set("lock", &lock).unwrap();
    let request = |apply, decision, keys| -> Value {
        let body = py
            .json(&json!({"refresh":{"keys":keys,"apply":apply,"decision":decision}}))
            .unwrap();
        handler
            .method(
                "_write",
                &[&py.text("close_merged_auto").unwrap(), &body, &principal],
            )
            .unwrap()
            .decode_json()
            .unwrap()
    };
    let keys = ["demo:MISSING", "demo:A", "demo:FINISHED", "demo:S"];
    let marker = root.join(".config/plangraph/merge-close.off");
    fs::create_dir_all(marker.parent().unwrap()).unwrap();
    symlink("absent", &marker).unwrap();
    for apply in [false, true] {
        let malformed = request(apply, Some("42"), &keys[..]);
        assert_eq!(malformed["scan"], "failed");
        assert_eq!(
            malformed["reason"],
            "named close decision must match D-[0-9]+"
        );
        assert_eq!(request(apply, None, &keys[..])["scan"], "failed");
        assert_eq!(
            request(apply, Some("D-42"), &["demo:A", "demo:NEIGHBOR"])["scan"],
            "failed"
        );
    }
    item_reads.method("assert_not_called", &[]).unwrap();
    let preview = request(false, Some("D-42"), &keys);
    assert_eq!(
        preview["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| (
                row["key"].as_str().unwrap(),
                row["action"].as_str().unwrap()
            ))
            .collect::<Vec<_>>(),
        [
            ("demo:MISSING", "refused"),
            ("demo:A", "would-close"),
            ("demo:FINISHED", "refused"),
            ("demo:S", "refused")
        ],
        "{preview}"
    );
    assert_eq!(
        preview["rows"][3]["reason"],
        "evidence_unverified: spec_only_landing"
    );
    writes.method("assert_not_called", &[]).unwrap();
    pending.method("assert_not_called", &[]).unwrap();
    let applied = request(true, Some("D-42"), &keys);
    assert_eq!(applied["rows"][1]["action"], "closed", "{applied}");
    assert_eq!(applied["rows"][1]["prs"][0]["pr"], 1);
    assert_eq!(applied["rows"][3]["reason"], preview["rows"][3]["reason"]);
    writes.method("assert_called_once", &[]).unwrap();
    assert_eq!(
        snapshots
            .attr("mark")
            .unwrap()
            .attr("call_count")
            .unwrap()
            .decode_json::<u64>()
            .unwrap(),
        1
    );
    assert_eq!(
        mock_arguments(&warm),
        vec![
            json!([[["demo:A", "demo"], ["demo:S", "demo"]]]),
            json!([[["demo:A", "demo"], ["demo:S", "demo"]]])
        ]
    );
    let queries = mock_arguments(&pending);
    assert_eq!(queries.len(), 2);
    assert_eq!(
        queries.iter().map(|args| &args[1][0]).collect::<Vec<_>>(),
        ["demo:A", "demo:S"]
    );
    assert!(mock_arguments(&item_reads)
        .iter()
        .all(|args| keys.contains(&args[0].as_str().unwrap())));
    assert_eq!(
        mock_arguments(&writer_conn.attr("execute").unwrap()),
        [json!(["BEGIN IMMEDIATE"]), json!(["COMMIT"])]
    );
    rows.method(
        "__setitem__",
        &[
            &py.text("demo:A").unwrap(),
            &py.json(&row("demo:A", "done")).unwrap(),
        ],
    )
    .unwrap();
    assert_eq!(
        request(true, Some("D-42"), &["demo:A"])["rows"][0]["reason"],
        "ineligible"
    );
    writes.method("assert_called_once", &[]).unwrap();
    assert!(marker.symlink_metadata().is_ok());
}

/// Read a mock's recorded positional calls without formatting fixture internals.
fn mock_arguments(mock: &Object<'_>) -> Vec<Value> {
    let calls: Vec<(Value, Value)> = mock.attr("call_args_list").unwrap().decode_json().unwrap();
    calls.into_iter().map(|(args, _)| args).collect()
}
