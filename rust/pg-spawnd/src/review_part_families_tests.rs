use super::*;
use pg_worker_core::review_split::{required_review_leg, ReviewHunk};

const MUSE: &str = "opencode-go-muse-ember";
const SUBQ: &str = "opencode-go-subq-savant";
const DEEPSEEK: &str = "opencode-go-deepseek-v4-flash";
const SONNET: &str = "claude-sonnet-5-5-high";

#[test]
fn split_preview_preserves_explicit_pair_without_starting_seats() {
    let repo = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let output = pg_worker_core::git_test_support::command(repo.path())
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-q"]);
    git(&["commit", "--allow-empty", "-qm", "base"]);
    let base = git(&["rev-parse", "HEAD"]);
    for path in ["first.rs", "second.rs"] {
        std::fs::write(repo.path().join(path), "// review fixture\n".repeat(300)).unwrap();
    }
    git(&["add", "first.rs", "second.rs"]);
    git(&["commit", "-qm", "head"]);
    let head = git(&["rev-parse", "HEAD"]);
    let args = json!({"card":{"required_review_pair":true,
        "diff_ref":{"repo":repo.path(),"base":base,"head":head}}});
    let preview = crate::review_part_scope::preview(args.as_object().unwrap())
        .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
    assert_eq!(preview["required_review_pair"], true);
    assert_eq!(preview["manifest"]["head"], head);
    assert!(preview["manifest"]["parts"].as_array().unwrap().len() >= 2);
    assert_eq!(preview["seats"], json!([]));
}

/// Supply one leg in the adapter's admitted route format.
fn leg(id: &str, family: &str, tool_mode: &str) -> Value {
    json!({"id":id,"family":family,"tool_mode":tool_mode})
}

/// Build the two-scope manifest used to test spare dispatch.
fn scopes() -> crate::review_part_scope::ScopePlan {
    use pg_worker_core::review_split::{ReviewLimits, ReviewManifest, ReviewPart, ReviewPlan};
    crate::review_part_scope::ScopePlan {
        plan: ReviewPlan {
            manifest: ReviewManifest {
                base: "base".into(),
                head: "a".repeat(40),
                criteria_digest: String::new(),
                parts: [None, Some("integration".into())]
                    .into_iter()
                    .map(|name| ReviewPart {
                        name,
                        dependency_digest: String::new(),
                        paths: vec![],
                        hunks: vec![],
                        changed_lines: 1,
                        file_count: 1,
                        digest: "patch".into(),
                    })
                    .collect(),
            },
            patches: vec![vec![], vec![]],
            integration: Default::default(),
        },
        limits: ReviewLimits::from_policy(&Value::Null, &Value::Null),
        policy: Value::Null,
        inline: false,
        reused: vec![],
        covered: Default::default(),
        spare: false,
        rounds: Value::Null,
    }
}

/// Supply a scoped seat with a terminal pass or an outstanding result.
fn seat(id: &str, run: &str, index: usize, status: &str) -> Value {
    bound_seat(&scopes().plan.manifest, id, run, index, status)
}

/// Supply a witness from an explicitly chosen manifest.
fn bound_seat(manifest: &ReviewManifest, id: &str, run: &str, index: usize, status: &str) -> Value {
    let family = required_review_leg(id).unwrap().family;
    json!({
        "run_id":run, "chosen_leg":{"id":id,"family":family},
        "role":"review", "head_sha":manifest.head, "served_family":family,
        "served_model":"fixture-model", "witness_kind":"response-side-gateway-call-log",
        "review_group":{"index":index,"head":manifest.head,"manifest_digest":manifest.digest(),
            "patch_digest":manifest.parts[index-1].digest},
        "status":status, "exit_code":0,
        "stdout_tail":format!("HEAD: {}\nFILES READ: sample.rs\nTEST-GAMING: no\nVERDICT: PASS\n",
            manifest.head),
    })
}

