//! What one finished attempt of an admitted seat proves, before and after its result is
//! published. The run record is still running here, so the attempt's status is passed in.
use super::{said, validated, SCOPE};
use crate::checked_run_result::{
    admit_with_repository, log_lost_append, repository, serving_witness, verified_answer,
    REPOSITORY,
};
use pg_worker_core::{
    review_finding::with_findings,
    review_split::SeatVerdict,
    review_text::classify_answer,
    run::record::{RunRecord, Status},
};
use serde_json::{json, Value};
use std::path::Path;

/// Give a seat without its own checkout dispatch (OpenCode) the checked-result enrollment,
/// when it ended normally, names a verdict and left its checkout at the admitted head. A cut or
/// unwitnessed answer gets no completion binding, so the fallback leg stays eligible.
pub(crate) fn enroll(state: &Path, record: &mut RunRecord, card: &Value, status: Status) {
    let value = record.to_value();
    let binding = &value[SCOPE]["binding"];
    let (Some(head), Some(cwd)) = (binding["head_sha"].as_str(), value["cwd"].as_str()) else {
        return;
    };
    let ended = value["attempts"]
        .as_array()
        .and_then(|attempts| attempts.last())
        .and_then(serving_witness)
        .is_some();
    if status != Status::Completed || !ended || !value["review_binding"].is_null() {
        return;
    }
    let Ok(answer) = crate::review_artifacts::review_text(state, &value) else {
        return;
    };
    let cwd = Path::new(cwd);
    let mut bound = value.clone();
    bound["head_sha"] = json!(head);
    if verified_answer(&bound, &answer, head).is_none()
        || crate::cli_review::verify_completion(cwd, None, head, binding).is_err()
    {
        return;
    }
    bound["review_binding"] = binding.clone();
    admit_with_repository(&mut bound, cwd, || repository(card, cwd));
    for key in [
        "head_sha",
        "review_binding",
        REPOSITORY,
        "checked_review_paths",
        "checked_review_gap",
    ] {
        record.set(key, bound[key].clone());
    }
    record.set(
        "completion",
        json!({"head_sha":head,"review_binding":binding}),
    );
}

/// An admitted seat failed its review when its log lost an append, so the answer may be an
/// earlier one, or when it passes without one checked finding. The fallback stays eligible.
pub(crate) fn reject_unusable(state: &Path, record: &mut RunRecord, status: Status) {
    let value = record.to_value();
    if status != Status::Completed || !value["request"]["verdict_binding"].is_object() {
        return;
    }
    let why = if log_lost_append(value.get("events")) {
        "live_log_incomplete"
    } else {
        let Ok(answer) = crate::review_artifacts::review_text(state, &value) else {
            return;
        };
        let passed = classify_answer(&value, &answer).is_some_and(|decision| {
            with_findings(decision, &said(&answer)).verdict() == SeatVerdict::Pass
        });
        if !passed || validated(&value, &answer) {
            return;
        }
        "no_validated_finding"
    };
    record.set("review_result", json!(why));
    record.set("verdict", json!("no_verdict"));
    record.set("review_verdict", Value::Null);
    record.set("completion", Value::Null);
}
