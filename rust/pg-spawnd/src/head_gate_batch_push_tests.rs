use super::tests::{args, fixture, git, host, node, services, ITEMS};
use super::*;
use crate::native_writer_host::test_seam;
use pg_worker_core::{
    cargo_build_target::Placement, executable_test_support::write_private_executable,
};
use serde_json::json;
use std::fs;

#[derive(Clone, Copy, PartialEq, Eq)]
enum ClaimLoss {
    LeaseBeforePush,
    LeaseBeforeDraft,
    RunBeforePush,
    ParentBeforeDraft,
    RosterChangedBeforePush,
    HealthyRoster,
    StandaloneBeforePush,
    StandaloneBeforeDraft,
}

/// The positive path publishes the accepted head and its receipt together.
#[test]
fn accepted_review_reaches_the_lane_push() {
    try_publication(false, None);
    try_publication(false, Some(ClaimLoss::StandaloneBeforePush));
    try_publication(false, Some(ClaimLoss::StandaloneBeforeDraft));
}

/// Protected policy refusal happens before both Git transport and draft PR creation.
#[test]
fn writer_provenance_batch_push_refuses_before_transport() {
    if !crate::native_writer_host::isolate_publication_fixture() {
        try_publication(true, None);
    }
}

/// Check the lease again before pushing the head and before opening the draft.
#[test]
fn losing_the_claim_at_publication_stops_the_batch() {
    if super::lifecycle_tests::isolate_keeper_fixture() {
        return;
    }
    try_publication(false, Some(ClaimLoss::LeaseBeforePush));
    try_publication(false, Some(ClaimLoss::LeaseBeforeDraft));
}

/// A different live run prevents publication even if the holder, epoch and lease still match.
#[test]
fn losing_the_bound_run_at_publication_stops_the_batch() {
    if !super::lifecycle_tests::isolate_keeper_fixture() {
        try_publication(false, Some(ClaimLoss::RunBeforePush));
    }
}

/// Scope additions share the batch fence before Git and draft creation.
#[test]
fn losing_added_scope_or_an_earlier_grant_stops_batch_publication() {
    if !super::lifecycle_tests::isolate_keeper_fixture() {
        try_publication(false, Some(ClaimLoss::HealthyRoster));
        try_publication(false, Some(ClaimLoss::ParentBeforeDraft));
        try_publication(false, Some(ClaimLoss::RosterChangedBeforePush));
    }
}

/// Drive the same accepted Actions boundary with and without a protected policy refusal.
fn try_publication(refuse: bool, lose_claim: Option<ClaimLoss>) {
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
    let mut record = json!({
        "run_id":"run-fixture","run_kind":"native-codex","host":"fixture","status":"running",
        "repo":repo,"cwd":repo,"review_dir":run.join("reviews"),
        "tool_path":format!("{}:/usr/bin:/bin", tools.display()),
        "base_ref":"refs/heads/main",
        "cargo_build": Placement::legacy(run.join("cargo")),
    });
    let scoped = matches!(
        lose_claim,
        Some(
            ClaimLoss::ParentBeforeDraft
                | ClaimLoss::RosterChangedBeforePush
                | ClaimLoss::HealthyRoster
        )
    );
    if scoped {
        record["keeper_parent_principal"] = json!("fixture-holder");
        record["keeper_parent_run_id"] = json!("run-parent");
        record["scope_admissions"] = json!([{"decision":"D-1","add_items":["demo:PARENT"],
            "grants":[{"key":"demo:PARENT","epoch":8,"claimant":"fixture-holder","run_id":"run-parent"}]}]);
        let control = root.path().join("run-lifecycle/scope");
        fs::create_dir_all(&control).unwrap();
        fs::write(
            control.join("run-fixture"),
            json!({
                "principal":"fixture-holder","parent":"run-parent",
                "grants":{"demo:PARENT":record["scope_admissions"][0]["grants"][0]}
            })
            .to_string(),
        )
        .unwrap();
    }
    fs::write(run.join("record.json"), record.to_string()).unwrap();
    let args = args(&run, &repo, &brief, &provider, &base);
    let items: Vec<String> = ITEMS.map(str::to_owned).into();
    let _stand_ins = test_seam::install(
        Some(node("turn_stand_in")),
        Some(node("accept_review_stand_in")),
    );
    let mut services = services(root.path(), &run, &tools, &base);
    let run_bound = scoped || lose_claim == Some(ClaimLoss::RunBeforePush);
    if matches!(
        lose_claim,
        None | Some(ClaimLoss::StandaloneBeforePush | ClaimLoss::StandaloneBeforeDraft)
    ) {
        fs::rename(tools.join("pg"), tools.join("pg-lease")).unwrap();
        write_private_executable(
            tools.join("pg"),
            r#"#!/bin/sh
case "$1" in
show)
  epoch=7
  test ! -f "${0%/*}/pg.ended" || epoch=8
  printf '{"key":"demo:ONE","state":"claimed","claimed_by":"fixture-holder","epoch":%s,"lease_until":"2099-01-01T00:00:00Z"}' "$epoch"
  ;;
*) exec "${0%/*}/pg-lease" "$@";;
esac
"#,
        );
    } else {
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
                    run_bound,
                    implicit_launch: None,
                    branch: "refs/heads/lane/fixture".into(),
                    base_commit: base.clone(),
                    computer: "fixture".into(),
                    reserved_head: None,
                },
            },
        )
        .unwrap();
        let live_reply = if scoped {
            r#"#!/bin/sh
key=
for arg do
    case "$arg" in key=*) key=${arg#key=};; esac
    target=$arg
done
writer='{"key":"demo:ONE","state":"claimed","claimed_by":"fixture-holder","epoch":7,"lease_until":"2099-01-01T00:00:00Z"'
parent='{"key":"demo:PARENT","state":"claimed","claimed_by":"fixture-holder","epoch":8,"lease_until":"2099-01-01T00:00:00Z"'
case "$target:$key" in
  */v1/show:demo:ONE) printf '%s,"claim_run_id":"run-fixture"}' "$writer";;
  */v1/show:demo:PARENT)
      if [ -e "${0%/*}/parent.ended" ]; then
          printf '%s' '{"key":"demo:PARENT","state":"open","epoch":8}'
      else
          printf '%s,"claim_run_id":"run-parent"}' "$parent"
      fi;;
  */v1/snapshot:)
      test ! -e "${0%/*}/writer.changed" || writer='{"key":"demo:ONE","state":"claimed","claimed_by":"fixture-holder","epoch":8,"lease_until":"2099-01-01T00:00:00Z"'
      printf '{"items":[%s,"updated_at":"r1"},%s,"updated_at":"r2"}]}' "$writer" "$parent";;
  *) exit 98;;
