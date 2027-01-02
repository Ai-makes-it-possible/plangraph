use pg_worker_core::batch_steps::BatchSteps;
use serde_json::{json, Value};

const HEAD: &str = "1111111111111111111111111111111111111111";
const FIXED: &str = "2222222222222222222222222222222222222222";

fn sample() -> Value {
    let steps = [
        json!({"type":"claim","items":["demo:EXAMPLE"],"result":{"status":"completed","output":{"claim":"claim-1"}}}),
        json!({"type":"worktree","claim":"claim-1","base":HEAD,"result":{"status":"completed","output":{"worktree":"worktree-1"}}}),
        json!({"type":"write","worktree":"worktree-1","brief":"brief-1","result":{"status":"completed","output":{"head":HEAD,"session":"session-1"}}}),
        json!({"type":"review","head":HEAD,"result":{"status":"completed","output":{"verdict":"request_changes","review":"review-1"}}}),
        json!({"type":"fix","head":HEAD,"session":"session-1","review":"review-1","result":{"status":"completed","output":{"head":FIXED}}}),
        json!({"type":"review","head":FIXED,"result":{"status":"completed","output":{"verdict":"accept","review":"review-2"}}}),
        json!({"type":"fast_checks","head":FIXED,"review":"review-2","result":{"status":"completed","output":{"stamp":"stamp-2"}}}),
        json!({"type":"push","head":FIXED,"stamp":"stamp-2","review":"review-2","result":{"status":"completed","output":{"pr":123}}}),
        json!({"type":"ci_class","head":FIXED,"pr":123,"result":{"status":"completed","output":{"classification":"green","run":456,"attempt":1}}}),
        json!({"type":"train_join","head":FIXED,"pr":123,"run":456,"attempt":1,"result":{"status":"completed","output":{"train":"train-1","manifest":"manifest-1"}}}),
    ];
    let rows: Vec<_> = steps
        .into_iter()
        .enumerate()
        .map(|(index, step)| {
            json!({
                "step": step,
                "stage": {
                    "step_index": index,
                    "attempt": 1,
                    "started_at_ms": 1000 + index * 200,
                    "ended_at_ms": 1100 + index * 200
                }
            })
        })
        .collect();
    json!({"version":1,"repo":"demo","batch_key":"demo-batch","rows":rows})
}

fn validate(value: Value) -> Result<(), String> {
    serde_json::from_value::<BatchSteps>(value)
        .map_err(|err| err.to_string())?
        .validate()
}

fn add_failed_attempt(example: &mut Value, index: usize, reason: &str) {
    let rows = example["rows"].as_array_mut().unwrap();
    let mut failed = rows[index].clone();
    failed["step"]["result"] = json!({"status":"failed","reason":reason});
    rows[index]["stage"]["attempt"] = json!(2);
    rows[index]["stage"]["started_at_ms"] = failed["stage"]["ended_at_ms"].clone();
    rows[index]["stage"]["ended_at_ms"] = json!(1200 + index * 200);
    rows.insert(index, failed);
}

#[test]
fn sample_batch_validates_all_step_types_through_train_join() {
    let example = sample();
    let batch = serde_json::from_value::<BatchSteps>(example.clone()).unwrap();
    batch.validate().unwrap();
    assert_eq!(serde_json::to_value(batch).unwrap(), example);
}

#[test]
fn red_ci_can_end_a_batch() {
    let mut example = sample();
    example["rows"][8]["step"]["result"]["output"]["classification"] = json!("red");
    example["rows"].as_array_mut().unwrap().truncate(9);
    validate(example).unwrap();
}

#[test]
fn red_ci_rejects_a_following_train_join() {
    let mut example = sample();
    example["rows"][8]["step"]["result"]["output"]["classification"] = json!("red");
    assert_eq!(
        validate(example).unwrap_err(),
        "step 9: step out of order or input does not match"
    );
}

