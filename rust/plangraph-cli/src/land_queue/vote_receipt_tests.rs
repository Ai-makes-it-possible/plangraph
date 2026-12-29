use super::*;
use crate::keeper_policy::review_vote::Request;
use pg_worker_core::run::chain_record::{write, Receipt, Vote};
use serde_json::json;

/// Read queue votes using the test checkout's model-family table.
fn read(state: &Path, repository: &str) -> Result<Records, String> {
    super::read(state, None, repository, &crate::test_python::command)
}

fn gate_reason_does_not_vote(reason: &str) {
    let head = "a".repeat(40);
    let answer = format!(
        "NO-CHECK-WEAKENED: deploy/unit.service\nGATE: deploy/unit.service | not weaker | {reason}\nVERDICT: PASS"
    );
    let record = json!({"role":"review","status":"completed","exit_code":0,
        "head_sha":head,"served_family":"anthropic","stdout_tail":answer});
    let votes = count(
        &review(&record, "run-fixture")
            .into_iter()
            .collect::<Vec<_>>(),
        &BTreeSet::new(),
        &BTreeSet::from(["openai".into()]),
        &HashMap::new(),
    );
    assert!(!votes.counting, "{votes:?}");
    assert!(votes.sentences.is_empty(), "{votes:?}");
}

#[test]
fn a_high_finding_in_a_gate_reason_cannot_vote() {
    gate_reason_does_not_vote("This is a high finding");
}

#[test]
fn a_fail_decision_in_a_gate_reason_cannot_vote() {
    gate_reason_does_not_vote("Final decision: FAIL");
}

/// A chain directory alone supplies no seat and does not block other citations.
#[test]
fn keeper_skips_a_writer_without_a_vote() {
    let home = tempfile::tempdir().unwrap();
    let state = home.path();
    fs::create_dir_all(state.join("runs/run-empty/chain")).unwrap();
    save_record(
        state,
        &json!({"run_id":"run-empty","role":"implement","host":"fixture"}),
    );
    let result = serde_json::from_value::<Request>(json!({
        "state":state,"runs":["run-empty"],"key":"demo:ONE","head":"a".repeat(40),"records":[]
    }))
    .unwrap()
    .read()
    .unwrap();
    assert!(result.is_null(), "{result}");
}