esac
"#
        } else if run_bound {
            r#"#!/bin/sh
run=run-fixture
test ! -e "${0%/*}/pg.ended" || run=run-replaced
printf '{"key":"demo:ONE","state":"claimed","claimed_by":"fixture-holder","epoch":7,"lease_until":"2099-01-01T00:00:00Z","claim_run_id":"%s"}\n' "$run"
"#
        } else {
            r#"#!/bin/sh
lease=2099-01-01T00:00:00Z
test ! -e "${0%/*}/pg.ended" || lease=2000-01-01T00:00:00Z
printf '{"key":"demo:ONE","state":"claimed","claimed_by":"fixture-holder","epoch":7,"lease_until":"%s"}\n' "$lease"
"#
        };
        write_private_executable(tools.join("curl"), live_reply);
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
    let accepted = actions.review(&head, &checks.stamp).unwrap();
    assert!(matches!(accepted.verdict, Verdict::Accept));
    assert_progress(&run, "reviewed", &head);
    if refuse || lose_claim.is_some_and(|case| case != ClaimLoss::HealthyRoster) {
        match lose_claim {
            Some(
                ClaimLoss::LeaseBeforePush
                | ClaimLoss::RunBeforePush
                | ClaimLoss::StandaloneBeforePush,
            ) => {
                write_private_executable(
                    tools.join("git"),
                    r#"#!/bin/sh
if [ "$1" = ls-remote ]; then touch "${0%/*}/pg.ended"; fi
PATH=/usr/bin:/bin exec git "$@"
"#,
                );
            }
            Some(ClaimLoss::LeaseBeforeDraft | ClaimLoss::StandaloneBeforeDraft) => {
                write_private_executable(
                    tools.join("gh"),
                    r#"#!/bin/sh
case "$2" in
view) touch "${0%/*}/pg.ended"; exit 1;;
create) touch "$0.called"; exit 1;;
esac
"#,
                )
            }
            Some(ClaimLoss::ParentBeforeDraft) => write_private_executable(
                tools.join("gh"),
                r#"#!/bin/sh
case "$2" in
view) touch "${0%/*}/parent.ended"; exit 1;;
create) touch "$0.called"; exit 1;;
esac
"#,
            ),
            Some(ClaimLoss::RosterChangedBeforePush) => write_private_executable(
                tools.join("git"),
                r#"#!/bin/sh
if [ "$1" = ls-remote ]; then touch "${0%/*}/writer.changed"; fi
PATH=/usr/bin:/bin exec git "$@"
"#,
            ),
            None | Some(ClaimLoss::HealthyRoster) => {}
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
        let mut sink = StepLog {
            path: run.join("push-outcome.json"),
            journal_repo: None,
            item_keys: vec![],
            base,
        };
        let outcome = runner.run(&mut actions, &mut sink, &mut || 10);
        let reason = if refuse {
            "missing Writer trailer"
        } else if lose_claim == Some(ClaimLoss::ParentBeforeDraft) {
            "claim on demo:PARENT"
        } else if lose_claim == Some(ClaimLoss::RosterChangedBeforePush) {
            "claim on demo:ONE"
        } else if run_bound {
            "Keeper claim on demo:ONE: run differs from the recorded grant"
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
        assert_eq!(
            refs.is_empty(),
            !matches!(
                lose_claim,
                Some(
                    ClaimLoss::LeaseBeforeDraft
                        | ClaimLoss::ParentBeforeDraft
                        | ClaimLoss::StandaloneBeforeDraft
                )
            ),
            "{refs}"
        );
        assert!(!tools.join("gh.called").exists());
        assert_progress(&run, "reviewed", &head);
        return;
    }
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
