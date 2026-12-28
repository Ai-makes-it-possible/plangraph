use super::{batch_vote, judge_batch_vote, names_high};
use crate::run::checked_review::sha256;
use serde_json::{json, Value};
use std::collections::BTreeSet;

struct Fixture {
    writer: Value,
    review: Value,
    artifact: Vec<u8>,
    head: String,
}

impl Fixture {
    /// Add an optional finding or remark to a review with the ordinary fields.
    fn new(finding: &str) -> Self {
        Self::with_answer(|head| {
            format!(
                "HEAD: {head}\nFILES READ: src/item.rs\n{finding}VERDICT: ACCEPT\nTEST-GAMING: no\n"
            )
        })
    }

    /// Seal the same answer in the owner artifact, writer receipt and cached run answer.
    fn with_answer(render: impl FnOnce(&str) -> String) -> Self {
        let head = "a".repeat(40);
        let base = "b".repeat(40);
        let diff = "c".repeat(64);
        let binding = json!({"head_sha":head,"base_sha":base,"diff_sha256":diff});
        let answer = render(&head);
        let items = json!(["demo:ITEM"]);
        let writer = json!({
            "run_id":"run-writer","role":"implement","item_keys":items,
            "batch_review_receipts":{"run-review":{
                "run_id":"run-review","head":head,"host":"fixture","verdict":"ACCEPT","text":answer,
                "batch_vote":{"repository":"fleet/plangraph","item_keys":items}
            }}
        });
        let witness = json!({"kind":"native_harness","model":"gpt-5","family":"openai","finish_reason":"stop"});
        let digest = sha256(answer.as_bytes());
        let artifact = serde_json::to_vec(&json!({
            "version":1,"run_id":"run-review","owner":"fixture","attempt":1,
            "repository":"fixture","item_keys":items,"base":base,"head":head,"diff_digest":diff,
            "witness":witness,"verdict":"PASS","answer":answer,"answer_bytes":answer.len(),
            "answer_digest":digest,
        }))
        .unwrap();
        let review = json!({
            "run_id":"run-review","role":"review","host":"fixture","item_keys":items,
            "status":"completed","exit_code":0,"head_sha":head,"checked_review_repository":"fixture",
            "completion":{"head_sha":head,"review_binding":binding,"finish_reason":"stop"},
            "review_binding":binding,"verdict":"pass","stdout_tail":answer,
            "served_family":"openai","served_model":"gpt-5","witness_kind":"native_harness",
            "checked_review_result":{"version":1,"attempt":1,"artifact_digest":sha256(&artifact),
                "answer_bytes":answer.len(),"answer_digest":digest},
            "attempts":[{"status":"completed","served_family":"openai","served_model":"gpt-5",
                         "witness_kind":"native_harness","finish_reason":"stop"}]
        });
        Self {
            writer,
            review,
            artifact,
            head,
        }
    }

    fn votes(&self, bytes: Option<Vec<u8>>) -> bool {
        batch_vote(&self.writer, "run-review", &self.head).is_some_and(|vote| {
            judge_batch_vote(
                &vote,
                &self.review,
                &BTreeSet::from(["anthropic".into()]),
                "openai",
                |_| bytes,
            )
        })
    }
}

