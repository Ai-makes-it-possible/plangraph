//! Drive the scheduled close pass, its preview and its apply, over real fixture merges.
use super::{daemon_pages, Object, Python, Session};
use crate::keeper_policy::refresh_preview::{
    daemon::test_support::interpreter_with, python::merged_open,
};
use fixture::{fixture, home, item, keys, land, registry, Pass};
use serde_json::{json, Value};
use std::fs;

mod evidence;
mod fixture;
mod moved;

/// Merged items close with no decision row; a missing deployment is one recorded duty.
#[test]
fn scheduled_pass_closes_merged_items_and_records_the_deployment_as_a_duty() {
    let Some(py) = interpreter_with(
        module_path!(),
        "scheduled_pass_closes_merged_items_and_records_the_deployment_as_a_duty",
        |child| {
            let root = home(child);
            let hosts = root.path().join("hosts.json");
            registry(&hosts);
            child.env("PG_LANDING_HOSTS", hosts);
            root
        },
    ) else {
        return;
    };
    let repo = tempfile::tempdir().unwrap();
    fixture(
        repo.path(),
        &[
            (
                "deploy/systemd/fixture.service",
                "Plan-Item: plangraph:OPEN",
            ),
            ("src/claimed.rs", "Plan-Item: plangraph:CLAIMED"),
            ("src/review.rs", "Plan-Item: plangraph:REVIEW"),
            ("src/part.rs", "Plan-Item-Part: plangraph:PARTIAL"),
            ("src/secret.rs", "Plan-Item: plangraph:SECRET"),
        ],
    );
    let mut secret = item("SECRET", "in_review");
    secret["sensitive"] = json!(true);
    let pass = Pass::new(
        &py,
        repo.path(),
        vec![
            item("CLAIMED", "claimed"),
            item("OPEN", "open"),
            item("PARTIAL", "open"),
            item("REVIEW", "in_review"),
            secret,
        ],
    );
    let closing = ["plangraph:CLAIMED", "plangraph:OPEN", "plangraph:REVIEW"];

    let preview = pass.preview();
    assert_eq!(keys(&preview, "would_close"), closing, "{preview}");
    assert!(pass.landed().is_empty());
    assert_eq!(pass.writes(), Vec::<String>::new());

    let applied = pass.apply();
    assert_eq!(keys(&applied, "closed"), closing, "{applied}");
    for report in [&preview, &applied] {
        assert_eq!(keys(report, "listed"), ["plangraph:SECRET"], "{report}");
        assert_eq!(keys(report, "parts"), ["plangraph:PARTIAL"], "{report}");
        assert!(report["listed"][0]["reason"]
            .as_str()
            .unwrap()
            .contains("sensitive_card_needs_router_close"));
    }
    assert_eq!(
        pass.landed(),
        closing.map(|key| (key.to_owned(), json!({"release":true})))
    );
    let recorded = pass.recorded();
    assert_eq!(
        recorded
            .iter()
            .map(|row| row.0.as_str())
            .collect::<Vec<_>>(),
        closing
    );
    let duties = recorded
        .iter()
        .flat_map(|(key, duties)| duties.as_array().unwrap().iter().map(move |_| key.as_str()))
        .collect::<Vec<_>>();
    assert_eq!(duties, ["plangraph:OPEN"], "{recorded:?}");
}

