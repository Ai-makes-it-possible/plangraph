use super::tests::{args, fixture, git, host, node, seed_write_admission, services, ITEMS};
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
    try_publication(false, None);
}

/// Protected policy refusal happens before both Git transport and draft PR creation.
#[test]
fn writer_provenance_batch_push_refuses_before_transport() {
    if !crate::native_writer_host::isolate_publication_fixture() {
        try_publication(true, None);
    }
}

#[test]
fn losing_the_claim_at_publication_stops_the_batch() {
    if super::lifecycle_tests::isolate_keeper_fixture() {
        return;
    }
    try_publication(false, Some("ls-remote"));
    try_publication(false, Some("pr-view"));
}

/// Each failed check path leaves no green receipt and prevents either push or PR creation.
#[test]
fn unchecked_batch_heads_cannot_publish() {
    for case in ["stale", "dirty", "failed-check"] {
        let (root, run, tools) = fixture();
        let repo = root.path().join("repo");
        let brief = root.path().join("brief.md");
        fs::write(&brief, "fixture prompt\n").unwrap();
        let base = git(&repo, &["rev-parse", "HEAD"]);
        seed_write_admission(root.path(), &run, &base);
        let args = args(&run, &repo, &brief, &base);
        let record = json!({"run_id":"run-fixture","role":"implement",
            "run_kind":"native-codex","host":"fixture","cwd":repo});
        let _stand_ins = test_seam::install(Some(node("turn_stand_in")));
        let check = tools.join("batch-check");
        let launches = tools.join("batch-check.launches");
        write_private_executable(
            &check,
            "#!/bin/sh\nprintf 'started\\n' >> \"$0.launches\"\nexit 1\n",
        );
        let mut check_host = host(root.path(), &run, &repo, &tools);
        check_host.fast_checks_stand_in = Some(vec![check.to_str().unwrap().into()]);
        let mut actions = Actions::new(
            check_host,
            record,
            services(root.path(), &run, &tools, &base),
            &args,
            "lane/fixture".into(),
        );
        actions.claim(&args.items).unwrap();
        actions.activate().unwrap();
        let written = actions.write(repo.to_str().unwrap(), "").unwrap();
        let head = match case {
            "stale" => &base,
            "dirty" => {
                fs::write(repo.join("untracked.txt"), "fixture\n").unwrap();
                &written.head
            }
            _ => &written.head,
        };
        let error = actions.fast_checks(head).unwrap_err();
        if case == "failed-check" {
            assert!(error.contains("plangraph fast-checks failed"), "{error}");
            assert_eq!(fs::read_to_string(&launches).unwrap(), "started\n");
        } else {
            assert!(
                error.contains("differs from the clean batch head"),
                "{error}"
            );
            assert!(!launches.exists(), "{case}: a check command started");
        }
        let stamp = pg_worker_core::worktree::fast_check_stamp(&repo, head).unwrap();
        assert!(!stamp.exists(), "{case}");
        assert!(actions
            .push(head, stamp.to_str().unwrap(), "run-accept1")
            .unwrap_err()
            .contains("no matching green fast-check stamp"));
        assert!(
            git(
                &root.path().join("origin.git"),
                &["for-each-ref", "refs/heads/lane/fixture", "refs/notes/",]
            )
            .is_empty(),
            "{case}"
        );
    }
}

