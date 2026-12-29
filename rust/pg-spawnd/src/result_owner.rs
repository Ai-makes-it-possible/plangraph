//! Resolve an authenticated request only against the executing owner's current run.
use crate::{
    checked_run_result::{
        scope, sealed_bytes, serving_witness, sha256, verified_answer, REFERENCE, REPOSITORY,
    },
    evidence::regular,
    result_access::{self as access, Assertion, Attempt, Operation},
};
use pg_worker_core::run::{record::run_dir, review_signal::is_origin_copy};
use serde_json::{json, Value};
use std::{
    io::{Read, Write},
    path::Path,
};

/// Read a bounded one-shot assertion on the installed owner boundary.
pub(crate) fn execute(args: &[String], out: &mut dyn Write) -> Result<(), String> {
    if args != ["--stdio"] {
        return Err("usage: pg-spawnd result-owner --stdio".into());
    }
    let mut input = Vec::new();
    std::io::stdin()
        .lock()
        .take(access::MAX_REQUEST as u64 + 1)
        .read_to_end(&mut input)
        .map_err(|_| "result request unreadable")?;
    let config = crate::prompt::config_root();
    let assertion = access::authenticate(&config, &input)?;
    let state = crate::state::resolve_state(None, |key| std::env::var_os(key))?;
    serve(&config, &state, &assertion, out).map_err(str::to_owned)
}

/// Select the exact current attempt and never consult an origin or mirror record.
fn serve(
    config: &Path,
    state: &Path,
    request: &Assertion,
    out: &mut dyn Write,
) -> Result<(), &'static str> {
    let read = || {
        crate::records::read_local_record(state, &request.run_id)
            .map_err(|_| "result run unavailable at owner")
    };
    let record = read()?;
    let attempt = bind(&record, request)?;
    let (body, complete) = match request.operation {
        Operation::Resolve => (Vec::new(), load(state, &record, attempt).is_ok()),
        Operation::Fetch => (load(state, &record, attempt)?, true),
    };
    // A retry, revocation, or source change while reading invalidates the whole reply.
    let now = read()?;
    if bind(&now, request)? != attempt
        || now[REFERENCE] != record[REFERENCE]
        || !same_terminal(&now, &record)
    {
        return Err("result moved while being read");
    }
    access::current(config, request)?;
    let header = serde_json::to_vec(&json!({
        "version":1,"request_id":request.request_id,"owner":request.audience_host,
        "run_id":request.run_id,"generation":request.generation,"attempt":attempt,
        "status":record["status"],"complete":complete,
        "report_type":(!body.is_empty()).then_some("review"),"byte_length":body.len(),
        "digest":(!body.is_empty()).then(|| sha256(&body))
    }))
    .map_err(|_| "result reply encoding failed")?;
    out.write_all(&(header.len() as u32).to_be_bytes())
        .and_then(|()| out.write_all(&header))
        .and_then(|()| out.write_all(&body))
        .and_then(|()| out.flush())
        .map_err(|_| "result reply write failed")
}

/// Compare all terminal facts that authorize the bytes read from the owner.
fn same_terminal(current: &Value, prior: &Value) -> bool {
    scope(current) == scope(prior)
        && [
            "status",
            "exit_code",
            "survivors",
            "review_binding_error",
            "review_binding",
            "completion",
            "item_key",
            "item_keys",
        ]
        .iter()
        .all(|key| current[*key] == prior[*key])
        && current["attempts"]
            .as_array()
            .and_then(|rows| rows.last())
            .and_then(serving_witness)
            == prior["attempts"]
                .as_array()
                .and_then(|rows| rows.last())
                .and_then(serving_witness)
}