/// A prior record's current index comes from its reuse witness.
#[test]
fn review_part_spare_coverage_uses_reuse_destination_index() {
    let mut manifest = scopes().plan.manifest;
    manifest.criteria_digest = "criteria".into();
    manifest.parts[1].paths = vec!["sample.rs".into()];
    manifest.parts[1].dependency_digest = "caller".into();
    manifest.parts[1].hunks = vec![ReviewHunk {
        paths: vec!["sample.rs".into()],
        patch_start: 0,
        patch_end: 1,
        changed_lines: 1,
    }];
    let mut prior = manifest.clone();
    prior.head = "b".repeat(40);
    prior.parts.swap(0, 1);
    let groups = [
        json!({"seats":[bound_seat(&prior, MUSE, "run-old", 1, "completed")],
            "reused":[{"run_id":"run-old","index":2}]}),
        json!({"seats":[bound_seat(&manifest, SUBQ, "run-current1", 1, "completed"),
            bound_seat(&manifest, SUBQ, "run-current2", 2, "completed")]}),
    ];
    let review = evaluate_groups(&manifest, &groups, &json!(prior), &[], 2).unwrap();
    assert_eq!(review.covered, [1].into());
}

/// A running seat can finish without a verdict, so the scope stays eligible for a spare.
#[test]
fn review_part_spare_coverage_requires_a_terminal_pass() {
    let groups = [
        json!({"seats":[seat(MUSE, "run-muse", 1, "running")]}),
        json!({"seats":[seat(SUBQ, "run-subq", 1, "completed")]}),
    ];
    let review = evaluate_groups(&scopes().plan.manifest, &groups, &Value::Null, &[], 2).unwrap();
    assert!(review.covered.is_empty());
    assert_eq!(review.answer(), "PENDING");
}

/// S8. A missing-scope FAIL leaves the scope eligible for a witnessed spare.
#[test]
fn review_part_s8_spare_covers_a_scope_after_infrastructure_failure() {
    let state = tempfile::tempdir().unwrap();
    let mut scopes = scopes();
    let mut infra = seat(MUSE, "run-infra", 1, "completed");
    infra["stdout_tail"] = "Could not read the diff.\nVERDICT: FAIL\n".into();
    let mut groups = vec![
        json!({"seats":[infra, seat(MUSE, "run-muse", 2, "completed")]}),
        json!({"seats":[seat(SUBQ, "run-subq1", 1, "completed"),
            seat(SUBQ, "run-subq2", 2, "completed")]}),
    ];
    let spares = [json!({"first_leg":leg(DEEPSEEK, "deepseek", "tools")})];
    let mut launched = false;
    fill_uncovered(
        state.path(),
        &spares,
        &mut groups,
        &mut scopes,
        &Value::Null,
        (&[], 2),
        |_, scopes| {
            assert_eq!(scopes.covered, [1].into());
            launched = true;
            Ok(json!({"seats":[seat(DEEPSEEK, "run-spare", 1, "completed")]}))
        },
    )
    .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
    assert!(launched);
    let review = evaluate_groups(&scopes.plan.manifest, &groups, &Value::Null, &[], 2).unwrap();
    assert_eq!(review.answer(), "PASS");
}

/// A spare refusal leaves the first two groups available to the next family.
#[test]
fn review_part_spare_refusal_advances_without_dropping_primary_groups() {
    let state = tempfile::tempdir().unwrap();
    let mut scopes = scopes();
    let mut groups = vec![
        json!({"seats":[seat(MUSE, "run-muse", 1, "completed")]}),
        json!({"seats":[seat(SUBQ, "run-subq1", 1, "completed"),
            seat(SUBQ, "run-subq2", 2, "completed")]}),
    ];
    let spares = [
        json!({"first_leg":leg(DEEPSEEK, "deepseek", "tools")}),
        json!({"first_leg":leg(SONNET, "claude", "tools")}),
    ];
    let refused = fill_uncovered(
        state.path(),
        &spares,
        &mut groups,
        &mut scopes,
        &Value::Null,
        (&[], 2),
        |route, scopes| {
            assert_eq!(scopes.covered, [0].into());
            if route["first_leg"]["id"] == DEEPSEEK {
                return Err(ToolError::Refused {
                    kind: crate::errors::RefusalKind::Spawn,
                    message: "seat_leg_limited: fixture capacity".into(),
                    legs: vec![],
                });
            }
            assert_eq!(route["first_leg"]["id"], SONNET);
            Ok(json!({"seats":[seat(SONNET, "run-sonnet", 2, "completed")]}))
        },
    )
    .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
    assert_eq!(refused[0]["leg"], DEEPSEEK);
    assert_eq!(refused[0]["reason"], "seat_leg_limited: fixture capacity");
    assert_eq!(groups.len(), 3);
    let review = evaluate_groups(&scopes.plan.manifest, &groups, &Value::Null, &[], 2).unwrap();
    assert_eq!(review.covered, [0, 1].into());
    assert_eq!(review.answer(), "PASS");
}

