use super::{
    selection::{select, SUITES},
    write,
};
use serde_json::json;
use std::process::Command;

/// Use the exact stacked range, include dependent crates and let the base gate reject narrower outputs.
#[test]
fn ci_select_queue_pins_the_range_and_the_required_package_closure() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    super::git(root, &["init", "-q"]);
    let sha = |rev: &str| {
        let out = super::git_command(root)
            .args(["rev-parse", rev])
            .output()
            .unwrap();
        assert!(out.status.success());
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    for (path, contents) in [
        (
            "rust/Cargo.toml",
            "[workspace]\nmembers = ['owner', 'client', 'prior']\n",
        ),
        ("rust/owner/Cargo.toml", "[package]\nname = 'owner'\n"),
        (
            "rust/client/Cargo.toml",
            "[package]\nname = 'client'\n[dependencies]\nowner = {path = '../owner'}\n",
        ),
        ("rust/prior/Cargo.toml", "[package]\nname = 'prior'\n"),
        ("rust/owner/src/lib.rs", "// baseline\n"),
    ] {
        write(root, path, contents);
    }
    super::git(root, &["add", "."]);
    super::git(root, &["commit", "-qm", "base"]);
    let base = sha("HEAD");
    write(root, "rust/prior/src/lib.rs", "// preceding group\n");
    super::git(root, &["add", "rust/prior"]);
    super::git(root, &["commit", "-qm", "preceding group"]);
    let preceding = sha("HEAD");
    write(root, "rust/owner/src/lib.rs", "// changed in first part\n");
    super::git(root, &["add", "rust"]);
    super::git(root, &["commit", "-qm", "first part"]);
    write(
        root,
        "src/plangraph/render.py",
        "# changed in second part\n",
    );
    super::git(root, &["add", "src"]);
    super::git(root, &["commit", "-qm", "second part"]);
    let head = sha("HEAD");
    let choose = |base: &str, head: &str| {
        select(
            root,
            &["--event", "merge_group", "--base", base, "--head", head],
        )
    };
    let outputs = choose(&preceding, &head);
    assert_eq!(outputs["full"], "false");
    assert_eq!(outputs["browser"], "true");
    assert_eq!(outputs["pytest-postgres"], "true");
    assert_eq!(outputs["rust-packages"], "client owner");
    for (base, head) in [
        ("", head.as_str()),
        (&"a".repeat(40), &head),
        (&head, &head),
        (&head, &base),
    ] {
        let outputs = choose(base, head);
        assert_eq!(outputs["full"], "true", "{base}..{head}");
        assert!(SUITES.iter().all(|job| outputs[*job] == "true"));
    }
    let mut needs = json!({"select": {"result":"success", "outputs":outputs}});
    for job in SUITES.into_iter().chain([
        "scrub",
        "file-size",
        "new-code-lang",
        "changelog-docs",
        "rust-test",
        "postgres-fixtures",
    ]) {
        needs[job] = json!({"result":"success"});
    }
    needs["rust-worker"] = json!({"result":"skipped"});
    let gate = |needs: &serde_json::Value| {
        Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .current_dir(root)
            .args([
                "ci",
                "gate",
                "--event",
                "merge_group",
                "--base",
                &preceding,
                "--head",
                &head,
                "--needs",
                &needs.to_string(),
            ])
            .output()
            .unwrap()
    };
    let valid = gate(&needs);
    assert!(valid.status.success(), "{valid:?}");
    for (job, key, value) in [
        ("browser", "browser", "false"),
        ("rust-test", "affected", "true"),
        ("rust-test", "rust-packages", "owner"),
    ] {
        let mut omitted = needs.clone();
        omitted["select"]["outputs"][key] = json!(value);
        omitted[job] = json!({"result":"skipped"});
        let refused = gate(&omitted);
        assert!(!refused.status.success(), "{refused:?}");
        assert!(
            String::from_utf8_lossy(&refused.stderr).contains(key),
            "{refused:?}"
        );
    }
    write(root, "src/invalid\npath.py", "# unreadable comparison\n");
    super::git(root, &["add", "src"]);
    super::git(root, &["commit", "-qm", "invalid path"]);
    assert_eq!(choose(&head, &sha("HEAD"))["full"], "true");
}