/// Verify current run placement, generation, item, head and attempt against the assertion.
fn bind(record: &Value, request: &Assertion) -> Result<Attempt, &'static str> {
    let head = scope(record).ok_or("result review scope is unavailable")?.1;
    let item = &request.scope.item_key;
    let contains = record["item_key"] == item.as_str()
        || record["item_keys"]
            .as_array()
            .is_some_and(|items| items.iter().any(|key| key == item.as_str()));
    if record["run_id"] != request.run_id
        || record["role"] != "review"
        || record["host"] != request.audience_host
        || is_origin_copy(record)
        || !record[REPOSITORY].is_string()
        || record["generation"] != json!(request.generation)
        || head != request.scope.head
        || !contains
    {
        return Err("result owner or scope does not match");
    }
    let attempt = record["attempts"]
        .as_array()
        .filter(|attempts| !attempts.is_empty())
        .map(|attempts| Attempt::AttemptId(attempts.len() as u64))
        .ok_or("result attempt is unavailable")?;
    if request.attempt.is_some_and(|expected| expected != attempt) {
        return Err("result attempt is stale");
    }
    Ok(attempt)
}

/// Read and recheck both digests and the terminal artifact's current scope and witness.
pub(crate) fn load(
    state: &Path,
    record: &Value,
    attempt: Attempt,
) -> Result<Vec<u8>, &'static str> {
    let Attempt::AttemptId(index) = attempt else {
        return Err("result attempt type is unsupported");
    };
    let refused = "checked result evidence is absent or invalid";
    let (base, head, diff, part) = scope(record).ok_or(refused)?;
    let run = record["run_id"].as_str().ok_or(refused)?;
    let dir = run_dir(state, run).map_err(|_| refused)?;
    let active = record["attempts"]
        .as_array()
        .filter(|rows| rows.len() as u64 == index)
        .and_then(|rows| rows.last())
        .ok_or(refused)?;
    let witness = serving_witness(active).ok_or(refused)?;
    let reference = &record[REFERENCE];
    if record["role"] != "review"
        || record["status"] != "completed"
        || record["exit_code"] != 0
        || !record["survivors"].is_null()
        || is_origin_copy(record)
        || !record["review_binding_error"].is_null()
        || (part.is_null() && record["completion"]["review_binding"] != record["review_binding"])
        || reference["version"] != 1
        || reference["attempt"] != index
    {
        return Err(refused);
    }
    regular(&state.join("runs"), true).map_err(|_| refused)?;
    regular(&dir, true).map_err(|_| refused)?;
    let bytes =
        sealed_bytes(&dir.join(format!("checked-review-{index}.json"))).map_err(|_| refused)?;
    if reference["artifact_digest"] != sha256(&bytes) {
        return Err(refused);
    }
    let result: Value = serde_json::from_slice(&bytes).map_err(|_| refused)?;
    let answer = result["answer"].as_str().ok_or(refused)?;
    let expected_items: std::collections::BTreeSet<_> = record["item_keys"]
        .as_array()
        .into_iter()
        .flatten()
        .chain(std::iter::once(&record["item_key"]))
        .filter_map(Value::as_str)
        .collect();
    if result["version"] != 1
        || result["run_id"] != run
        || result["owner"] != record["host"]
        || result["generation"] != record["generation"]
        || result["attempt"] != index
        || result["repository"] != record[REPOSITORY]
        || result["item_keys"] != json!(expected_items)
        || result["base"] != base
        || result["head"] != head
        || result["diff_digest"] != diff
        || &result["part"] != part
        || result["witness"] != witness
        || result["answer_digest"] != reference["answer_digest"]
        || result["answer_digest"] != sha256(answer.as_bytes())
        || result["answer_bytes"] != reference["answer_bytes"]
        || result["answer_bytes"] != answer.len()
    {
        return Err(refused);
    }
    let verdict = verified_answer(record, answer, head).ok_or(refused)?;
    if result["verdict"] != verdict.as_str() {
        return Err(refused);
    }
    Ok(bytes)
}