/// Both readers accept the same exact-head independent seat and fail closed on corrupt votes.
#[test]
fn queue_and_keeper_read_the_same_exact_head_vote() {
    let home = tempfile::tempdir().unwrap();
    let state = home.path().join(".local/state/plangraph");
    let run = state.join("runs/run-writer");
    let head = "a".repeat(40);
    let base = "b".repeat(40);
    fs::create_dir_all(&run).unwrap();
    fs::write(
        run.join("record.json"),
        json!({
            "run_id":"run-writer","host":"fixture","role":"implement",
            "status":"waiting","final_head":head
        })
        .to_string(),
    )
    .unwrap();
    let receipt = json!({
        "schema":1,"batch_id":"pick-fixture","writer_run_id":"run-writer",
        "repository":"demo/repo","items":[{"key":"demo:ONE","revision":"r1"}],
        "time":"2026-12-26T12:00:00Z","attempt":1,"state":"accepted",
        "head":head,"basis":{"head":head,"base":base},"writer_families":["openai"],
        "seats":[{"computer":"fixture","run_id":"run-review","served_family":"anthropic",
            "served_model":"claude-sonnet-5-6","from":base,"through":head,
            "verdict":"ACCEPT","high":0,"med":0,"low":0,"guarded_paths":"NO-CHECK-WEAKENED: deploy/unit.service"}],
        "waiting":[],"witnesses":{"run-review":"witnessed"}
    });
    let vote: Receipt<Vote> = serde_json::from_value(receipt.clone()).unwrap();
    write(&state, &vote).unwrap();
    fs::write(run.join("chain/vote.json"), receipt.to_string()).unwrap();
    let mut matching = completed_seat(
        "run-review",
        "anthropic",
        "claude-sonnet-5-6",
        &head,
        "native_harness",
    );
    matching["stdout_tail"] = json!(format!(
        "NO-CHECK-WEAKENED: deploy/unit.service\n{}",
        matching["stdout_tail"].as_str().unwrap()
    ));
    save_record(&state, &matching);
    let writers = BTreeSet::from(["openai".into()]);
    let keeper = |head: &str| {
        serde_json::from_value::<Request>(json!({
            "state":state,"runs":["run-review"],"key":"demo:ONE","head":head
        }))
        .unwrap()
        .read()
    };
    let queue = read(&state, "demo/repo").unwrap();
    let votes = queue
        .for_head(
            &head,
            Some("run-writer"),
            &BTreeSet::new(),
            &writers,
            &HashMap::new(),
        )
        .unwrap();
    assert!(votes.counting);
    assert!(!votes.high);
    assert_eq!(keeper(&head).unwrap()[0]["run_id"], "run-review");
    assert_eq!(keeper(&head).unwrap()[0]["witness_kind"], "witnessed");
    let mut unanswered = matching.clone();
    unanswered["run_id"] = json!("run-unanswered");
    unanswered["stdout_tail"] = json!("FILES READ: deploy/unit.service");
    save_record(&state, &unanswered);
    let on_retry = || {
        serde_json::from_value::<Request>(json!({
            "state":state,"runs":["run-unanswered","run-review"],"key":"demo:ONE","head":head
        }))
        .unwrap()
        .read()
    };
    assert_eq!(on_retry().unwrap()[0]["run_id"], "run-review");
    unanswered["stdout_tail"] = json!("HIGH: missed guard");
    save_record(&state, &unanswered);
    assert!(on_retry()
        .unwrap_err()
        .to_string()
        .contains("run-unanswered"));
    fs::remove_dir_all(state.join("runs/run-unanswered")).unwrap();
    matching["rendered_review_answer"] = matching["stdout_tail"].clone();
    matching["attempts"][0]["stdout_tail"] = matching["stdout_tail"].clone();
    for field in ["/rendered_review_answer", "/attempts/0/stdout_tail"] {
        let mut contradictory = matching.clone();
        *contradictory.pointer_mut(field).unwrap() = json!("TEST-GAMING: no\nVERDICT: REJECT");
        save_record(&state, &contradictory);
        assert!(
            read(&state, "demo/repo")
                .unwrap()
                .for_head(
                    &head,
                    Some("run-writer"),
                    &BTreeSet::new(),
                    &writers,
                    &HashMap::new(),
                )
                .unwrap_err()
                .contains("completed review run-review"),
            "{field}"
        );
        assert!(keeper(&head).is_err(), "{field}");
    }
    save_record(&state, &matching);
    assert!(
        read(&state, "Demo/Repo")
            .unwrap()
            .for_head(
                &head,
                Some("run-writer"),
                &BTreeSet::new(),
                &writers,
                &HashMap::new()
            )
            .unwrap()
            .counting
    );
    fs::create_dir_all(state.join("runs/run-empty/chain")).unwrap();
    save_record(
        &state,
        &json!({"run_id":"run-empty","role":"implement","host":"fixture"}),
    );
    let keeper_with_empty = serde_json::from_value::<Request>(json!({
        "state":state,"runs":["run-empty", "run-review"],"key":"demo:ONE","head":head
    }))
    .unwrap()
    .read()
    .unwrap();
    assert_eq!(keeper_with_empty, keeper(&head).unwrap());
    assert!(keeper(&base)
        .unwrap_err()
        .to_string()
        .contains("cited batch review has no accepted vote for this item and head"));
    for broken in [
        json!({"schema":2}),
        json!({"head":base}),
        json!({"writer_families":["anthropic"]}),
        json!({"fetched_from":"fixture"}),
    ] {
        let mut invalid = receipt.clone();
        invalid
            .as_object_mut()
            .unwrap()
            .extend(broken.as_object().unwrap().clone());
        fs::write(run.join("chain/vote.json"), invalid.to_string()).unwrap();
        let queue = read(&state, "demo/repo").unwrap();
        assert!(queue.damaged.contains(&head));
        assert!(keeper(&head)
            .unwrap_err()
            .to_string()
            .contains("accepted chain vote"));
    }
    let mut invalid = receipt.clone();
    invalid["seats"][0]["guarded_paths"] = json!(
        "NO-CHECK-WEAKENED: deploy/unit.service\nGATE: deploy/unit.service | not weaker | Final decision: FAIL"
    );
    fs::write(run.join("chain/vote.json"), invalid.to_string()).unwrap();
    assert!(read(&state, "demo/repo").unwrap().damaged.contains(&head));
    assert!(keeper(&head)
        .unwrap_err()
        .to_string()
        .contains("accepted chain vote"));

    fs::write(
        run.join("record.json"),
        json!({
            "run_id":"run-writer","host":"fixture","role":"implement",
            "origin_receipt":true,"status":"completed","final_head":head
        })
        .to_string(),
    )
    .unwrap();
    fs::write(run.join("chain/vote.json"), receipt.to_string()).unwrap();
    assert!(read(&state, "demo/repo").unwrap().damaged.contains(&head));
    assert!(keeper(&head)
        .unwrap_err()
        .to_string()
        .contains("accepted chain vote"));
    fs::remove_file(run.join("chain/vote.json")).unwrap();
    fs::write(
        run.join("record.json"),
        json!({"run_id":"run-writer","host":"fixture","role":"implement",
            "origin_receipt":true,"status":"running"})
        .to_string(),
    )
    .unwrap();
    chain_record::import(
        &state,
        "run-writer",
        "fixture",
        "vote.json",
        &receipt,
        false,
    )
    .unwrap();
    assert!(read(&state, "demo/repo")
        .unwrap()
        .reviews
        .contains_key(&head));
    assert_eq!(keeper(&head).unwrap()[0]["run_id"], "run-review");
}