/// S6. Recovery retains brace-leading negative answers through dispatch and history.
#[test]
fn review_part_s6_archived_negative_stops_spares_and_survives_the_receipt() {
    use pg_worker_core::review_split::{compact_receipt, validate_review_join};
    for verdict in ["FAIL", "HALT", "REQUEST_CHANGES"] {
        let state = tempfile::tempdir().unwrap();
        let mut scopes = scopes();
        let run = "run-negative";
        let mut completed = seat(MUSE, run, 1, "completed");
        let answer = format!("{{context}}\nVERDICT: {verdict}\n");
        let log = state.path().join("runs").join(run).join("live.log");
        std::fs::create_dir_all(log.parent().unwrap()).unwrap();
        if verdict == "HALT" {
            let archive = log.parent().unwrap().join("seat");
            std::fs::create_dir(&archive).unwrap();
            std::fs::write(archive.join("review.txt"), &answer).unwrap();
        } else {
            let frame = json!({"type":"result","is_error":false,"result":answer});
            std::fs::write(&log, format!("{frame}\n")).unwrap();
        }
        completed["stdout_tail"] = Value::Null;
        completed["live_log"] = json!(log);
        pg_worker_core::run::record_io::atomic_write_private(
            &state.path().join("runs").join(run).join("record.json"),
            &serde_json::to_vec(&completed).unwrap(),
        )
        .unwrap();
        let mut groups = vec![json!({"verdict":null, "seats":[seat(MUSE, run, 1, "running")]})];
        let spares = [json!({"first_leg":leg(DEEPSEEK, "deepseek", "tools")})];
        fill_uncovered(
            state.path(),
            &spares,
            &mut groups,
            &mut scopes,
            &Value::Null,
            (&[], 2),
            |_, _| panic!("a completed {verdict} should stop spare dispatch"),
        )
        .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
        assert_eq!(groups[0]["seats"][0]["rendered_review_answer"], answer);
        let manifest = scopes.plan.manifest;
        let joined = json!({"manifest":manifest,"manifest_digest":manifest.digest(),
            "seats":groups[0]["seats"]});
        let expected = if verdict == "REQUEST_CHANGES" {
            SeatVerdict::RequestChanges
        } else {
            SeatVerdict::Fail
        };
        assert_eq!(
            validate_review_join(&joined, &manifest.head, &[]),
            Ok(expected)
        );
        assert_eq!(
            validate_review_join(&compact_receipt(&joined), &manifest.head, &[]),
            Ok(expected)
        );
        let mut legacy = joined;
        legacy["seats"][0]["rendered_review_answer"] = Value::Null;
        assert_eq!(
            validate_review_join(&legacy, &manifest.head, &[]),
            Ok(expected)
        );
    }
}

/// Launch errors outside the availability policy stop the spare chain.
#[test]
fn review_part_spare_propagates_hard_launch_errors() {
    for (error, expected) in [
        (
            parameter("invalid review argument"),
            "invalid review argument",
        ),
        (
            ToolError::Internal("launch adapter failed".into()),
            "launch adapter failed",
        ),
    ] {
        let state = tempfile::tempdir().unwrap();
        let mut scopes = scopes();
        let mut groups = vec![json!({"seats":[]})];
        let spares = [
            json!({"first_leg":leg(DEEPSEEK, "deepseek", "tools")}),
            json!({"first_leg":leg(SONNET, "claude", "tools")}),
        ];
        let mut error = Some(error);
        let result = fill_uncovered(
            state.path(),
            &spares,
            &mut groups,
            &mut scopes,
            &Value::Null,
            (&[], 2),
            |_, _| {
                Err(error
                    .take()
                    .expect("a hard error must stop the spare chain"))
            },
        );
        assert_eq!(
            result
                .expect_err("surface the launch error")
                .into_error_data()
                .message,
            expected
        );
        assert_eq!(groups.len(), 1);
    }
}

