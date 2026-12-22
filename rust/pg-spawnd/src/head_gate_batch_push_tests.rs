use super::publication_tests::{use_fixture_forge, PublicationSink};
use super::tests::{args, fixture, git, host, node, services, ITEMS};
use super::*;
use crate::native_writer_host::test_seam;
use pg_spawnd::{
    step_runner::{Inputs, Limits, Outcome, Runner, StageSink},
    step_runner_log::StepLog,
};
use pg_worker_core::{
    batch_steps::BatchSteps, cargo_build_target::Placement,
    executable_test_support::write_private_executable,
};
use serde_json::json;
use std::fs;

/// Protected policy refusal happens before both Git transport and draft PR creation.
#[test]
fn writer_provenance_batch_push_refuses_before_transport() {
    if crate::native_writer_host::isolate_publication_fixture() {
        return;
    }
    let (root, run, tools) = fixture();
    let repo = root.path().join("repo");
    let brief = root.path().join("brief.md");
    fs::write(&brief, "fixture prompt\n").unwrap();
    let provider = tools.join("provider");
    write_private_executable(&provider, "#!/bin/sh\nexit 0\n");
    write_private_executable(
        tools.join("gh"),
        "#!/bin/sh\n: > \"$0.called\"\nprintf '7\\n'\n",
    );
    crate::native_writer_host::publication_fixture(&repo, &tools);
    git(&repo, &["add", "tools", "rust"]);
    git(&repo, &["commit", "-qm", "protected baseline"]);
    git(&repo, &["push", "-q", "origin", "main"]);
    let base = git(&repo, &["rev-parse", "HEAD"]);
    git(
        &repo,
        &[
            "update-ref",
            "refs/plangraph/native/run-fixture/base",
            &base,
        ],
    );
    fs::write(repo.join("tools/ci_commit_gate.py"), []).unwrap();
    git(&repo, &["add", "tools/ci_commit_gate.py"]);
    git(
        &repo,
        &[
            "commit",
            "-qm",
            "managed writer fixture\n\nPlan-Item: demo:ONE\nGate-Edit: D-7381",
        ],
    );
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
    let _stand_ins = test_seam::install(None, Some(node("accept_review_stand_in")));
    let mut host = host(root.path(), &run, &repo, &tools);
    host.push_ref = Some("refs/heads/lane/fixture".into());
    host.brief = format!("Plan item: {}", ITEMS[0]);
    let mut actions = Actions::new(
        host,
        record.clone(),
        services(root.path(), &run, &tools, &base),
        &args,
        "lane/fixture".into(),
    );
    let claim = actions.claim(&items).unwrap();
    let checks = actions.fast_checks(&head).unwrap();
    let accepted = actions.review(&head, &checks.stamp).unwrap();
    assert!(matches!(accepted.verdict, Verdict::Accept));
    use_fixture_forge(&repo, &tools, &head[..12]);
    let worktree = repo.to_str().unwrap();
    let brief = brief.to_str().unwrap();
    let inputs = Inputs {
        repo: "demo/repo".into(),
        batch_key: "fixture".into(),
        items: items.clone(),
        base: base.clone(),
        brief: brief.into(),
    };
    let steps = [
        json!({"type":"claim","items":items,"result":{"status":"completed","output":claim}}),
        json!({"type":"worktree","base":base,"claim":claim.claim,"result":{"status":"completed","output":{"worktree":worktree}}}),
        json!({"type":"write","worktree":worktree,"brief":brief,"result":{"status":"completed","output":{"head":head,"session":"fixture-session"}}}),
        json!({"type":"fast_checks","head":head,"result":{"status":"completed","output":checks}}),
        json!({"type":"review","head":head,"stamp":checks.stamp,"result":{"status":"completed","output":accepted}}),
    ];
    let rows: Vec<_> = steps.into_iter().enumerate().map(|(index, step)| {
        json!({"step":step,"stage":{"step_index":index,"attempt":1,"started_at_ms":index,"ended_at_ms":index}})
    }).collect();
    let saved = serde_json::from_value(
        json!({"version":1,"repo":"demo/repo","batch_key":"fixture","rows":rows}),
    )
    .unwrap();
    let mut runner = Runner::resume(
        inputs,
        Limits {
            attempts: 1,
            ..Limits::default()
        },
        saved,
    )
    .unwrap();
    let mut sink = ProtectedPushSink {
        log: StepLog {
            path: run.join("push-outcome.json"),
            journal_repo: None,
            item_keys: vec![],
            base,
        },
        intent: PublicationSink::default(),
    };
    let outcome = runner.run(&mut actions, &mut sink, &mut || 10);
    assert!(
        matches!(outcome, Outcome::Failed { step: "push", ref reason, .. } if reason.contains("missing Writer trailer")),
        "{outcome:?}"
    );
    let recorded = fs::read_to_string(sink.log.path).unwrap();
    assert!(recorded.contains("missing Writer trailer"), "{recorded}");
    assert!(git(
        &root.path().join("origin.git"),
        &["for-each-ref", "refs/heads/lane/fixture", "refs/notes/"]
    )
    .is_empty());
    assert!(!tools.join("gh.called").exists());
}

/// Store fixture rows alongside the same publication intent shape used by the live runner.
struct ProtectedPushSink {
    log: StepLog,
    intent: PublicationSink,
}

impl StageSink for ProtectedPushSink {
    fn publication(&mut self, updated: Option<&Value>) -> Result<Option<Value>, String> {
        self.intent.publication(updated)
    }

    fn record(&mut self, steps: &BatchSteps) -> Result<(), String> {
        self.log.record(steps)
    }
}