/// Resolve an admitted seat for the supervisor using the same terminal verification as the wire.
pub(crate) fn local_bytes(state: &Path, observed: &Value) -> Result<Vec<u8>, String> {
    let run = observed["run_id"].as_str().ok_or("review run ID missing")?;
    let current = crate::records::read_local_record(state, run)
        .map_err(|_| "local checked review record missing")?;
    let local = crate::prompt::local_host().ok_or("local review owner identity unavailable")?;
    if current["host"] != local || is_origin_copy(&current) {
        return Err("checked review record is outside the local owner".into());
    }
    for field in [
        "run_id",
        "host",
        "generation",
        "head_sha",
        "review_group",
        "review_binding",
        "item_key",
        "item_keys",
        REPOSITORY,
        REFERENCE,
    ] {
        if current[field] != observed[field] {
            return Err("checked review record changed".into());
        }
    }
    let attempt = current[REFERENCE]["attempt"]
        .as_u64()
        .ok_or("checked review attempt missing")?;
    load(state, &current, Attempt::AttemptId(attempt)).map_err(str::to_owned)
}

/// Return the verified answer together with its admitted scope and serving witness.
pub(crate) fn review_result(state: &Path, observed: &Value) -> Result<Value, String> {
    if is_origin_copy(observed) {
        remote_result(observed)
    } else {
        serde_json::from_slice(&local_bytes(state, observed)?)
            .map_err(|_| "checked review is unreadable".into())
    }
}

/// Match the remote owner reply to the exact attempt and scope observed by the gate.
fn remote_result(observed: &Value) -> Result<Value, String> {
    let missing = "remote review admission is incomplete";
    let run = observed["run_id"].as_str().ok_or(missing)?;
    let (base, head, diff, part) = scope(observed).ok_or(missing)?;
    let item = observed["item_key"]
        .as_str()
        .or_else(|| observed["item_keys"].as_array()?.first()?.as_str())
        .ok_or(missing)?;
    let proof = &observed[REFERENCE];
    if !proof.is_null() && (!proof.is_object() || proof["version"] != 1) {
        return Err("invalid checked review reference".into());
    }
    let value = pg_worker_core::review_split::checked_review(run, item, head)?;
    if value["repository"] != observed[REPOSITORY]
        || value["owner"] != observed["host"]
        || value["generation"] != observed["generation"]
        || value["base"] != base
        || value["diff_digest"] != diff
        || &value["part"] != part
        || (proof.is_object()
            && (value["attempt"] != proof["attempt"]
                || value["artifact_digest"] != proof["artifact_digest"]))
    {
        return Err("remote checked review differs from the admitted scope".into());
    }
    Ok(value)
}

/// Hydrate the existing join evaluator without allowing a registered seat to fall back to a tail.
pub(crate) fn hydrate_join(state: &Path, record: &mut Value) -> Option<Value> {
    if !crate::checked_run_result::requires_checked(record) {
        crate::review_health::retain_answer(state, record);
        return None;
    }
    let answer = if pg_worker_core::review_text::completed_seat(record) {
        review_result(state, record)
    } else {
        Err("checked review is incomplete".into())
    };
    record["stdout_tail"] = Value::Null;
    match answer {
        Ok(checked) => {
            record["rendered_review_answer"] = checked["answer"].clone();
            return Some(checked);
        }
        Err(_) => {
            record["rendered_review_answer"] = Value::Null;
            record["review_status"] = json!("no_verdict");
        }
    }
    None
}

/// Keep the checked envelope only for the caller evaluating this review.
pub(crate) fn discard_checked_seats(result: &mut Value) {
    if let Some(fields) = result.as_object_mut() {
        fields.remove("checked_seat");
        fields.remove("vote_reuse");
        fields.remove("vote_waiting_seats");
    }
    if let Some(seats) = result["seats"].as_array_mut() {
        for seat in seats.iter_mut().filter_map(Value::as_object_mut) {
            seat.remove("checked_seat");
            seat.remove("vote_reuse");
        }
    }
}