/// A dependency that is not done holds its item, in the preview as in the apply.
#[test]
fn scheduled_pass_refuses_an_item_with_an_open_dependency() {
    let Some(py) = interpreter_with(
        module_path!(),
        "scheduled_pass_refuses_an_item_with_an_open_dependency",
        home,
    ) else {
        return;
    };
    let repo = tempfile::tempdir().unwrap();
    fixture(
        repo.path(),
        &[
            ("src/first.rs", "Plan-Item: plangraph:FIRST"),
            ("src/second.rs", "Plan-Item: plangraph:SECOND"),
            ("src/waits.rs", "Plan-Item: plangraph:WAITS"),
            ("src/orphan.rs", "Plan-Item: plangraph:ORPHAN"),
            ("src/after.rs", "Plan-Item: plangraph:AFTER"),
        ],
    );
    let depends = |name: &str, on: &str| {
        let mut row = item(name, "open");
        row["depends_on"] = json!([format!("plangraph:{on}")]);
        row
    };
    let mut pass = Pass::new(
        &py,
        repo.path(),
        vec![
            depends("AFTER", "SHIPPED"),
            item("FIRST", "open"),
            item("NEVER", "claimed"),
            depends("ORPHAN", "UNKNOWN"),
            depends("SECOND", "FIRST"),
            item("SHIPPED", "done"),
            depends("WAITS", "NEVER"),
        ],
    );
    // The done dependency is a stored row, not a close candidate.
    let done = pass.items.remove(5);
    pass.define(&done);
    let closing = ["plangraph:AFTER", "plangraph:FIRST", "plangraph:SECOND"];
    let waiting = ["plangraph:ORPHAN", "plangraph:WAITS"];
    let check = |report: &Value, field: &str| {
        assert_eq!(keys(report, field), closing, "{report}");
        assert_eq!(keys(report, "listed"), waiting, "{report}");
        for row in report["listed"].as_array().unwrap() {
            let reason = row["reason"].as_str().unwrap();
            assert!(
                reason.starts_with("evidence_unverified: open_dependency: "),
                "{report}"
            );
        }
    };
    check(&pass.preview(), "would_close");
    assert!(pass.landed().is_empty());
    check(&pass.apply(), "closed");

    // A later page of one pass sees what an earlier page closed, before the reader does.
    let (first, second) = (item("FIRST", "open"), depends("SECOND", "FIRST"));
    for apply in [false, true] {
        let bundle = py.dict().unwrap();
        let mut report = Value::Null;
        for (row, after) in [(&first, None), (&second, Some("plangraph:FIRST"))] {
            pass.items = vec![row.clone()];
            report = if apply {
                pass.apply_page(&bundle, after)
            } else {
                pass.preview_page(&bundle, after)
            };
        }
        let field = if apply { "closed" } else { "would_close" };
        assert_eq!(keys(&report, field), ["plangraph:SECOND"], "{report}");
    }
}

/// The owner's marker stops the scheduled apply, as a whole request and at each write; the
/// preview still lists what the apply would close.
#[test]
fn scheduled_pass_apply_is_held_by_the_marker() {
    let Some(py) = interpreter_with(
        module_path!(),
        "scheduled_pass_apply_is_held_by_the_marker",
        |child| {
            let root = home(child);
            let config = root.path().join(".config/plangraph");
            fs::create_dir_all(&config).unwrap();
            fs::write(config.join("merge-close.off"), "").unwrap();
            root
        },
    ) else {
        return;
    };
    let repo = tempfile::tempdir().unwrap();
    fixture(repo.path(), &[("src/open.rs", "Plan-Item: plangraph:OPEN")]);
    let pass = Pass::new(&py, repo.path(), vec![item("OPEN", "open")]);
    let server = pass.harness.server.owned();
    let timing = py.module("plangraph.keeper.timing").unwrap();
    server
        .set("lock", &timing.method("KeeperLock", &[]).unwrap())
        .unwrap();
    let settings = json!({
        "config":repo.path().join("keeper.json"), "cursor_state":repo.path().join("cursor.json")
    });
    let request: Value = super::control(
        &py,
        &server,
        &py.json(&settings).unwrap(),
        &py.json(&json!({"apply":true})).unwrap(),
    )
    .unwrap()
    .decode_json()
    .unwrap();
    assert!(
        request["reason"]
            .as_str()
            .is_some_and(|reason| reason.starts_with("merge_close_held: ")),
        "{request}"
    );
    assert_eq!(request["apply_started"], false, "{request}");

    server
        .set(
            "lock",
            &py.module("threading")
                .unwrap()
                .method("RLock", &[])
                .unwrap(),
        )
        .unwrap();
    assert_eq!(keys(&pass.preview(), "would_close"), ["plangraph:OPEN"]);
    let applied = pass.apply();
    assert!(pass.landed().is_empty(), "{applied}");
    assert!(
        applied["listed"][0]["reason"]
            .as_str()
            .unwrap()
            .contains("merge_close_held"),
        "{applied}"
    );
}

