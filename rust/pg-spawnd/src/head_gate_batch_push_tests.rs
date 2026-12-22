use super::tests::{args, fixture, git, host, node, services, ITEMS};
use super::*;
use crate::native_writer_host::test_seam;
use pg_worker_core::{
    cargo_build_target::Placement, executable_test_support::write_private_executable,
};
use serde_json::json;
use std::fs;

/// The positive path publishes the accepted head and its receipt together.
#[test]
fn accepted_review_reaches_the_lane_push() {
    try_publication(false);
}

/// Protected policy refusal happens before both Git transport and draft PR creation.
#[test]
fn writer_provenance_batch_push_refuses_before_transport() {
    try_publication(true);
}

/// Drive the same accepted Actions boundary with and without a protected policy refusal.
fn try_publication(refuse: bool) {
    let (root, run, tools) = fixture();
    let repo = root.path().join("repo");
    let brief = root.path().join("brief.md");
    fs::write(&brief, "fixture prompt\n").unwrap();
    let provider = tools.join("provider");
    write_private_executable(&provider, "#!/bin/sh\nexit 0\n");
    write_private_executable(tools.join("gh"), "#!/bin/sh\nprintf '7\\n'\n");
    let base = git(&repo, &["rev-parse", "HEAD"]);
    if refuse {
        for name in ["tools/hooks/pre-push", "rust/pg-spawnd/Cargo.toml"] {
            let path = repo.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, []).unwrap();
        }
        git(&repo, &["add", "tools", "rust"]);
        git(
            &repo,
            &[
                "commit",
                "-qm",
                "managed writer fixture\n\nPlan-Item: demo:ONE\nWriter: fixture",
            ],
        );
    }
    let head = git(&repo, &["rev-parse", "HEAD"]);
    fs::create_dir_all(run.join("cargo")).unwrap();
    let record = json!({
        "run_id":"run-fixture","run_kind":"native-codex","host":"fixture","status":"running",
        "repo":repo,"cwd":repo,"review_dir":run.join("reviews"),
        "tool_path":format!("{}:/usr/bin:/bin", tools.display()),
        "base_ref":"refs/heads/main",
        "cargo_build": Placement::legacy(run.join("cargo")),
    });
    fs::write(run.join("record.json"), record.to_string()).unwrap();
    let args = args(&run, &repo, &brief, &provider, &base);
    let items: Vec<String> = ITEMS.map(str::to_owned).into();
    test_seam::install(None, Some(node("accept_review_stand_in")));
    let mut host = host(root.path(), &run, &repo, &tools);
    host.brief = format!("Plan item: {}", ITEMS[0]);
    let mut actions = Actions::new(
        host,
        record.clone(),
        services(root.path(), &run, &tools, &base),
        &args,
        "lane/fixture".into(),
    );
    actions.claim(&items).unwrap();
    let checks = actions.fast_checks(&head).unwrap();
    let accepted = actions.review(&head, &checks.stamp).unwrap();
    assert!(matches!(accepted.verdict, Verdict::Accept));
    if refuse {
        let error = actions
            .push(&head, &checks.stamp, &accepted.review)
            .unwrap_err();
        assert!(
            error.contains("missing protected rust/pg-policy/Cargo.toml"),
            "{error}"
        );
        assert!(git(
            &root.path().join("origin.git"),
            &["for-each-ref", "refs/heads/lane/fixture"]
        )
        .is_empty());
        test_seam::install(None, None);
        return;
    }
    let pushed = actions
        .push(&head, &checks.stamp, &accepted.review)
        .unwrap();
    assert_eq!(pushed.pr, 7);
    assert_eq!(
        git(
            &root.path().join("origin.git"),
            &["rev-parse", "refs/heads/lane/fixture"]
        ),
        head
    );
    assert_eq!(actions.record["review"]["verdict"], "ACCEPT");
    assert_eq!(
        actions.record["reviews"][0]["head_acceptance"]["head"],
        head
    );
    test_seam::install(None, None);
}
