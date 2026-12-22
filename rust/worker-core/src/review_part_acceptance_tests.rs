use super::*;

/// Match direct model witnesses without crossing Sonnet generations.
#[test]
fn sonnet_review_witness_matches_the_requested_generation() {
    assert!(sonnet_model_matches(
        DIRECT_SONNET_MODEL,
        "claude-sonnet-5-6"
    ));
    assert!(sonnet_model_matches(
        DIRECT_SONNET_MODEL,
        "claude-sonnet-5-6-20261222"
    ));
    assert!(!sonnet_model_matches(
        DIRECT_SONNET_MODEL,
        "claude-sonnet-5-5"
    ));
    assert!(!sonnet_model_matches(
        DIRECT_SONNET_MODEL,
        "claude-sonnet-5-60"
    ));
    assert!(sonnet_model_matches(
        "claude-sonnet-5-5-high",
        "claude-sonnet-5-5"
    ));
}
use crate::review_split::ReviewPart;

#[test]
fn joined_requires_both_families_on_every_exact_part() {
    let manifest = ReviewManifest {
        criteria_digest: String::new(),
        base: "base".into(),
        head: "head".into(),
        parts: (0..2)
            .map(|n| ReviewPart {
                name: Some(format!("integration-{n}")),
                dependency_digest: String::new(),
                paths: vec![format!("src/{n}.rs")],
                hunks: vec![],
                changed_lines: 1,
                file_count: 1,
                digest: format!("patch-{n}"),
            })
            .collect(),
    };
    let digest = manifest.digest();
    let runs: Vec<_> = (0..4).map(|n| format!("run-{n:032x}")).collect();
    let mut votes: Vec<_> = runs
        .iter()
        .enumerate()
        .map(|(i, run)| PartVote {
            run,
            head: "head",
            family: REQUIRED_PART_FAMILIES[i / 2],
            manifest_digest: &digest,
            patch_digest: &manifest.parts[i % 2].digest,
            index: i % 2,
            verdict: SeatVerdict::Pass,
        })
        .collect();
    let validate = |votes: &[PartVote<'_>]| {
        joined_part_verdict(
            &manifest,
            "head",
            &REQUIRED_PART_FAMILIES,
            votes.iter().cloned(),
        )
    };
    assert_eq!(validate(&votes[..1]).unwrap(), SeatVerdict::Pending);
    assert_eq!(validate(&votes[..3]).unwrap(), SeatVerdict::Pending);
    assert_eq!(validate(&votes).unwrap(), SeatVerdict::Pass);
    votes[0].verdict = SeatVerdict::RequestChanges;
    assert_eq!(validate(&votes).unwrap(), SeatVerdict::RequestChanges);
    votes[0].manifest_digest = "different";
    assert!(validate(&votes).is_err());
}

/// Build a receipt with fixed serving identities independent of the chain table.
fn witness(manifest: &ReviewManifest, index: usize, family: &str, id: usize) -> Value {
    let path = &manifest.parts[index].paths[0];
    let leg = match family {
        "muse" => "opencode-go-muse-ember",
        "subq" => "opencode-go-subq-savant",
        "deepseek" => "opencode-go-deepseek-v4-flash",
        "anthropic" => "claude-sonnet-5-5-high",
        _ => panic!("unexpected test family {family}"),
    };
    serde_json::json!({
        "run_id":format!("run-{id:032x}"), "status":"completed", "role":"review", "exit_code":0,
        "head_sha":manifest.head, "served_model":format!("{family}-reviewer"), "served_family":family,
        "chosen_leg":{"id":leg,"family":family}, "witness_kind":"response-side-gateway-call-log",
        "review_group":{"head":manifest.head,"manifest_digest":manifest.digest(),
            "patch_digest":manifest.parts[index].digest,"index":index+1},
        "stdout_tail":format!("HEAD: {}\nFILES READ: {path}\nTEST-GAMING: no\nVERDICT: ACCEPT\n", manifest.head),
    })
}