/// A non-tool spare cannot poison a joint plan, even when an earlier leg is omitted.
#[test]
fn review_part_chain_skips_non_repository_legs() {
    let mut sonnet = leg(SONNET, "claude", "tools");
    sonnet.as_object_mut().unwrap().remove("tool_mode");
    let mut route = json!({"legs":[
        leg(MUSE, "muse", "tools"),
        leg(SUBQ, "subq", "inline"),
        leg(DEEPSEEK, "deepseek", "tools"),
        sonnet,
    ]});
    let plans = repository_seat_plans(&route, 2).unwrap_or_else(|error| {
        panic!("{}", error.into_error_data().message);
    });
    let ids: Vec<_> = plans.iter().map(|plan| &plan["first_leg"]["id"]).collect();
    assert_eq!(ids, [&json!(MUSE), &json!(DEEPSEEK)]);
    route["legs"][0]["tool_mode"] = json!("inline");
    let Err(error) = repository_seat_plans(&route, 2) else {
        panic!("one repository-capable family cannot fill the required pair");
    };
    assert!(error
        .into_error_data()
        .message
        .contains("1 independent review families"));
}

#[test]
fn claude_written_split_uses_admitted_sol_before_the_other_families() {
    let sol = "gpt-6.2-sol-medium";
    let route = json!({"legs":[leg(sol, "gpt", "tools"), leg(MUSE, "muse", "tools")]});
    let plans = repository_seat_plans(&route, 1)
        .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
    assert_eq!(plans[0]["first_leg"]["id"], sol);
    assert_eq!(plans[0]["first_leg"]["effort"], "medium");

    let state = tempfile::tempdir().unwrap();
    let mut scopes = scopes();
    let mut unwitnessed = seat(sol, "run-unwitnessed", 1, "completed");
    unwitnessed["served_model"] = json!("unwitnessed");
    unwitnessed["served_family"] = json!("unwitnessed");
    unwitnessed["witness_kind"] = Value::Null;
    let mut groups = vec![json!({"seats":[unwitnessed]})];
    fill_uncovered(
        state.path(),
        &plans[1..],
        &mut groups,
        &mut scopes,
        &Value::Null,
        (&["anthropic".into()], 1),
        |route, scope| {
            assert_eq!(route["first_leg"]["id"], MUSE);
            assert!(scope.covered.is_empty());
            let first = pg_worker_core::run::record::new_run_id();
            let second = pg_worker_core::run::record::new_run_id();
            Ok(json!({"seats":[seat(MUSE, &first, 1, "completed"),
                                 seat(MUSE, &second, 2, "completed")]}))
        },
    )
    .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
    let join = evaluate_groups(
        &scopes.plan.manifest,
        &groups,
        &Value::Null,
        &["anthropic".into()],
        1,
    )
    .unwrap();
    assert_eq!(join.answer(), "PASS");
    assert_eq!(join.passing_families, ["muse".into()].into());
}

/// S7. No verdict leaves coverage open even when a group summary says otherwise.
#[test]
fn review_part_s7_no_verdict_differs_from_partial_coverage() {
    let manifest = scopes().plan.manifest;
    let pass = seat(SUBQ, "run-pass", 1, "completed");
    let mut no_verdict = seat(MUSE, "run-muse", 1, "completed");
    no_verdict["stdout_tail"] = "Findings without a verdict".into();
    for (seats, expected) in [
        (vec![no_verdict.clone()], "NOREVIEW"),
        // Nothing outstanding and a scope uncovered: the decided result is no review.
        (vec![no_verdict, pass], "NOREVIEW"),
    ] {
        for summary in [Value::Null, json!("PASS"), json!("NOREVIEW")] {
            let groups = [json!({"verdict":summary,"seats":seats})];
            let review = evaluate_groups(&manifest, &groups, &Value::Null, &[], 2).unwrap();
            assert_eq!(review.answer(), expected, "summary {summary}");
            assert!(review.covered.is_empty());
        }
    }
}
