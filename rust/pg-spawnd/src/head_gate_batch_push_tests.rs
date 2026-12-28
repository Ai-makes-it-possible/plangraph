use super::tests::{args, fixture, git, host, node, seed_write_admission, services, ITEMS};
use super::*;
use crate::native_writer_host::test_seam;
use pg_worker_core::{
    cargo_build_target::Placement, executable_test_support::write_private_executable,
};
use serde_json::json;
use std::fs;

/// Publish the real native review's acceptance and recover the exact PR after a crash.
#[cfg(unix)]
#[test]
fn accepted_review_reaches_the_lane_push() {
    use pg_worker_core::run::chain_record::{self, Vote};
    let node = concat!(module_path!(), "::accepted_review_reaches_the_lane_push");
    super::chain_tests::isolated_actions(
        node.split_once("::").unwrap().1,
        "push-restart",
        |actions, args| {
            let state = actions.host.state.clone();
            let tools = state.join("tools");
            let record_path = actions.host.record_path.clone();
            let outcome = super::chain_tests::run_command_with_clock(actions, &args, &mut || {
                let stop = tools.join("fixture-stop-supervisor");
                let vote = chain_record::read::<Vote>(&state, "run-fixture").unwrap();
                if let Some(vote) =
                    vote.filter(|vote| vote.common.state == "accepted" && !stop.exists())
                {
                    let head = &vote.detail.head;
                    let body =
                        format!("Plan-Item: demo:ONE\nReview-Run: demo:ONE run-accepted {head}");
                    super::landing::fixture_github(&tools, head, &body);
                    fs::write(stop, std::process::id().to_string()).unwrap();
                }
                chrono::Utc::now().timestamp_millis()
            });
            assert_eq!(outcome["outcome"], "queued");
            let record = commands::read_record(&record_path).unwrap();
            let head = record["final_head"].as_str().unwrap();
            assert_progress(record_path.parent().unwrap(), "pushed", head);
            assert_eq!(record["pull_request"]["number"], 7);
            assert_eq!(record["pull_request"]["reviewed_head"], head);
            assert_eq!(record["review"]["run_id"], "run-accepted");
            assert_eq!(record["reviews"][0]["head_acceptance"]["head"], head);
            let created = fs::read_to_string(tools.join("fixture-pr-created")).unwrap();
            let review_starts = fs::read_to_string(state.join("review-starts")).unwrap();
            let pushed_head = git(
                &state.join("origin.git"),
                &["rev-parse", "refs/heads/lane/fixture"],
            );
            assert_eq!(created.matches("pr create ").count(), 1);
            assert_eq!(review_starts, "start\n");
            assert_eq!(fs::read_to_string(state.join("turn-count")).unwrap(), "1");
            assert_eq!(pushed_head, head);
        },
    );
}