/// Build a two-scope join with two passes per scope and one additional seat.
fn join_with_third_seat() -> (ReviewManifest, Value) {
    let manifest = ReviewManifest {
        criteria_digest: String::new(),
        base: "base".into(),
        head: "a".repeat(40),
        parts: [None, Some("integration".into())]
            .into_iter()
            .enumerate()
            .map(|(index, name)| ReviewPart {
                name,
                dependency_digest: String::new(),
                paths: vec![format!("src/{index}.rs")],
                hunks: vec![],
                changed_lines: 1,
                file_count: 1,
                digest: format!("patch-{index}"),
            })
            .collect(),
    };
    let mut sonnet = witness(&manifest, 0, "anthropic", 5);
    sonnet["chosen_leg"]["harness"] = "claude".into();
    sonnet["served_model"] = "claude-sonnet-5-5".into();
    sonnet["witness_kind"] = "cli_reported".into();
    let group = serde_json::json!({
        "manifest": manifest,
        "manifest_digest": manifest.digest(),
        "required_review_pair": true,
        "seats": [
            witness(&manifest, 0, "muse", 1),
            witness(&manifest, 0, "subq", 2),
            witness(&manifest, 1, "muse", 3),
            witness(&manifest, 1, "subq", 4),
            sonnet,
        ],
    });
    (manifest, group)
}

/// Verify the live join and its persisted representation against the same outcome.
fn assert_join(manifest: &ReviewManifest, group: &Value, expected: SeatVerdict) {
    for receipt in [group.clone(), compact_receipt(group)] {
        assert_eq!(
            validate_review_join(&receipt, &manifest.head, &[]),
            Ok(expected)
        );
    }
}

/// S1. A valid positive vote contributes coverage to its exact scope.
#[test]
fn review_part_s1_pass_covers_its_scope() {
    let (manifest, mut group) = join_with_third_seat();
    group["seats"].as_array_mut().unwrap().pop();
    assert_join(&manifest, &group, SeatVerdict::Pass);
    group["seats"].as_array_mut().unwrap().pop();
    assert_join(&manifest, &group, SeatVerdict::Pending);
    group
        .as_object_mut()
        .unwrap()
        .remove("required_review_pair");
    assert_join(&manifest, &group, SeatVerdict::Pass);
}

/// S2. A witnessed change request blocks two passes.
#[test]
fn review_part_s2_request_changes_blocks_two_passes() {
    let (manifest, mut group) = join_with_third_seat();
    for answer in [
        "VERDICT: REQUEST_CHANGES\n",
        "FINDING: The runner said \"could not read the diff\" after opening it.\nVERDICT: REQUEST_CHANGES\n",
    ] {
        group["seats"][4]["stdout_tail"] = answer.into();
        assert_join(&manifest, &group, SeatVerdict::RequestChanges);
    }
}

/// S3. A witnessed FAIL blocks two passes and can decide a join by itself.
#[test]
fn review_part_s3_fail_blocks_two_passes() {
    let (manifest, mut group) = join_with_third_seat();
    group["seats"][4]["verdict"] = "fail".into();
    group["seats"][4]["stdout_tail"] = "VERDICT: FAIL\n".into();
    assert_join(&manifest, &group, SeatVerdict::Fail);
    group["seats"].as_array_mut().unwrap().drain(..4);
    assert_join(&manifest, &group, SeatVerdict::Fail);
}

/// S4. A guard rejection survives compacting even if it rejected an unwitnessed PASS.
#[test]
fn review_part_s4_guard_failure_records_fail_without_a_serving_witness() {
    for guard in ["fail", "halt"] {
        let (manifest, mut group) = join_with_third_seat();
        group["seats"][4]["verdict"] = guard.into();
        assert_join(&manifest, &group, SeatVerdict::Fail);
        group["seats"][4]["served_family"] = Value::Null;
        group["seats"][4]["served_model"] = "unwitnessed".into();
        group["seats"][4]["witness_kind"] = Value::Null;
        assert_join(&manifest, &group, SeatVerdict::Fail);
    }
}

/// S5. A real HALT is a negative vote and is validated like an explicit FAIL.
#[test]
fn review_part_s5_answer_halt_blocks_two_passes() {
    let (manifest, mut group) = join_with_third_seat();
    group["seats"][4]["stdout_tail"] = "VERDICT: HALT\n".into();
    assert_join(&manifest, &group, SeatVerdict::Fail);
    group["seats"][4]["witness_kind"] = Value::Null;
    assert!(validate_review_join(&group, &manifest.head, &[]).is_err());
}

/// S8. Missing evidence supplies no vote, even when the answer or a guard reports FAIL.
#[test]
fn review_part_s8_infrastructure_failure_leaves_an_uncovered_scope() {
    for (answer, stored) in [
        ("Could not run any tools.\nVERDICT: FAIL\n", "fail"),
        ("Could not read the diff.\nVERDICT: REQUEST_CHANGES\n", ""),
        ("No diff was provided.\nVERDICT: PASS\n", "halt"),
        ("Diff was unavailable.\nVERDICT: HALT\n", ""),
        ("Could not run tools.\nVERDICT: FAIL\n", "fail"),
    ] {
        let (manifest, mut group) = join_with_third_seat();
        group["seats"][4]["stdout_tail"] = answer.into();
        group["seats"][4]["verdict"] = stored.into();
        group["seats"].as_array_mut().unwrap().remove(0);
        assert_join(&manifest, &group, SeatVerdict::Pending);
    }
}