#[test]
fn a_batch_rejects_stale_evidence_misordered_steps_and_invalid_stage_rows() {
    for (index, field, bad) in [
        (4, "session", json!("another-session")),
        (6, "review", json!("review-1")),
        (7, "stamp", json!("stamp-1")),
        (7, "review", json!("review-1")),
        (8, "head", json!(HEAD)),
        (9, "run", json!(457)),
    ] {
        let mut example = sample();
        example["rows"][index]["step"][field] = bad;
        assert!(validate(example).is_err(), "step {index} accepted {field}");
    }
    let mut example = sample();
    let (earlier, later) = example["rows"].as_array_mut().unwrap().split_at_mut(4);
    std::mem::swap(&mut earlier[3]["step"], &mut later[0]["step"]);
    assert_eq!(
        validate(example).unwrap_err(),
        "step 3: step out of order or input does not match"
    );

    let mut example = sample();
    example["rows"][2]["stage"]["ended_at_ms"] = json!(0);
    assert!(validate(example).is_err());

    let mut example = sample();
    example["rows"][0]["step"]["result"] = json!({"status":"failed","reason":"claim held"});
    assert!(validate(example).is_err());
}

#[test]
fn claim_retry_validates_through_train_join() {
    let mut example = sample();
    add_failed_attempt(&mut example, 0, "claim held");
    validate(example.clone()).unwrap();

    example["rows"][1]["stage"]["attempt"] = json!(1);
    assert_eq!(
        validate(example).unwrap_err(),
        "invalid stage row for step 0 attempt 2"
    );
}

#[test]
fn fix_retry_resumes_the_review_and_validates_through_train_join() {
    let mut example = sample();
    add_failed_attempt(&mut example, 4, "writer unavailable");
    validate(example.clone()).unwrap();

    example["rows"][6]["stage"]["attempt"] = json!(3);
    assert_eq!(
        validate(example).unwrap_err(),
        "invalid stage row for step 5 attempt 1"
    );
}

#[test]
fn the_tests_cannot_run_before_the_accepting_review() {
    let mut example = sample();
    let rows = example["rows"].as_array_mut().unwrap();
    let (review, tests) = (rows[5]["step"].clone(), rows[6]["step"].clone());
    rows[5]["step"] = tests;
    rows[6]["step"] = review;
    assert_eq!(
        validate(example).unwrap_err(),
        "step 5: step out of order or input does not match"
    );
}

/// A checkpoint as `batch-steps` wrote it before the review order: the tests first, then a
/// review that carries their stamp.
fn version_one(rows_after_review: usize) -> Value {
    let steps = [
        json!({"type":"claim","items":["demo:EXAMPLE"],"result":{"status":"completed","output":{"claim":"claim-1"}}}),
        json!({"type":"worktree","claim":"claim-1","base":HEAD,"result":{"status":"completed","output":{"worktree":"worktree-1"}}}),
        json!({"type":"write","worktree":"worktree-1","brief":"brief-1","result":{"status":"completed","output":{"head":HEAD,"session":"session-1"}}}),
        json!({"type":"fast_checks","head":HEAD,"result":{"status":"completed","output":{"stamp":"stamp-1"}}}),
        json!({"type":"review","head":HEAD,"stamp":"stamp-1","result":{"status":"completed","output":{"verdict":"accept","review":"review-1"}}}),
        json!({"type":"push","head":HEAD,"stamp":"stamp-1","review":"review-1","result":{"status":"completed","output":{"pr":123}}}),
        json!({"type":"ci_class","head":HEAD,"pr":123,"result":{"status":"completed","output":{"classification":"green","run":456,"attempt":1}}}),
        json!({"type":"train_join","head":HEAD,"pr":123,"run":456,"attempt":1,"result":{"status":"completed","output":{"train":"train-1","manifest":"manifest-1"}}}),
    ];
    let rows: Vec<_> = steps
        .into_iter()
        .take(5 + rows_after_review)
        .enumerate()
        .map(|(index, step)| {
            json!({"step": step, "stage": {"step_index": index, "attempt": 1,
                "started_at_ms": 1000 + index * 200, "ended_at_ms": 1100 + index * 200}})
        })
        .collect();
    json!({"version":1,"repo":"demo","batch_key":"demo-batch","rows":rows})
}

#[test]
fn a_completed_version_one_checkpoint_still_validates() {
    validate(version_one(3)).unwrap();
}