/// A code path runs the database suite; a text that Rust tests read runs the whole Rust workspace and
/// no other suite for itself; a shared input, or a registered Rust input that is no text, still runs
/// everything.
#[test]
fn ci_select_queue_runs_the_database_suite_for_code_and_the_workspace_for_registered_text() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    super::git(root, &["init", "-q"]);
    write(
        root,
        "rust/Cargo.toml",
        "[workspace]\nmembers = ['owner']\n",
    );
    write(root, "rust/owner/Cargo.toml", "[package]\nname = 'owner'\n");
    // The selector's output file lies in the checkout; committed, it would be an unknown input of each row.
    write(root, ".git/info/exclude", "selection.txt\n");
    let commit = |paths: &[&str]| {
        for path in paths {
            write(root, path, &format!("{paths:?}"));
        }
        super::git(root, &["add", "."]);
        super::git(root, &["commit", "-qm", "change"]);
        let out = super::git_command(root)
            .args(["rev-parse", "HEAD"])
            .output()
            .unwrap();
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    let mut base = commit(&["README.md"]);
    for (paths, postgres, rust, packages, full) in [
        (&["rust/owner/src/lib.rs"][..], true, true, "owner", false),
        (&["src/tool.py"], true, false, "", false),
        (&["docs/ci-gate.md"], true, true, "", false),
        (&["docs-map.d/one.map"], false, true, "", false),
        (&["capabilities.d/ITEM.toml"], false, true, "", false),
        (
            &["docs/ci-gate.md", "rust/owner/src/lib.rs"],
            true,
            true,
            "",
            false,
        ),
        (&["docs/a-page-no-test-reads.md"], false, false, "", false),
        (
            &["docs/contract/keeper-contract-v1-routes.md"],
            true,
            true,
            "",
            false,
        ),
        (
            &["docs/ci-gate.md", ".github/workflows/tests.yml"],
            true,
            true,
            "",
            true,
        ),
        (
            &["capabilities.d/ITEM.toml", "unknown.file"],
            true,
            true,
            "",
            true,
        ),
        (&["src/plangraph/keeper/store.py"], true, true, "", true),
    ] {
        let head = commit(paths);
        let outputs = select(
            root,
            &["--event", "merge_group", "--base", &base, "--head", &head],
        );
        assert_eq!(
            outputs["pytest-postgres"],
            postgres.to_string(),
            "{paths:?}"
        );
        assert_eq!(outputs["rust"], rust.to_string(), "{paths:?}");
        assert_eq!(outputs["full"], full.to_string(), "{paths:?}");
        assert_eq!(outputs["browser"], full.to_string(), "{paths:?}");
        let scope = outputs.get("rust-packages").map_or("", String::as_str);
        assert_eq!(scope, packages, "{paths:?}");
        base = head;
    }
}

/// Only a matching completed full attempt can suppress the six-hour baseline.
#[test]
fn ci_select_schedule_requires_full_attempt_evidence_for_this_head() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let head = "a".repeat(40);
    let moved = "b".repeat(40);
    for (event, coverage, attempt, sha, idle) in [
        ("merge_group", "full", 2, head.as_str(), true),
        ("schedule", "full", 2, head.as_str(), true),
        ("merge_group", "selected", 2, head.as_str(), false),
        ("merge_group", "full", 1, head.as_str(), false),
        ("push", "full", 2, head.as_str(), false),
        ("schedule", "full", 2, moved.as_str(), false),
    ] {
        let receipt = json!([{"id": 1, "context": "ci-main-coverage", "state": "success",
            "creator": {"id": 41898282}, "description": format!("{coverage} run 42 attempt {attempt}")}]);
        let runs = json!({"workflow_runs": [{"id": 42, "run_attempt": 2, "event": event,
            "head_sha": sha, "head_branch": "main", "repository": {"id": 7}, "head_repository": {"id": 7},
            "status": "completed", "conclusion": "success", "path": ".github/workflows/tests.yml"}]});
        write(root, "statuses.json", &receipt.to_string());
        write(root, "runs.json", &runs.to_string());
        let output = select(
            root,
            &[
                "--event",
                "schedule",
                "--head-ref",
                "main",
                "--head",
                &head,
                "--statuses",
                "statuses.json",
                "--runs",
                "runs.json",
                "--repo-id",
                "7",
            ],
        );
        assert_eq!(
            output.get("schedule-idle").map(String::as_str),
            idle.then_some("true"),
            "{event} {coverage} {attempt} {sha}"
        );
        assert!(SUITES
            .iter()
            .chain([&"full"])
            .all(|job| output[*job] == (!idle).to_string()));
    }
}
