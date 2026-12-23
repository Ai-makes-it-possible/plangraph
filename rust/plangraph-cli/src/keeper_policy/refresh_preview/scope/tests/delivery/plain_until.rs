//! Close items on their own commits below plain merges made before a fixed commit.
use super::{harness::Harness, json, trailers::git, Python};
use crate::keeper_policy::refresh_preview::daemon::test_support::interpreter_for;
use serde_json::Value;
use std::{fs, path::Path};

/// Read one exact object name from the fixture repository.
fn rev(repo: &Path, name: &str) -> String {
    let output = pg_worker_core::git_test_support::command(repo)
        .args(["rev-parse", name])
        .output()
        .unwrap();
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// Commit one new file that names `key` in its own trailer.
fn work(repo: &Path, path: &str, key: &str) -> String {
    let file = repo.join(path);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, "delivery\n").unwrap();
    git(repo, &["add", path]);
    let message = format!("write {path}\n\nPlan-Item: demo:{key}");
    git(repo, &["commit", "-qm", &message]);
    rev(repo, "HEAD")
}

/// Merge a side branch holding `files` into main under `subject`, then delete the branch.
fn land(repo: &Path, subject: &str, files: &[(&str, &str)]) -> (String, Vec<String>) {
    git(repo, &["checkout", "-qb", "side"]);
    let commits = files
        .iter()
        .map(|(path, key)| work(repo, path, key))
        .collect();
    git(repo, &["checkout", "-q", "main"]);
    git(repo, &["merge", "--no-ff", "-qm", subject, "side"]);
    git(repo, &["branch", "-D", "side"]);
    (rev(repo, "HEAD"), commits)
}

/// An open lane item of the fixture project.
fn item(key: &str) -> Value {
    json!({
        "key":format!("demo:{key}"), "project":"demo", "state":"open", "epoch":1,
        "kind":"lane", "review_tier":"none", "note":"no deploy needed: fixture"
    })
}

/// The refusal of an item that stays open for `reason`.
fn refused(report: &Value, key: &str, reason: &str) {
    assert_eq!(report["would_close"], json!([]), "{report}");
    assert_eq!(
        report["listed"][0]["key"],
        format!("demo:{key}"),
        "{report}"
    );
    assert!(
        report["listed"][0]["reason"]
            .as_str()
            .unwrap()
            .contains(reason),
        "{reason}: {report}"
    );
}

#[test]
fn plain_merges_before_the_fixed_commit_land_commit_trailers() {
    let Some(py) = interpreter_for(
        module_path!(),
        "plain_merges_before_the_fixed_commit_land_commit_trailers",
    ) else {
        return;
    };
    exercise(&py);
}