#[test]
fn a_version_one_checkpoint_in_flight_reviews_the_same_head_again_then_runs_the_tests() {
    // After its accepted review the order is unknown: a push without the new order is the
    // old completed path, but a resumed run continues with a review of exactly this head.
    let mut resumed = version_one(0);
    let rows = resumed["rows"].as_array_mut().unwrap();
    for (index, step) in [
        json!({"type":"review","head":HEAD,"result":{"status":"completed","output":{"verdict":"accept","review":"review-2"}}}),
        json!({"type":"fast_checks","head":HEAD,"review":"review-2","result":{"status":"completed","output":{"stamp":"stamp-2"}}}),
        json!({"type":"push","head":HEAD,"stamp":"stamp-2","review":"review-2","result":{"status":"completed","output":{"pr":123}}}),
    ]
    .into_iter()
    .enumerate()
    {
        let index = index + 5;
        rows.push(json!({"step": step, "stage": {"step_index": index, "attempt": 1,
            "started_at_ms": 1000 + index * 200, "ended_at_ms": 1100 + index * 200}}));
    }
    validate(resumed).unwrap();

    // Only the tests of the old order, then a review: the same head is reviewed again.
    let mut after_tests = version_one(0);
    after_tests["rows"].as_array_mut().unwrap().truncate(4);
    let index = 4;
    after_tests["rows"].as_array_mut().unwrap().push(json!({
        "step": json!({"type":"review","head":HEAD,"result":{"status":"completed","output":{"verdict":"accept","review":"review-2"}}}),
        "stage": {"step_index": index, "attempt": 1, "started_at_ms": 1800, "ended_at_ms": 1900}}));
    validate(after_tests).unwrap();
}

#[test]
fn a_version_one_review_cannot_follow_another_stamp() {
    let mut example = version_one(3);
    example["rows"][4]["step"]["stamp"] = json!("stamp-other");
    assert!(validate(example).is_err());
}

#[test]
fn red_tests_after_the_accept_lead_back_to_the_repair_then_a_new_review_then_the_tests() {
    const THIRD: &str = "3333333333333333333333333333333333333333";
    let steps = [
        json!({"type":"fast_checks","head":FIXED,"review":"review-2","result":{"status":"completed","output":{"stamp":"","red":"check-1"}}}),
        json!({"type":"fix","head":FIXED,"session":"session-1","review":"check-1","result":{"status":"completed","output":{"head":THIRD}}}),
        json!({"type":"review","head":THIRD,"result":{"status":"completed","output":{"verdict":"accept","review":"review-3"}}}),
        json!({"type":"fast_checks","head":THIRD,"review":"review-3","result":{"status":"completed","output":{"stamp":"stamp-3"}}}),
        json!({"type":"push","head":THIRD,"stamp":"stamp-3","review":"review-3","result":{"status":"completed","output":{"pr":123}}}),
        json!({"type":"ci_class","head":THIRD,"pr":123,"result":{"status":"completed","output":{"classification":"green","run":456,"attempt":1}}}),
        json!({"type":"train_join","head":THIRD,"pr":123,"run":456,"attempt":1,"result":{"status":"completed","output":{"train":"train-1","manifest":"manifest-1"}}}),
    ];
    let mut example = sample();
    let rows = example["rows"].as_array_mut().unwrap();
    rows.truncate(6);
    for (offset, step) in steps.into_iter().enumerate() {
        let index = 6 + offset;
        rows.push(json!({"step":step,"stage":{"step_index":index,"attempt":1,
            "started_at_ms":1000 + index * 200,"ended_at_ms":1100 + index * 200}}));
    }
    validate(example.clone()).unwrap();
    // The red run cannot be pushed as it stands.
    let mut pushed = example;
    pushed["rows"][6]["step"]["result"]["output"]["stamp"] = json!("stamp-2");
    pushed["rows"].as_array_mut().unwrap().truncate(7);
    pushed["rows"].as_array_mut().unwrap().push(json!({"step":
        {"type":"push","head":FIXED,"stamp":"stamp-2","review":"review-2","result":{"status":"completed","output":{"pr":1}}},
        "stage":{"step_index":7,"attempt":1,"started_at_ms":3000,"ended_at_ms":3100}}));
    assert!(validate(pushed).is_err());
}

#[test]
fn failed_attempt_requires_a_nonblank_reason() {
    let mut example = sample();
    add_failed_attempt(&mut example, 0, " \t");
    assert_eq!(
        validate(example).unwrap_err(),
        "step 0: failed attempt requires a reason"
    );
}