/// S9. A recorded absence takes precedence over the apparent answer verdict.
#[test]
fn review_part_s9_recorded_no_review_suppresses_an_answer() {
    for marker in ["no_verdict", "NOREVIEW"] {
        let (manifest, mut group) = join_with_third_seat();
        group["seats"][4]["verdict"] = marker.into();
        group["seats"][4]["stdout_tail"] = "VERDICT: FAIL\n".into();
        assert_join(&manifest, &group, SeatVerdict::Pass);
    }
}

/// S10. Outstanding seats defer approval after two passes.
#[test]
fn review_part_s10_pending_seat_defers_approval() {
    let (manifest, mut group) = join_with_third_seat();
    group["seats"][4]["status"] = "running".into();
    assert_join(&manifest, &group, SeatVerdict::Pending);
}

/// S14. Failed and interrupted records never contribute a vote.
#[test]
fn review_part_s14_failed_run_has_no_vote() {
    for verdict in ["ACCEPT", "FAIL"] {
        let (manifest, mut group) = join_with_third_seat();
        let seats = group["seats"].as_array_mut().unwrap();
        seats.remove(0);
        seats[3]["stdout_tail"] = seats[3]["stdout_tail"]
            .as_str()
            .unwrap()
            .replace("VERDICT: ACCEPT", &format!("VERDICT: {verdict}"))
            .into();
        for (status, code) in [("failed", 1), ("cancelled", 1), ("completed", 1)] {
            group["seats"][3]["status"] = status.into();
            group["seats"][3]["exit_code"] = code.into();
            assert_join(&manifest, &group, SeatVerdict::Pending);
        }
    }
}

/// S15. A vote with invalid scope or witness evidence fails validation.
#[test]
fn review_part_s15_invalid_vote_evidence_is_rejected() {
    let (manifest, mut group) = join_with_third_seat();
    group["seats"][4]["witness_kind"] = Value::Null;
    assert!(validate_review_join(&group, &manifest.head, &[]).is_err());
    group["seats"][4]["witness_kind"] = "response-side-gateway-call-log".into();
    group["seats"][4]["review_group"]["patch_digest"] = "wrong".into();
    assert!(validate_review_join(&group, &manifest.head, &[]).is_err());
}

/// Compact history preserves each spare refusal and its route evidence.
#[test]
fn compact_review_receipt_preserves_spare_refusals() {
    let group = serde_json::json!({"spare_refusals":[
        {"leg":"opencode-go-deepseek-v4-flash","reason":"seat_leg_limited: quota","refusal_run":null},
        {"leg":"claude-sonnet-5-5-high","reason":"not_served_on_host","refusal_run":"run-refused"},
    ]});
    assert_eq!(
        compact_receipt(&group)["spare_refusals"],
        group["spare_refusals"]
    );
}