/// The watcher reads the repository the close reads, not an older landing elsewhere.
#[test]
fn watched_preview_reads_the_merge_repository_an_item_names() {
    let Some(py) = interpreter_with(
        module_path!(),
        "watched_preview_reads_the_merge_repository_an_item_names",
        home,
    ) else {
        return;
    };
    let (own, peer) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    fixture(own.path(), &[("src/old.rs", "Plan-Item: plangraph:OPEN")]);
    fixture(peer.path(), &[]);
    land(peer.path(), 7, "src/new.rs", "Plan-Item: plangraph:OPEN");
    let repos = json!({
        "plangraph":{"path":own.path(), "allow_plain_merge_landing":true},
        "peer":{"path":peer.path(), "allow_plain_merge_landing":true},
    });
    let mut named = item("OPEN", "open");
    named["note"] = json!("Merge-Repo: peer");
    let pass = Pass::over(&py, own.path(), &repos, vec![named]);
    pass.harness.warm(&pass.items);
    pass.warm_also("peer");
    let preview = json!({"would_close":[{"key":"plangraph:OPEN"}], "listed":[]});
    let reply = py.json(&preview).unwrap();
    merged_open::annotate(&py, &pass.harness.store, &reply).unwrap();
    let reply: Value = reply.decode_json().unwrap();
    assert_eq!(reply["merged_open_unread"], json!([]), "{reply}");
    assert_eq!(reply["merged_open"][0]["pr"], 7, "{reply}");
}

/// The watched preview says when each whole Plan-Item reached main, and through which request.
#[test]
fn watched_preview_lists_when_each_whole_plan_item_reached_main() {
    let Some(py) = interpreter_with(
        module_path!(),
        "watched_preview_lists_when_each_whole_plan_item_reached_main",
        home,
    ) else {
        return;
    };
    let repo = tempfile::tempdir().unwrap();
    fixture(
        repo.path(),
        &[
            // A merged spec alone delivers nothing, so it starts no clock.
            ("docs/specs/OPEN.md", "Plan-Item: plangraph:OPEN"),
            ("docs/specs/SPECCED.md", "Plan-Item: plangraph:SPECCED"),
            ("src/open.rs", "Plan-Item: plangraph:OPEN"),
            ("src/part.rs", "Plan-Item-Part: plangraph:PARTIAL"),
        ],
    );
    let items = ["OPEN", "PARTIAL", "SPECCED"].map(|name| item(name, "open"));
    let items = items.to_vec();
    let pass = Pass::new(&py, repo.path(), items);
    pass.harness.warm(&pass.items);
    let landed = pg_worker_core::git_test_support::command(repo.path())
        .args(["log", "--format=%cI", "--grep=pull request #3 "])
        .output()
        .unwrap();
    let landed = String::from_utf8(landed.stdout).unwrap();
    let annotate = || -> Value {
        let preview = json!({
            "would_close":[{"key":"plangraph:OPEN"}],
            "listed":[{"key":"plangraph:PARTIAL"}, {"key":"plangraph:SPECCED"}],
        });
        let reply = py.json(&preview).unwrap();
        merged_open::annotate(&py, &pass.harness.store, &reply).unwrap();
        reply.decode_json().unwrap()
    };

    let reply = annotate();
    assert_eq!(
        reply["merged_open"],
        json!([{"key":"plangraph:OPEN", "pr":3, "merged_at":landed.trim()}])
    );
    assert_eq!(reply["merged_open_unread"], json!([]));

    // A stale index answers nothing: the key is unread, never silently left out.
    let warmed = pass.harness.store.attr("_warmed").unwrap();
    let name = py.text("plangraph").unwrap();
    let index = warmed.method("__getitem__", &[&name]).unwrap();
    let stale = py.text("origin_stale").unwrap();
    let yes = py.module("builtins").unwrap().attr("True").unwrap();
    index.method("__setitem__", &[&stale, &yes]).unwrap();
    let reply = annotate();
    assert_eq!(reply["merged_open"], json!([]));
    assert_eq!(
        reply["merged_open_unread"],
        json!(["plangraph:OPEN", "plangraph:PARTIAL", "plangraph:SPECCED"])
    );
}