/// The independent HIGH survives receipt import, and a raw batch seat cannot vote.
#[test]
fn chain_vote_keeps_standalone_findings_and_requires_the_writer_owner() {
    let home = tempfile::tempdir().unwrap();
    let state = home.path().join(".local/state/plangraph");
    let head = "a".repeat(40);
    let base = "b".repeat(40);
    let reviewer = |run_id, family, answer| {
        json!({"run_id":run_id,"role":"review","host":"fixture","status":"completed",
            "head_sha":head,"exit_code":0,"served_family":family,"stdout_tail":answer})
    };
    let mut raw = reviewer("run-review", "anthropic", "VERDICT: PASS");
    raw["native_writer_run"] = json!("run-writer");
    raw["item_keys"] = json!(["demo:ONE"]);
    save_record(&state, &raw);
    let writers = BTreeSet::from(["openai".into()]);
    let tally = || {
        let rows = read(&state, "demo/repo").unwrap();
        rows.for_head(
            &head,
            Some("run-writer"),
            &BTreeSet::new(),
            &writers,
            &HashMap::new(),
        )
        .unwrap()
    };
    assert!(!tally().counting);
    raw["stdout_tail"] = json!("HIGH: fixture.txt:1 - skips the gate\nVERDICT: REQUEST_CHANGES");
    save_record(&state, &raw);
    assert!(tally().high);
    raw = completed_seat(
        "run-review",
        "anthropic",
        "claude-sonnet-5-6",
        &head,
        "native_harness",
    );
    save_record(&state, &raw);
    save_record(
        &state,
        &reviewer(
            "run-independent",
            "google",
            "HIGH: fixture.txt:1 - this head still leaks state\nVERDICT: REQUEST_CHANGES",
        ),
    );
    assert!(tally().high);
    save_record(
        &state,
        &json!({"run_id":"run-writer","role":"implement","host":"owner",
        "origin_receipt":true,"status":"completed","final_head":head}),
    );
    chain_record::import(
        &state,
        "run-writer",
        "owner",
        "vote.json",
        &json!({
            "schema":1,"batch_id":"run-writer","writer_run_id":"run-writer",
            "repository":"demo/repo","items":[{"key":"demo:ONE","revision":"r1"}],
            "time":"2026-12-26T12:00:00Z","attempt":1,"state":"accepted",
            "head":head,"basis":{"head":head,"base":base},"writer_families":["openai"],
            "seats":[seat("run-review", "anthropic", "claude-sonnet-5-6", &base, &head)],
            "waiting":[],"witnesses":{"run-review":"witnessed"}
        }),
        false,
    )
    .unwrap();
    let votes = tally();
    assert!(votes.counting);
    assert!(votes.high);
}

/// A seat citation identifies just that accepted seat and observes the CLI witness policy.
#[test]
fn keeper_chain_vote_binds_each_citation_and_witness() {
    let state = tempfile::tempdir().unwrap();
    let state = state.path();
    let head = "a".repeat(40);
    let base = "b".repeat(40);
    save_record(
        state,
        &json!({"run_id":"run-writer","role":"implement","final_head":head}),
    );
    for (id, family, model, source) in [
        (
            "run-first",
            "anthropic",
            "claude-sonnet-5-6",
            "native_harness",
        ),
        ("run-second", "google", "gemini-3.1-pro", "cli_reported"),
        (
            "run-unaccepted",
            "anthropic",
            "claude-sonnet-5-6",
            "native_harness",
        ),
    ] {
        save_record(state, &completed_seat(id, family, model, &head, source));
    }
    let receipt = json!({
        "schema":1,"batch_id":"run-writer","writer_run_id":"run-writer",
        "repository":"demo/repo","items":[{"key":"demo:ONE","revision":"r1"}],
        "time":"2026-12-26T12:00:00Z","attempt":1,"state":"accepted",
        "head":head,"basis":{"head":head,"base":base},"writer_families":["openai"],
        "seats":[seat("run-first", "anthropic", "claude-sonnet-5-6", &base, &head),
                 seat("run-second", "google", "gemini-3.1-pro", &base, &head)],
        "witnesses":{"run-first":"witnessed","run-second":"cli_reported"},"waiting":[]
    });
    let directory = state.join("runs/run-writer/chain");
    fs::create_dir_all(&directory).unwrap();
    fs::write(directory.join("vote.json"), receipt.to_string()).unwrap();
    let keeper = |id, allow_cli_reported| {
        serde_json::from_value::<Request>(json!({
        "state":state,"runs":[id],"key":"demo:ONE","head":head,"allow_cli_reported":allow_cli_reported
    })).unwrap().read()
    };
    let first = keeper("run-first", false).unwrap();
    assert_eq!(first.as_array().unwrap().len(), 1);
    assert_eq!(first[0]["run_id"], "run-first");
    assert!(keeper("run-unaccepted", true)
        .unwrap_err()
        .to_string()
        .contains("accepted chain vote"));
    assert!(keeper("run-second", false)
        .unwrap_err()
        .to_string()
        .contains("accepted chain vote"));
    let second = keeper("run-second", true).unwrap();
    assert_eq!(second.as_array().unwrap().len(), 1);
    assert_eq!(second[0]["run_id"], "run-second");
    assert_eq!(second[0]["witness_kind"], "cli_reported");
    assert!(keeper("run-writer", false).unwrap().is_null());
}

