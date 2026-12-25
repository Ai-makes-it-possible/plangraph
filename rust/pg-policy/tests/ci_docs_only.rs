//! Drive the lightweight docs-only verdict using real pinned Git ranges.
use serde_json::json;
use std::{fs, path::Path, process::Command};

/// Commit fixture files with local test identity and no checkout hooks.
fn git(root: &Path, args: &[&str]) -> String {
    let result = pg_worker_core::git_test_support::command(root)
        .args(args)
        .output()
        .unwrap();
    assert!(result.status.success(), "{args:?}: {result:?}");
    String::from_utf8(result.stdout).unwrap().trim().to_owned()
}

/// Both events accept only their pinned spec range and successful required jobs.
#[test]
fn lightweight_verdict_checks_the_base_owned_rules() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    git(root, &["init", "-q"]);
    git(root, &["commit", "--allow-empty", "-qm", "base"]);
    let base = git(root, &["rev-parse", "HEAD"]);
    fs::create_dir_all(root.join("docs/specs")).unwrap();
    fs::write(root.join("docs/specs/example.md"), "spec\n").unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "spec"]);
    let head = git(root, &["rev-parse", "HEAD"]);
    fs::write(
        root.join("docs/specs/TRAIN-SELECTION-MODEL.tree.tsv"),
        "registered Rust input\n",
    )
    .unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "registered input"]);
    let registered = git(root, &["rev-parse", "HEAD"]);
    for event in ["pull_request", "merge_group"] {
        let mut needs = json!({
            "select": { "result": "success", "outputs": { "base": base, "docs-only-head": head }},
            "scrub": { "result": "success" },
            "file-size": { "result": "success" },
            "new-code-lang": { "result": "success" },
            "changelog-docs": { "result": "success" },
            "pytest": { "result": "skipped" }
        });
        let run = |head: &str, needs: &serde_json::Value| {
            Command::new(env!("CARGO_BIN_EXE_pg-policy"))
                .current_dir(root)
                .args(["--docs-only-gate", event, &base, head, &needs.to_string()])
                .output()
                .unwrap()
        };
        let accepted = run(&head, &needs);
        assert!(accepted.status.success(), "{event}: {accepted:?}");
        assert!(
            !run(&registered, &needs).status.success(),
            "{event}: wrong head"
        );
        needs["select"]["outputs"]["docs-only-head"] = json!(registered);
        assert!(
            !run(&registered, &needs).status.success(),
            "{event}: registered input"
        );
        needs["select"]["outputs"]["docs-only-head"] = json!(head);
        needs["changelog-docs"]["result"] = json!("skipped");
        assert!(
            !run(&head, &needs).status.success(),
            "{event}: skipped guard"
        );
        needs["changelog-docs"]["result"] = json!("success");
        needs["select"]["outputs"]["pytest"] = json!("true");
        assert!(!run(&head, &needs).status.success(), "{event}: extra suite");
    }
}

/// The `run` block of the named workflow step, and the step's text above it.
fn workflow_step(name: &str) -> (&'static str, String) {
    let workflow = include_str!("../../../.github/workflows/tests.yml");
    let step = workflow
        .split_once(&format!("      - name: {name}\n"))
        .unwrap()
        .1;
    let (head, body) = step.split_once("        run: |\n").unwrap();
    let script = body
        .lines()
        .take_while(|line| line.is_empty() || line.starts_with("          "))
        .map(|line| line.get(10..).unwrap_or_default())
        .collect::<Vec<_>>()
        .join("\n");
    (head, script)
}

/// The skill-link step reads the changed files itself, whatever the docs-only answer is.
#[test]
fn the_skill_link_step_runs_for_every_change_that_can_break_a_link() {
    let (head, step) = workflow_step("Check spec skill links");
    assert!(!head.contains("docs-only"), "{head}");
    let script = format!(
        "cargo() {{ while [ \"$1\" != -- ]; do shift; done; shift; \"$PG_POLICY\" \"$@\"; }}\n\
         python3() {{ echo checked; }}\n{step}"
    );
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    git(root, &["init", "-q"]);
    git(root, &["commit", "--allow-empty", "-qm", "base"]);
    let run = |base: &str| {
        Command::new("bash")
            .current_dir(root)
            .args(["-ec", &script])
            .env("PG_POLICY", env!("CARGO_BIN_EXE_pg-policy"))
            .env("SPEC_BASE", base)
            .output()
            .unwrap()
    };
    let fragment = "changelog.d/SEAT-VERDICT-TO-KEEPER-r2.md";
    let index = "tools/new_code_decisions_index.txt";
    let rows: [(&[&str], bool); 9] = [
        // Docs only.
        (&["docs/specs/example.card.yaml"], true),
        (&["docs/specs/example.tsv"], true),
        (&[index], true),
        // A fragment that a test reads.
        (&[fragment], true),
        // Mixed changes.
        (&[fragment, "src/lib.rs"], true),
        (&[fragment, index], true),
        (&["skills/example/SKILL.md", "src/lib.rs"], true),
        (&["changelog.d/notes.txt", "src/lib.rs"], true),
        (&["src/lib.rs", "tools/list.txt"], false),
    ];
    let commit = |paths: &[&str], content: Option<&str>| {
        let base = git(root, &["rev-parse", "HEAD"]);
        for path in paths {
            let file = root.join(path);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            match content {
                Some(content) => fs::write(file, content).unwrap(),
                None => fs::remove_file(file).unwrap(),
            }
        }
        git(root, &["add", "-A"]);
        git(root, &["commit", "-qm", "change"]);
        base
    };
    let check = |base: &str, expected: bool, label: &str| {
        let out = run(base);
        assert!(out.status.success(), "{label}: {out:?}");
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert_eq!(stdout == "checked\n", expected, "{label}: {out:?}");
    };
    for (row, (paths, expected)) in rows.iter().enumerate() {
        let base = commit(paths, Some(&format!("row {row}\n")));
        check(&base, *expected, &format!("{paths:?}"));
    }
    // Removing a page can break a link to it.
    let base = commit(&["skills/example/SKILL.md"], None);
    check(&base, true, "deleted page");
    let unknown = run(&"0".repeat(40));
    assert!(
        !unknown.status.success() && unknown.stdout.is_empty(),
        "an unreadable range must end the step red: {unknown:?}"
    );
}