#[test]
fn split_join_accepts_later_chain_families_without_muse() {
    let manifest = ReviewManifest {
        criteria_digest: String::new(),
        base: "base".into(),
        head: "a".repeat(40),
        parts: [None, Some("integration".into())]
            .into_iter()
            .map(|name| ReviewPart {
                name,
                dependency_digest: String::new(),
                paths: vec!["src/lib.rs".into()],
                hunks: vec![],
                changed_lines: 1,
                file_count: 1,
                digest: "patch".into(),
            })
            .collect(),
    };
    let mut seats = Vec::new();
    for index in 0..manifest.parts.len() {
        seats.push(witness(&manifest, index, "subq", 2 * index + 1));
        let mut alternate = witness(&manifest, index, "deepseek", 2 * index + 2);
        if index == 1 {
            alternate["chosen_leg"] = serde_json::json!({
                "id":"claude-sonnet-5-5-high","family":"claude","harness":"claude"
            });
            alternate["served_family"] = "anthropic".into();
            alternate["served_model"] = "claude-sonnet-5-5".into();
            alternate["witness_kind"] = "cli_reported".into();
        }
        seats.push(alternate);
    }
    let mut group = serde_json::json!({
        "manifest": manifest,
        "manifest_digest": manifest.digest(),
        "seats": seats,
    });
    assert_eq!(
        validate_review_join(&group, &manifest.head, &[]).unwrap(),
        SeatVerdict::Pass
    );
    assert!(validate_review_join(&group, &manifest.head, &["deepseek".into()]).is_err());
    let state = tempfile::tempdir().unwrap();
    assert!(
        publish_review_join(state.path(), &group, &manifest.head, &["deepseek".into()]).is_err()
    );
    assert!(read_review_join(state.path(), &manifest.head)
        .unwrap()
        .is_none());
    publish_review_join(state.path(), &group, &manifest.head, &["openai".into()]).unwrap();
    assert!(read_review_join(state.path(), &manifest.head)
        .unwrap()
        .is_some());
    assert!(validate_review_join(&group, &manifest.head, &["claude".into()]).is_err());
    group["seats"][3]["served_model"] = serde_json::json!("claude-opus-5-5");
    assert!(validate_review_join(&group, &manifest.head, &[]).is_err());
    group["seats"][3]["served_model"] = serde_json::json!("claude-sonnet-5-5");
    group["seats"][1]["chosen_leg"]["id"] = serde_json::json!("other-deepseek");
    assert!(validate_review_join(&group, &manifest.head, &[]).is_err());
}

/// S11. Reuse preserves original witnesses and checks current scope compatibility.
#[test]
fn review_part_s11_reuses_only_unchanged_scopes_and_preserves_original_runs() {
    use crate::review_split::ReviewHunk;
    let parts = (0..3)
        .map(|index| {
            let path = format!("src/{index}.rs");
            ReviewPart {
                name: (index == 2).then(|| "integration".into()),
                dependency_digest: format!("dependency-{index}"),
                paths: vec![path.clone()],
                hunks: (index != 2)
                    .then_some(ReviewHunk {
                        paths: vec![path],
                        patch_start: 0,
                        patch_end: 10,
                        changed_lines: 1,
                    })
                    .into_iter()
                    .collect(),
                changed_lines: 1,
                file_count: 1,
                digest: format!("patch-{index}"),
            }
        })
        .collect();
    let old = ReviewManifest {
        criteria_digest: "criteria".into(),
        base: "base".into(),
        head: "a".repeat(40),
        parts,
    };
    let mut new = old.clone();
    new.head = "b".repeat(40);
    new.parts[1].dependency_digest = "changed-caller".into();
    let prior_seats: Vec<_> = REQUIRED_PART_FAMILIES
        .iter()
        .enumerate()
        .flat_map(|(family_index, family)| {
            let old = &old;
            (0..3).map(move |part| witness(old, part, family, family_index * 3 + part + 1))
        })
        .collect();
    let prior = serde_json::json!({"manifest":old, "seats":prior_seats});
    let reused = reusable_part_receipts(&new, &prior);
    assert_eq!(reused.len(), 2);
    assert!(reused
        .iter()
        .all(|proof| proof["index"] == 1 && proof["record"]["head_sha"] == old.head));
    let mut rejected = prior.clone();
    rejected["seats"][0]["verdict"] = "halt".into();
    let available = reusable_part_receipts(&new, &rejected);
    assert_eq!(available.len(), 1);
    assert_ne!(available[0]["run_id"], rejected["seats"][0]["run_id"]);
    let mut seats: Vec<_> = reused.iter().map(|proof| proof["record"].clone()).collect();
    for (family_index, family) in REQUIRED_PART_FAMILIES.iter().enumerate() {
        seats.push(witness(&new, 1, family, 8 + family_index));
        seats.push(witness(&new, 2, family, 10 + family_index));
    }
    let mut group = serde_json::json!({"manifest":new,"manifest_digest":new.digest(),
        "reuse_manifest":old,"reused":reused,"seats":seats});
    assert_eq!(
        validate_review_join(&group, &new.head, &[]).unwrap(),
        SeatVerdict::Pass
    );
    group["reuse_manifest"]["head"] = "wrong".into();
    assert!(validate_review_join(&group, &new.head, &[]).is_err());
    group["reuse_manifest"] = Value::Null;
    for proof in group["reused"].as_array_mut().unwrap() {
        proof["manifest"] = serde_json::json!(old);
    }
    assert_eq!(
        validate_review_join(&group, &new.head, &[]).unwrap(),
        SeatVerdict::Pass
    );
    new.criteria_digest = "new criteria".into();
    assert!(reusable_part_receipts(&new, &prior).is_empty());
}