/// Drive every case of the rule through the installed close pass.
fn exercise(py: &Python) {
    let root = tempfile::tempdir().unwrap();
    let repo = root.path();
    git(repo, &["init", "-qb", "main"]);
    git(repo, &["commit", "--allow-empty", "-qm", "base"]);
    land(
        repo,
        "Merge pull request #53 from fixture/side",
        &[("src/order_pr.rs", "ORDER")],
    );
    let (old, commits) = land(
        repo,
        "Merge beta into main",
        &[
            ("src/order_plain.rs", "ORDER"),
            ("fixtures/data.json", "DATAONLY"),
            ("src/old.rs", "OLD"),
            ("docs/specs/spec.md", "SPECONLY"),
            ("docs/plan/step.md", "PLANONLY"),
            ("CHANGELOG.md", "LOGONLY"),
            ("tests/test_only.py", "TESTONLY"),
            ("src/reverted.rs", "REVERTED"),
            ("tests/test_reverted.py", "REVERTED"),
            ("src/split_early.rs", "SPLIT"),
        ],
    );
    let (late, _) = land(repo, "Merge beta into main", &[("src/late.rs", "LATE")]);
    land(
        repo,
        "Merge pull request #54 from fixture/side",
        &[("src/split_late.rs", "SPLIT")],
    );
    // A later plain merge with its own trailer: the switch alone lands it, with or without a cutoff.
    let (own, _) = land(
        repo,
        "Merge beta into main\n\nPlan-Item: demo:OWN",
        &[("src/own.rs", "OWN")],
    );
    git(repo, &["revert", "--no-edit", &commits[7]]);

    let repos = |settings: Value| {
        let mut demo = json!({"path":repo});
        demo.as_object_mut()
            .unwrap()
            .extend(settings.as_object().unwrap().clone());
        json!({ "demo": demo })
    };
    let on = json!({"allow_plain_merge_landing":true, "plain_merge_landing_until":old});
    let harness = Harness::new(py, repo, &repos(on.clone()), false);
    let pass = |key: &str| harness.pass(&[item(key)], false);

    let report = pass("OLD");
    let proof = &report["would_close"][0]["prs"][0];
    assert_eq!(proof["merge_sha"], old, "{report}");
    assert_eq!(proof["plain_merge"], true, "{report}");
    assert!(proof["pr"].is_null(), "{report}");

    let report = pass("SPLIT");
    let proofs = report["would_close"][0]["prs"].as_array().unwrap();
    assert_eq!(proofs.len(), 2, "{report}");
    assert_eq!(proofs[0]["pr"], 54, "{report}");
    assert_eq!(proofs[1]["merge_sha"], old, "{report}");

    // The newest work comes first and names the recorded head, plain or not.
    let report = pass("ORDER");
    let proofs = report["would_close"][0]["prs"].as_array().unwrap();
    assert_eq!(proofs.len(), 2, "{report}");
    assert_eq!(proofs[0]["merge_sha"], old, "{report}");
    assert_eq!(proofs[1]["pr"], 53, "{report}");

    let report = pass("OWN");
    assert_eq!(
        report["would_close"][0]["prs"][0]["merge_sha"], own,
        "{report}"
    );

    refused(&pass("LATE"), "LATE", "merged_pr_missing");
    refused(&pass("SPECONLY"), "SPECONLY", "spec_only_landing");
    for key in ["PLANONLY", "LOGONLY", "TESTONLY", "DATAONLY", "REVERTED"] {
        refused(&pass(key), key, "merged_pr_missing");
    }

    let mut live = item("OLD");
    live["done_criteria"] = json!("Live: verify the deployed behavior.");
    refused(
        &harness.pass(&[live], false),
        "OLD",
        "live_evidence_missing",
    );
    let mut reviewed = item("OLD");
    reviewed["review_tier"] = json!("standard");
    let kind = py
        .module("plangraph.keeper.errors")
        .unwrap()
        .attr("Refused")
        .unwrap();
    let asked = kind
        .call(
            &[
                &py.text("evidence_unverified").unwrap(),
                &py.text("seats asked").unwrap(),
            ],
            &[],
        )
        .unwrap();
    let seats = py
        .module("unittest.mock")
        .unwrap()
        .attr("Mock")
        .unwrap()
        .call(&[], &[("side_effect", &asked)])
        .unwrap();
    harness.store.set("_auto_seats", &seats).unwrap();
    refused(&harness.pass(&[reviewed], false), "OLD", "seats asked");

    let rebind = |settings: Value| {
        py.bind_plain_merge_projects(&harness.store, &json!({"repos": repos(settings)}))
            .unwrap();
        pass("OLD")
    };
    for settings in [
        json!({}),
        json!({"allow_plain_merge_landing":true}),
        json!({"plain_merge_landing_until":old}),
    ] {
        let report = rebind(settings);
        refused(&report, "OLD", "merged_pr_missing");
        assert!(
            !report.to_string().contains("plain_merge_landing_until"),
            "{report}"
        );
    }
    for unusable in [json!("0".repeat(40)), json!("beta"), json!(7)] {
        let report =
            rebind(json!({"allow_plain_merge_landing":true, "plain_merge_landing_until":unusable}));
        refused(
            &report,
            "OLD",
            "merged_pr_missing: plain_merge_landing_until",
        );
    }
    assert_ne!(late, old);
    assert_eq!(rebind(on)["would_close"][0]["key"], "demo:OLD");
}