/// Store one run in the local fixture mirror.
fn save_record(state: &Path, record: &Value) {
    let directory = state.join("runs").join(record["run_id"].as_str().unwrap());
    fs::create_dir_all(&directory).unwrap();
    fs::write(directory.join("record.json"), record.to_string()).unwrap();
}

/// An accepted exact-head review for the fixture roster.
fn seat(id: &str, family: &str, model: &str, base: &str, head: &str) -> Value {
    json!({"computer":"fixture","run_id":id,"served_family":family,"served_model":model,
        "from":base,"through":head,"verdict":"ACCEPT","high":0,"med":0,"low":0,
        "guarded_paths":""})
}

/// Match the review record behind a receipt to the ordinary Keeper witness contract.
fn completed_seat(id: &str, family: &str, model: &str, head: &str, source: &str) -> Value {
    json!({"run_id":id,"host":"fixture","role":"review","native_writer_run":"run-writer",
        "item_keys":["demo:ONE"],"head_sha":head,"status":"completed","exit_code":0,
        "served_model":model,"served_family":family,"witness_kind":source,"verdict":"pass",
        "chosen_leg":{"id":"fixture-leg"},
        "test_gaming":false,"completion":{"head_sha":head,"finish_reason":"stop"},
        "attempts":[{"status":"completed","served_model":model,"witness_kind":source}],
        "stdout_tail":"TEST-GAMING: no - searched fixture: 0 hits\nVERDICT: ACCEPT"})
}

/// A handover can credit only coverage witnessed in its cited answer.
#[test]
fn stored_review_rule_queue_requires_its_cited_seat_and_coverage() {
    let home = tempfile::tempdir().unwrap();
    let state = home.path();
    let head = "a".repeat(40);
    let base = "b".repeat(40);
    save_record(
        state,
        &json!({"run_id":"run-writer","role":"implement","host":"fixture","final_head":head}),
    );
    let mut cited = seat("run-review", "anthropic", "claude-sonnet-5-6", &base, &head);
    let coverage = "NO-CHECK-WEAKENED: deploy/unit.service";
    cited["guarded_paths"] = json!(coverage);
    let receipt: Receipt<Vote> = serde_json::from_value(json!({
        "schema":1,"batch_id":"run-writer","writer_run_id":"run-writer","repository":"demo/repo",
        "items":[{"key":"demo:ONE","revision":"r1"}],"attempt":1,"time":"2026-12-26T12:00:00Z",
        "state":"accepted","head":head,"basis":{"head":head,"base":base},"writer_families":["openai"],
        "seats":[cited],"waiting":[],"witnesses":{"run-review":"witnessed"}
    })).unwrap();
    write(state, &receipt).unwrap();
    let tally = || {
        read(state, "demo/repo")
            .unwrap()
            .for_head(
                &head,
                Some("run-writer"),
                &BTreeSet::new(),
                &BTreeSet::from(["openai".into()]),
                &HashMap::new(),
            )
            .unwrap()
    };
    assert!(!tally().counting, "missing cited record");
    let mut row = completed_seat(
        "run-review",
        "anthropic",
        "claude-sonnet-5-6",
        &head,
        "native_harness",
    );
    save_record(state, &row);
    assert!(!tally().counting, "receipt-only coverage");
    row["stdout_tail"] = json!(format!(
        "{coverage}\n{}",
        row["stdout_tail"].as_str().unwrap()
    ));
    save_record(state, &row);
    assert!(tally().counting);
    assert_eq!(tally().sentences, sentences(coverage));
}
