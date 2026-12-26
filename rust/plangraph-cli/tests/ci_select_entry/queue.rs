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
    // The workflow publishes a union of two selections, so more than the range demands is accepted.
    let mut union = needs.clone();
    for suite in ["rust-worker", "rust-spike"] {
        union["select"]["outputs"][suite] = json!("true");
        union[suite] = json!({"result":"success"});
    }
    for packages in ["client owner prior", ""] {
        union["select"]["outputs"]["rust-packages"] = json!(packages);
        let accepted = gate(&union);
        assert!(accepted.status.success(), "{packages:?} {accepted:?}");
    }
    // A full claim feeds the receipt that lets the scheduled run skip every suite: workspace scope only.
    let mut full = union.clone();
    full["select"]["outputs"]["full"] = json!("true");
    for suite in SUITES {
        full["select"]["outputs"][suite] = json!("true");
        full[suite] = json!({"result":"success"});
    }
    for (packages, workspace) in [
        ("client owner prior", false),
        ("client owner", false),
        ("", true),
    ] {
        full["select"]["outputs"]["rust-packages"] = json!(packages);
        let judged = gate(&full);
        assert_eq!(
            judged.status.success(),
            workspace,
            "{packages:?} {judged:?}"
        );
    }
    // A partial list that covers the demand passes as the selected run it is.
    union["select"]["outputs"]["rust-packages"] = json!("client owner");
    assert_eq!(union["select"]["outputs"]["full"], "false");
    assert!(gate(&union).status.success());
    // The range does not reach the interface, so `ui` is not demanded.
    for key in ["pytest-postgres", "rust", "browser"] {
        for value in [json!("false"), json!(null)] {
            let mut lacking = union.clone();
            lacking["select"]["outputs"][key] = value;
            let refused = gate(&lacking);
            assert!(!refused.status.success(), "{key} {refused:?}");
            assert!(
                String::from_utf8_lossy(&refused.stderr).contains(&format!("{key} must be true")),
                "{refused:?}"
            );
        }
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
        // Only Python database tests read the first; a Rust test reads the second too.
        (
            &["docs/contract/keeper-contract-v1.md"],
            true,
            false,
            "",
            false,
        ),
        (
            &["docs/contract/keeper-contract-v1.json"],
            true,
            true,
            "",
            false,
        ),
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
    // A registered text of the browser tests' assets keeps the browser suite.
    let head = commit(&["tests/browser/assets/LICENSE.md"]);
    let outputs = select(
        root,
        &["--event", "merge_group", "--base", &base, "--head", &head],
    );
    assert_eq!(outputs["browser"], "true", "{outputs:?}");
    assert_eq!(outputs["full"], "false", "{outputs:?}");
}

/// Only a matching completed full attempt can suppress the six-hour baseline.
#[test]
fn ci_select_schedule_requires_full_attempt_evidence_for_this_head() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let head = "a".repeat(40);
    let moved = "b".repeat(40);
    let today = chrono::Utc::now();
    let yesterday = today - chrono::Duration::days(1);
    let all = " suites v1:py,pg,rust,worker,spike,web,ui,help,pfix,lint,cross,test,guard,win,wcore";
    let partial = " suites v1:py,pg,rust,worker,spike,web,ui,help,pfix,lint,cross,test,guard";
    let tip = head.as_str();
    for (event, coverage, attempt, sha, suites, started, idle) in [
        ("merge_group", "full", 2, tip, "", today, false),
        ("schedule", "full", 2, tip, "", today, false),
        ("schedule", "full", 2, tip, all, today, true),
        ("workflow_dispatch", "full", 2, tip, all, today, true),
        ("schedule", "full", 2, tip, all, yesterday, false),
        ("schedule", "full", 2, tip, " suites v1:abc", today, false),
        ("merge_group", "selected", 2, tip, partial, today, false),
        ("schedule", "full", 1, tip, all, today, false),
        ("push", "full", 2, tip, all, today, false),
        ("schedule", "full", 2, moved.as_str(), all, today, false),
    ] {
        let receipt = json!([{"id": 1, "context": "ci-main-coverage", "state": "success",
            "creator": {"id": 41898282}, "description": format!("{coverage} run 42 attempt {attempt}{suites}")}]);
        let runs = json!({"workflow_runs": [{"id": 42, "run_attempt": 2, "event": event,
            "head_sha": sha, "display_title": "Main full coverage", "head_branch": "main", "repository": {"id": 7}, "head_repository": {"id": 7},
            "status": "completed", "conclusion": "success", "run_started_at": started.to_rfc3339(), "path": ".github/workflows/tests.yml"}]});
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

/// An idle scheduled run has no suite to answer for. `ci-gate` still runs and reports it, and fails
/// when a job ran and did not succeed or when the selection contradicts itself.
#[test]
fn ci_select_gate_accepts_an_idle_scheduled_run_and_nothing_else_in_its_form() {
    let temp = tempfile::tempdir().unwrap();
    let mut idle = json!({"select": {"result": "success",
        "outputs": {"schedule-idle": "true", "full": "false"}}});
    for suite in SUITES {
        idle["select"]["outputs"][suite] = json!("false");
    }
    for job in [
        "scrub",
        "file-size",
        "new-code-lang",
        "changelog-docs",
        "rust",
    ] {
        idle[job] = json!({"result": "skipped"});
    }
    let gate = |event: &str, needs: &serde_json::Value| {
        Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .current_dir(temp.path())
            .args([
                "ci",
                "gate",
                "--event",
                event,
                "--needs",
                &needs.to_string(),
            ])
            .output()
            .unwrap()
    };
    let accepted = gate("schedule", &idle);
    assert!(accepted.status.success(), "{accepted:?}");
    for event in ["pull_request", "merge_group", "workflow_dispatch"] {
        assert!(!gate(event, &idle).status.success(), "{event}");
    }
    for (path, value) in [
        ("/rust/result", "failure"),
        ("/scrub/result", "cancelled"),
        ("/select/result", "skipped"),
        ("/select/outputs/full", "true"),
        ("/select/outputs/ui", "true"),
    ] {
        let mut wrong = idle.clone();
        *wrong.pointer_mut(path).unwrap() = json!(value);
        assert!(!gate("schedule", &wrong).status.success(), "{path} {value}");
    }
}
