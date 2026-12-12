//! Save native Codex fix-turn admissions under the same owner and batch round ledger.
use crate::{
    errors::ToolError,
    round_progress::{self, Admission},
};
use serde_json::{json, Value};
use std::path::Path;

#[cfg(test)]
#[path = "native_writer_ledger_tests.rs"]
mod tests;

/// The failure that required the next turn of a native writer session.
pub(crate) enum Evidence<'a> {
    FastCheck(&'a str),
    Review(&'a str),
}

/// Enroll an identified native writer before the host begins its first turn.
pub(crate) fn initial(
    state: &Path,
    card: &Value,
    brief: &str,
    record: &mut Value,
) -> Result<Option<Admission>, ToolError> {
    if record["native_round_ledger"] == true {
        return Ok(None);
    }
    let Some(item) = record["item_key"]
        .as_str()
        .or_else(|| record["item_keys"].get(0).and_then(Value::as_str))
        .map(str::to_owned)
    else {
        return Ok(None);
    };
    let mut card = card.clone();
    if card["batch_key"].is_null() {
        card["batch_key"] = json!(item);
    }
    card["item_key"] = json!(item);
    let args = json!({"role":"implement", "card":card, "prompt":brief});
    let admission = round_progress::admit(state, args.as_object().unwrap())?;
    if admission.fields["round_cause"].is_null() {
        return Ok(None);
    }
    record
        .as_object_mut()
        .unwrap()
        .extend(admission.fields.as_object().unwrap().clone());
    record["item_key"] = json!(item);
    record["native_round_ledger"] = json!(true);
    record["round_pr"] = card["pr"].clone();
    Ok(Some(admission))
}

/// Book the next model fix turn atomically before handing the failure back to the writer.
pub(crate) fn reserve(
    state: &Path,
    record: &mut Value,
    evidence: Evidence<'_>,
    save: impl FnOnce(&Value) -> Result<(), String>,
) -> Result<(), (i32, String)> {
    if record["native_round_ledger"] != true {
        return Ok(());
    }
    let (cause, checks) = match evidence {
        Evidence::FastCheck(output) => ("fast_check", Some(check_count(output))),
        Evidence::Review(_) => ("review_finding", None),
    };
    let run = record["run_id"]
        .as_str()
        .ok_or((6, "native ledger lacks a run ID".into()))?;
    let item = &record["round_item_key"];
    let pr = &record["round_pr"];
    let args = json!({"role":"implement","card":{"item_key":item,"batch_key":record["batch_key"],
        "pr":pr,"round_cause":cause,"failing_checks":checks}});
    let args = args.as_object().unwrap();
    let admission = match round_progress::admit_in_session(state, args, Some(run)) {
        Ok(admission) => admission,
        Err(error) => {
            let host = record["host"].as_str().unwrap_or_default();
            let refusal = round_progress::record_refusal(state, host, args, error)
                .map_err(|error| (6, error.into_error_data().message.into_owned()))?;
            let reason = refusal["reason"]
                .as_str()
                .unwrap_or("round_admission_error")
                .to_owned();
            record["round_stop"] = json!(reason);
            record["round_refusal_id"] = refusal["run_id"].clone();
            return Err((3, reason));
        }
    };
    let mut turn = admission.fields.clone();
    turn["native_round_head"] = record
        .get("final_head")
        .unwrap_or(&record["resume_from"]["head"])
        .clone();
    turn["native_round_admitted_at"] = json!(pg_worker_core::run::finalize::now());
    if let Evidence::Review(text) = evidence {
        let findings: Vec<_> = text
            .lines()
            .filter_map(|line| {
                let (severity, _) = crate::pre_review::finding_with_severity(line)?;
                Some(json!({"severity":severity, "confirmed":true, "text":line.trim()}))
            })
            .collect();
        turn["native_round_verdict"] = json!({"writer_run_id":run,"item_key":item,
            "pr":pr,"verdict":"REQUEST_CHANGES","findings":findings});
        turn["native_review_run_id"] = record["review"]["run_id"].clone();
    }
    if record["native_fix_rounds"].is_null() {
        record["native_fix_rounds"] = json!([]);
    }
    record["native_fix_rounds"]
        .as_array_mut()
        .ok_or((6, "native fix history is invalid".into()))?
        .push(turn);
    save(record).map_err(|error| {
        record["native_fix_rounds"].as_array_mut().unwrap().pop();
        (6, error)
    })
}

/// Extract the affected-check failure count; a gate with no batch summary is one failed check.
fn check_count(output: &str) -> u64 {
    output
        .lines()
        .rev()
        .find_map(|line| {
            line.strip_prefix("AFFECTED ")?
                .split_whitespace()
                .find_map(|field| field.strip_prefix("failed=")?.parse::<u64>().ok())
        })
        .unwrap_or(1)
        .max(1)
}

/// Reuse saved failure evidence when an operator resumes the same failed head.
pub(super) fn resume_evidence(record: &Value) -> Option<Evidence<'_>> {
    if record["native_round_ledger"] != true {
        return None;
    }
    let head = record["resume_from"]["head"].as_str()?;
    let review = &record["review"];
    if review["head"] == head && review["verdict"] == "REQUEST_CHANGES" {
        return review["text"].as_str().map(Evidence::Review);
    }
    let checks = &record["fast_checks"];
    if checks["head"] == head && checks["status"] == "failed" {
        return checks["output"].as_str().map(Evidence::FastCheck);
    }
    let gate = &record["pre_review_gate_failure"];
    if gate["head"] == head {
        return gate["output"].as_str().map(Evidence::FastCheck);
    }
    None
}