/// A batch creates its checkout, checks the written head and publishes only its green receipt.
#[cfg(unix)]
#[test]
fn batch_steps_check_the_new_worktree_and_publish_its_ready_pull_request() {
    use pg_worker_core::{
        fast_check_stamp,
        run::chain_record::{self, Vote, Write},
    };

    let name = concat!(
        module_path!(),
        "::batch_steps_check_the_new_worktree_and_publish_its_ready_pull_request"
    );
    let name = name.split_once("::").unwrap().1;
    let cases = [
        "publish-green",
        "publish-stale",
        "publish-dirty",
        "publish-red",
    ];
    let selected = std::env::var("PG_BATCH_REVIEW_CASE").ok();
    for case in cases
        .into_iter()
        .filter(|case| selected.as_deref().is_none_or(|selected| selected == *case))
    {
        super::chain_tests::isolated_actions(name, case, |mut actions, args| {
            let state = actions.host.state.clone();
            let tools = state.join("tools");
            let checkout = state.join("writer");
            let record_path = actions.host.record_path.clone();
            let published = state.join("origin.git");
            let push_ref = "refs/heads/lane/fixture";
            let receipt_ref = fast_check_stamp::receipt_ref_for("lane/fixture");
            assert!(!checkout.exists());
            actions.host.cwd.clone_from(&checkout);
            actions.record["cwd"] = json!(checkout);
            actions.shell.config.worktree_dir.clone_from(&checkout);
            actions.host.fast_checks_stand_in = None;
            let plangraph =
                crate::test_python::cargo_binary("plangraph").expect("build the fast-check CLI");
            std::os::unix::fs::symlink(plangraph, tools.join("plangraph")).unwrap();

            let mut written_head = None;
            let mut forge_ready = false;
            let outcome = super::chain_tests::run_command_with_clock(actions, &args, &mut || {
                let write = chain_record::read::<Write>(&state, "run-fixture").unwrap();
                if let Some(write) =
                    write.filter(|write| written_head.is_none() && write.common.state == "saved")
                {
                    assert!(checkout.join(".git").is_file());
                    let head = write.detail.head;
                    assert_eq!(git(&checkout, &["rev-parse", "HEAD"]), head);
                    let stamp =
                        pg_worker_core::worktree::fast_check_stamp(&checkout, &head).unwrap();
                    assert!(!stamp.exists());
                    match case {
                        "publish-stale" => {
                            git(&checkout, &["reset", "--hard", &args.base]);
                        }
                        "publish-dirty" => {
                            fs::write(checkout.join("dirty.txt"), "dirty\n").unwrap()
                        }
                        _ => {}
                    }
                    written_head = Some(head);
                }
                if !forge_ready {
                    let vote = chain_record::read::<Vote>(&state, "run-fixture").unwrap();
                    if let Some(vote) = vote.filter(|vote| vote.common.state == "accepted") {
                        let head = vote.detail.head;
                        assert_eq!(Some(&head), written_head.as_ref());
                        assert_eq!(
                            fs::read_to_string(state.join("check-heads")).unwrap(),
                            format!("{head}\n")
                        );
                        let stamp =
                            pg_worker_core::worktree::fast_check_stamp(&checkout, &head).unwrap();
                        let receipt = fs::read_to_string(stamp).unwrap();
                        assert!(
                            fast_check_stamp::text_is_green(&receipt, &head),
                            "{receipt}"
                        );
                        assert!(
                            receipt.contains("check repository-check rc=0 wall="),
                            "{receipt}"
                        );
                        super::landing::fixture_github(
                            &tools,
                            &head,
                            &format!(
                                "Plan-Item: demo:ONE\nReview-Run: demo:ONE run-accepted {head}"
                            ),
                        );
                        forge_ready = true;
                    }
                }
                chrono::Utc::now().timestamp_millis()
            });
            let head =
                written_head.expect("runner created a checkout and committed the writer's work");
            let stamp = pg_worker_core::worktree::fast_check_stamp(&checkout, &head).unwrap();
            let local_receipt = fast_check_stamp::local_receipt_ref(&head);
            let record = commands::read_record(&record_path).unwrap();
            if case == "publish-green" {
                assert_eq!(outcome["outcome"], "queued", "{outcome}");
                assert_eq!(record["pull_request"]["reviewed_head"], head);
                assert_eq!(record["pull_request"]["number"], 7);
                assert_eq!(git(&published, &["rev-parse", push_ref]), head);
                assert_eq!(
                    git(&published, &["rev-parse", &receipt_ref]),
                    git(&checkout, &["rev-parse", &local_receipt])
                );
                fast_check_stamp::notes_commit_green(&published, &receipt_ref, Some(&head))
                    .unwrap();
                let created = fs::read_to_string(tools.join("fixture-pr-created")).unwrap();
                assert_eq!(created.matches("pr create ").count(), 1);
                assert!(!created.contains("--draft"));
            } else {
                assert_eq!(outcome["step"], "fast_checks", "{case}: {outcome}");
                assert!(!forge_ready);
                assert!(record["pull_request"].is_null());
                assert!(!tools.join("fixture-pr-created").exists());
                assert!(git(&published, &["for-each-ref", push_ref, &receipt_ref]).is_empty());
                assert!(fast_check_stamp::notes_commit_green(
                    &checkout,
                    &local_receipt,
                    Some(&head)
                )
                .is_err());
                let write = chain_record::read::<Write>(&state, "run-fixture")
                    .unwrap()
                    .unwrap();
                assert!(write.detail.check_stamp.is_empty());
                if case == "publish-red" {
                    let checks = fs::read_to_string(state.join("check-heads")).unwrap();
                    assert!(!checks.is_empty() && checks.lines().all(|checked| checked == head));
                    let red = fs::read_to_string(stamp).unwrap();
                    assert!(red.contains("check repository-check rc=17 wall="), "{red}");
                    assert!(!fast_check_stamp::text_is_green(&red, &head));
                } else {
                    assert!(
                        outcome["reason"]
                            .as_str()
                            .unwrap()
                            .contains("clean batch head"),
                        "{outcome}"
                    );
                    assert!(!state.join("check-heads").exists());
                    assert!(!stamp.exists());
                    assert!(git(&checkout, &["for-each-ref", &local_receipt]).is_empty());
                }
            }
        });
    }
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
    for case in ["stale", "dirty", "failed-check", "second-preflight"] {
        let (root, run, tools) = fixture();
        let repo = root.path().join("repo");
        let brief = root.path().join("brief.md");
        fs::write(&brief, "fixture prompt\n").unwrap();
        let preflight = tools.join("preflight.log");
        if case == "second-preflight" {
            fs::create_dir(repo.join("tools")).unwrap();
            for name in ["check_file_size.py", "ci_commit_gate.py"] {
                fs::write(repo.join("tools").join(name), []).unwrap();
            }
            git(&repo, &["add", "tools"]);
            git(&repo, &["commit", "-qm", "configure two preflight checks"]);
            write_private_executable(
                tools.join("python3"),
                r#"#!/bin/sh
case "$1" in
    */check_file_size.py|*/ci_commit_gate.py)
        printf '%s %s\n' "${1##*/}" "$(git rev-parse HEAD)" >> "${0%/*}/preflight.log"
        test "${1##*/}" = check_file_size.py ;;
    *) exec /usr/bin/python3 "$@" ;;
esac
"#,
            );
        }
        let base = git(&repo, &["rev-parse", "HEAD"]);
        if case == "second-preflight" {
            git(
                &repo,
                &[
                    "update-ref",
                    "refs/plangraph/native/run-fixture/base",
                    &base,
                ],
            );
        }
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
        } else if case == "second-preflight" {
            assert!(
                error.contains("ci_commit_gate.py: command failed"),
                "{error}"
            );
            assert_eq!(
                fs::read_to_string(&preflight).unwrap(),
                format!("check_file_size.py {head}\nci_commit_gate.py {head}\n")
            );
            assert!(!launches.exists());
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