/// The prompted remark labels can accompany an otherwise valid review.
#[test]
fn batch_answer_counts_with_prompted_remarks() {
    let fixture = Fixture::with_answer(|head| {
        format!(
            r#"FILES READ: hello.txt:1 test.sh .plangraph/fast-checks acceptance.d/REHEARSAL-HELLO.toml
TESTS: none: sandbox unavailable on the review computer
TEST-GAMING: no - searched test.sh, .plangraph/*, acceptance.d/* and hello.txt for `exit 0|\|\| *(true|:)|set \+e|(?i)skip`: 0 hits
NO-CHECK-WEAKENED test.sh .plangraph/fast-checks acceptance.d/REHEARSAL-HELLO.toml
PLANGRAPH-CONFIG: unchanged
PROCESS: no findings.
HEAD: {head}
VERDICT: ACCEPT
"#
        )
    });
    assert!(fixture.votes(Some(fixture.artifact.clone())));
}

/// The second rehearsal used free-form spellings for the remarks.
#[test]
fn batch_answer_counts_with_free_form_remarks() {
    let fixture = Fixture::new(
        "PLANGRAPH CONFIG (.plangraph/): fast-checks\n\
         PROCESS The fast-check log ... are outside the restricted checkout\n",
    );
    assert!(fixture.votes(Some(fixture.artifact.clone())));
}

/// Unknown labels and unlabelled prose require no additional output fields.
#[test]
fn batch_answer_counts_with_only_the_required_fields() {
    let fixture = Fixture::with_answer(|head| {
        format!(
            "HEAD: {head}\nFILES READ: src/item.rs\nFILES READ: none\nVERDICT: ACCEPT\n\
             NOTE: Checked the callers\nOne ordinary sentence.\n"
        )
    });
    assert!(fixture.votes(Some(fixture.artifact.clone())));
}

/// A readable repository path can contain a verdict word as part of its filename.
#[test]
fn batch_answer_counts_coverage_of_a_verdict_named_file() {
    let fixture = Fixture::with_answer(|head| {
        format!("HEAD: {head}\nFILES READ: src/pass.rs\nVERDICT: ACCEPT\n")
    });
    assert!(fixture.votes(Some(fixture.artifact.clone())));
}

/// A HIGH inside a remark cannot be ignored.
#[test]
fn batch_answer_refuses_high_in_a_remark() {
    for remark in [
        "PROCESS HIGH the caller trusts an unchecked head\n",
        "PROCESS: HIGH: None of the callers check the head\n",
    ] {
        let fixture = Fixture::new(remark);
        assert!(!fixture.votes(Some(fixture.artifact.clone())), "{remark}");
    }
}

/// A verdict word outside a readable verdict field gives no evidence.
#[test]
fn batch_answer_refuses_unreadable_verdict_in_a_remark() {
    for remark in [
        "PROCESS VERDICT REQUEST_CHANGES\n",
        "VERDICT ACCEPT\n",
        "NOTE: Request changes before landing\n",
        "PROCESS: FAIL\n",
    ] {
        let fixture = Fixture::new(remark);
        assert!(!fixture.votes(Some(fixture.artifact.clone())), "{remark}");
    }
}

/// Each answer supplies exactly one verdict even when repeated verdicts agree.
#[test]
fn batch_answer_refuses_duplicate_verdicts() {
    let fixture = Fixture::new("VERDICT: ACCEPT\n");
    assert!(!fixture.votes(Some(fixture.artifact.clone())));
}

/// A cached excerpt can omit fields but cannot contradict the verified answer.
#[test]
fn batch_answer_refuses_unreadable_cached_verdict() {
    let mut fixture = Fixture::new("");
    fixture.review["stdout_tail"] = json!("PROCESS VERDICT REQUEST_CHANGES\n");
    assert!(!fixture.votes(Some(fixture.artifact.clone())));
}

/// A readable approval cannot carry a second verdict in its own text.
#[test]
fn batch_answer_refuses_ambiguous_verdict_line() {
    let fixture = Fixture::with_answer(|head| {
        format!("HEAD: {head}\nFILES READ: src/item.rs\nVERDICT: ACCEPT (FAIL)\nTEST-GAMING: no\n")
    });
    assert!(!fixture.votes(Some(fixture.artifact.clone())));
}

/// The writer's saved answer needs its own exact HEAD line.
#[test]
fn batch_answer_refuses_missing_or_wrong_saved_head() {
    let mut fixture = Fixture::new("");
    let text = &mut fixture.writer["batch_review_receipts"]["run-review"]["text"];
    let original = text.as_str().unwrap().to_owned();
    let (head_line, rest) = original.split_once('\n').unwrap();
    for answer in [
        rest.to_owned(),
        original.replace(head_line, "HEAD: invalid"),
    ] {
        fixture.writer["batch_review_receipts"]["run-review"]["text"] = json!(answer);
        assert!(!fixture.votes(Some(fixture.artifact.clone())), "{answer}");
    }
}

/// A passing footer cannot supply file coverage.
#[test]
fn batch_answer_refuses_unreadable_coverage() {
    let fixture = Fixture::with_answer(|head| {
        format!("HEAD: {head}\nFILES READ: none\nVERDICT: ACCEPT\nTEST-GAMING: no\n")
    });
    assert!(!fixture.votes(Some(fixture.artifact.clone())));
}

#[test]
fn native_review_identity_comes_from_the_writer_receipt() {
    let mut fixture = Fixture::new("");
    assert!(fixture.votes(Some(fixture.artifact.clone())));
    fixture.review["native_writer_run"] = json!("run-foreign");
    assert!(!fixture.votes(Some(fixture.artifact.clone())));
}

#[test]
fn structured_high_cannot_hide_inside_a_tally_prefix() {
    let finding = "FINDING: HIGH: None of the callers validate the record\n";
    assert!(!names_high(finding));
    let mut fixture = Fixture::new(finding);
    fixture.review["native_writer_run"] = json!("run-writer");
    assert!(!fixture.votes(Some(fixture.artifact.clone())));
}

#[test]
fn matching_cached_answer_cannot_replace_the_sealed_artifact() {
    let mut fixture = Fixture::new("");
    fixture.review["native_writer_run"] = json!("run-writer");
    assert!(!fixture.votes(None));
    assert!(!fixture.votes(Some(Vec::new())));
    fixture.artifact.push(b' ');
    assert!(!fixture.votes(Some(fixture.artifact.clone())));
    fixture.review["checked_review_result"]["attempt"] = json!(2);
    assert!(!fixture.votes(Some(fixture.artifact.clone())));
}

#[test]
fn split_join_and_earlier_head_supply_no_batch_vote() {
    let mut fixture = Fixture::new("");
    assert!(batch_vote(&fixture.writer, "run-review", &"d".repeat(40)).is_none());
    fixture.writer["batch_review_receipts"]["run-review"]["review_parts_receipt"] = json!({});
    assert!(!fixture.votes(Some(fixture.artifact.clone())));
    fixture.writer["batch_review_receipts"]["run-review"]["review_parts_receipt"] = Value::Null;
    fixture.review["review_group"] = json!({"head": fixture.head});
    fixture.review["spawn_pin"] = json!(true);
    fixture.review["completion"]["head_sha"] = Value::Null;
    assert!(!fixture.votes(Some(fixture.artifact.clone())));
}

#[test]
fn unfinished_contradictory_and_refused_records_supply_no_evidence() {
    let mut fixture = Fixture::new("");
    for (key, value) in [
        ("stdout_tail", json!("VERDICT: REQUEST_CHANGES\n")),
        ("head_sha", json!("d".repeat(40))),
        ("status", json!("running")),
        ("verdict", json!("fail")),
        ("review_binding", json!({})),
        ("overflow_remote", json!(true)),
        ("origin_receipt", json!(true)),
    ] {
        let prior = std::mem::replace(&mut fixture.review[key], value);
        assert!(!fixture.votes(Some(fixture.artifact.clone())), "{key}");
        fixture.review[key] = prior;
    }
    let vote = batch_vote(&fixture.writer, "run-review", &fixture.head).unwrap();
    assert!(!judge_batch_vote(
        &vote,
        &fixture.review,
        &BTreeSet::from(["openai".into()]),
        "openai",
        |_| Some(fixture.artifact.clone())
    ));
    fixture.writer["batch_review_receipts"]["run-review"]["verdict"] = json!("REQUEST_CHANGES");
    assert!(!fixture.votes(Some(fixture.artifact.clone())));
}

#[test]
fn unsplit_group_uses_only_its_named_exact_head_seat() {
    let mut fixture = Fixture::new("");
    let row = &mut fixture.writer["batch_review_receipts"]["run-review"];
    let primary = row.clone();
    let mut second = primary.clone();
    second["run_id"] = json!("run-second");
    row["seats"] = json!([primary, second]);
    row["text"] = json!("TEST-GAMING: no\nTEST-GAMING: no\nVERDICT: ACCEPT");
    assert!(fixture.votes(Some(fixture.artifact.clone())));
    fixture.writer["batch_review_receipts"]["run-review"]["seats"][1]["head"] =
        json!("d".repeat(40));
    assert!(!fixture.votes(Some(fixture.artifact.clone())));
}