/// Drive the same accepted Actions boundary with and without a protected policy refusal.
fn try_publication(refuse: bool, lose_claim: Option<&str>) {
    let (root, run, tools) = fixture();
    let repo = root.path().join("repo");
    let brief = root.path().join("brief.md");
    fs::write(&brief, "fixture prompt\n").unwrap();
    write_private_executable(
        tools.join("gh"),
        "#!/bin/sh\n: > \"$0.called\"\nprintf '7\\n'\n",
    );
    if refuse {
        crate::native_writer_host::publication_fixture(&repo, &tools);
        git(&repo, &["add", "tools", "rust"]);
        git(&repo, &["commit", "-qm", "protected baseline"]);
        git(&repo, &["push", "-q", "origin", "main"]);
    }
    let base = git(&repo, &["rev-parse", "HEAD"]);
    if refuse {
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
    }
    fs::create_dir_all(run.join("cargo")).unwrap();
    let record = json!({
        "run_id":"run-fixture","run_kind":"native-codex","role":"implement","host":"fixture","status":"running",
        "repo":repo,"cwd":repo,"review_dir":run.join("reviews"),
        "tool_path":format!("{}:/usr/bin:/bin", tools.display()),
        "base_ref":"refs/heads/main",
        "cargo_build": Placement::legacy(run.join("cargo")),
    });
    fs::write(run.join("record.json"), record.to_string()).unwrap();
    let args = args(&run, &repo, &brief, &base);
    let items: Vec<String> = ITEMS.map(str::to_owned).into();
    let _stand_ins = test_seam::install(Some(node("turn_stand_in")));
    let mut services = services(root.path(), &run, &tools, &base);
    if lose_claim.is_none() {
        seed_write_admission(root.path(), &run, &base);
    }
    if lose_claim.is_some() {
        use pg_worker_core::run::chain_record::{self, Admission, Common, Item, Receipt};
        services.claim_path = run.join("chain/admission.json");
        chain_record::write(
            root.path(),
            &Receipt {
                common: Common {
                    schema: 1,
                    batch_id: "fixture".into(),
                    writer_run_id: "run-fixture".into(),
                    repository: "demo/repo".into(),
                    items: vec![Item {
                        key: items[0].clone(),
                        revision: "r1".into(),
                    }],
                    time: chrono::Utc::now(),
                    attempt: 1,
                    state: "admitted".into(),
                    reason: None,
                },
                detail: Admission {
                    claimant: "fixture-holder".into(),
                    epochs: [(items[0].clone(), 7)].into(),
                    launch_claimed: Some(items.iter().cloned().collect()),
                    implicit_launch: None,
                    branch: "refs/heads/lane/fixture".into(),
                    base_commit: base.clone(),
                    computer: "fixture".into(),
                    reserved_head: None,
                },
            },
        )
        .unwrap();
        write_private_executable(
            tools.join("curl"),
            r#"#!/bin/sh
lease=2099-01-01T00:00:00Z
test ! -e "${0%/*}/pg.ended" || lease=2000-01-01T00:00:00Z
printf '{"key":"demo:ONE","state":"claimed","claimed_by":"fixture-holder","epoch":7,"lease_until":"%s"}\n' "$lease"
"#,
        );
    }
    let mut actions = Actions::new(
        host(root.path(), &run, &repo, &tools),
        record.clone(),
        services,
        &args,
        "lane/fixture".into(),
    );
    let claim = actions.claim(&items).unwrap();
    let head = if refuse {
        git(&repo, &["rev-parse", "HEAD"])
    } else {
        actions.activate().unwrap();
        let written = actions.write(repo.to_str().unwrap(), "").unwrap();
        assert_progress(&run, "committed", &written.head);
        written.head
    };
    let checks = actions.fast_checks(&head).unwrap();
    assert_progress(&run, "gates_passed", &head);
    let accepted = actions
        .store_review(
            &head,
            json!({"run_id":"run-accept1", "head":head,"verdict":"ACCEPT"}),
        )
        .unwrap();
    assert!(matches!(accepted.verdict, Verdict::Accept));
    assert_progress(&run, "reviewed", &head);
    if !refuse {
        super::landing::write_fixture_vote(root.path(), &base, &head);
    }
    if refuse || lose_claim.is_some() {
        match lose_claim {
            Some("ls-remote") => {
                write_private_executable(
                    tools.join("git"),
                    r#"#!/bin/sh
if [ "$1" = ls-remote ]; then touch "${0%/*}/pg.ended"; fi
PATH=/usr/bin:/bin exec git "$@"
"#,
                );
            }
            Some("pr-view") => write_private_executable(
                tools.join("gh"),
                r#"#!/bin/sh
case "$*" in
*"GET --paginate repos/demo/repo/pulls"*)
    touch "${0%/*}/pg.ended"
    printf '[]\n';;
"pr create "*)
    touch "$0.called"
    exit 1;;
*) exit 99;;
esac
"#,
            ),
            _ => {}
        }
        use pg_spawnd::{
            step_runner::{Inputs, Limits, Outcome, Runner},
            step_runner_log::StepLog,
        };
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
            json!({"version":2,"repo":"demo/repo","batch_key":"fixture","rows":rows}),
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
        let mut sink = StepLog {
            path: run.join("push-outcome.json"),
            journal_repo: None,
            item_keys: vec![],
            base,
        };
        let outcome = runner.run(&mut actions, &mut sink, &mut || 10);
        let reason = if refuse {
            "missing Writer trailer"
        } else {
            "claim on demo:ONE"
        };
        assert!(
            matches!(outcome, Outcome::Failed { step: "push", reason: ref error, .. }
            if error.contains(reason)),
            "{outcome:?}"
        );
        let recorded = fs::read_to_string(sink.path).unwrap();
        assert!(recorded.contains(reason), "{recorded}");
        let refs = git(
            &root.path().join("origin.git"),
            &["for-each-ref", "refs/heads/lane/fixture", "refs/notes/"],
        );
        assert_eq!(refs.is_empty(), lose_claim != Some("pr-view"), "{refs}");
        assert!(!tools.join("gh.called").exists());
        assert_progress(&run, "reviewed", &head);
        return;
    }
    let body = actions.pull_request_body(&head).unwrap();
    super::landing::fixture_github(&tools, &head, &body);
    let pushed = actions
        .push(&head, &checks.stamp, &accepted.review)
        .unwrap();
    assert_eq!(pushed.pr, 7);
    assert_progress(&run, "pushed", &head);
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
    assert!(tools.join("gh.called").is_file());

    let ci = actions.ci_class(&head, pushed.pr).unwrap();
    assert!(matches!(
        ci.classification,
        pg_worker_core::batch_steps::Classification::Green
    ));
    assert_eq!(
        ci.evidence,
        LandingCi::Workflow {
            run: 19,
            attempt: 2
        }
    );
    actions.handover(&head, pushed.pr, &ci.evidence).unwrap();
    let receipt = pg_worker_core::run::chain_record::read::<
        pg_worker_core::run::chain_record::Landing,
    >(root.path(), "run-fixture")
    .unwrap()
    .unwrap();
    assert_eq!(receipt.common.state, "handed over");
    assert_eq!(receipt.detail.reviewed_head, head);
    assert_eq!(receipt.detail.number, pushed.pr);
}

/// Check the evidence available to a reader before the next batch step can run.
fn assert_progress(run: &Path, stage: &str, head: &str) {
    let record: Value =
        serde_json::from_slice(&fs::read(run.join("record.json")).unwrap()).unwrap();
    assert_eq!(
        record["pipeline_progress"],
        json!({"stage":stage,"head":head})
    );
}
