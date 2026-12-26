//! Native review record fields shared by legacy and batch writer execution.
use serde_json::{json, Value};

/// Project the current round's parsed protocol and quote every answer by seat.
pub(crate) fn joined_answers(head: &str, verdict: &str, rows: &[Value]) -> String {
    use std::{collections::BTreeSet, fmt::Write};
    let mut text = String::new();
    let mut seen = BTreeSet::new();
    for row in rows.iter().filter(|row| row["reused"] != true) {
        for line in
            pg_worker_core::review_split::unquoted_lines(row["text"].as_str().unwrap_or_default())
        {
            if (pg_worker_core::review_text::finding_head(line).is_some_and(|(severity, _)| {
                matches!(
                    severity,
                    "HIGH" | "MED" | "LOW" | "P1" | "P2" | "NEW-REQ" | "PROCESS"
                )
            }) || line.starts_with("FINDING-RESOLVED "))
                && seen.insert(line)
            {
                let _ = writeln!(text, "{line}");
            }
        }
    }
    for row in rows {
        let _ = writeln!(text, "\nReview seat {} ({})", row["run_id"], row["leg"]);
        for line in row["text"].as_str().unwrap_or_default().lines() {
            let _ = writeln!(text, "> {line}");
        }
    }
    let _ = writeln!(text, "\nHEAD: {head}\nVERDICT: {verdict}");
    text
}

/// Prior rounds numbered their own findings, so only fresh seats supply dispositions here.
#[test]
fn native_review_join_keeps_reused_dispositions_as_quoted_evidence() {
    let prior = "FINDING-RESOLVED 1 | prior round evidence";
    let current = "FINDING-RESOLVED 2 | current round evidence";
    let rows = [
        json!({"run_id":"run-prior","text":prior,"reused":true}),
        json!({"run_id":"run-current","text":current}),
    ];
    let text = joined_answers("head", "ACCEPT", &rows);
    assert!(text.contains(&format!("> {prior}")));
    let dispositions: Vec<_> = pg_worker_core::review_split::unquoted_lines(&text)
        .filter(|line| line.starts_with("FINDING-RESOLVED "))
        .collect();
    assert_eq!(dispositions, [current]);
}

/// Save the latest review and its per-seat witness status in the round history.
pub(crate) fn record_review(record: &mut Value, review: Value) {
    record["review_rounds"] = json!(record["review_rounds"].as_u64().unwrap_or(0) + 1);
    let mut summary = json!({"head":review["head"], "run_id":review["run_id"], "verdict":review["verdict"],
        "host":review["host"], "leg":review["leg"], "harness":review["harness"],
        "review_base":record["review_base"], "accepted_at":review["accepted_at"]});
    if let Some(comparisons) = review.get("review_comparisons") {
        summary["review_comparisons"] = comparisons.clone();
    }
    if let Some(proof) = review.get("review_parts_receipt") {
        summary["review_parts_receipt"] = proof.clone();
    }
    if let Some(group) = review.get("seat_group") {
        summary["seat_group"] = group.clone();
        summary["seat_run_ids"] = review["seat_run_ids"].clone();
        if let Some(seats) = review["seats"].as_array() {
            summary["seats"] = json!(seats
                .iter()
                .map(|seat| {
                    let mut summary = json!({
                        "run_id":seat["run_id"], "leg":seat["leg"], "host":seat["host"],
                        "verdict":seat["verdict"], "accepted_at":seat["accepted_at"],
                        "witness_kind":seat["witness_kind"],
                    });
                    if let Some(note) = seat.get("family_note") {
                        summary["family_note"] = note.clone();
                    }
                    summary
                })
                .collect::<Vec<_>>());
        }
        if let Some(replaced) = review.get("replaced_run") {
            summary["replaced_run"] = replaced.clone();
        }
    }
    record["review"] = review;
    if record["reviews"].as_array().is_none() {
        record["reviews"] = json!([]);
    }
    record["reviews"].as_array_mut().unwrap().push(summary);
}

/// Preserve the seat evidence and writer identity for the exact accepted head.
pub(crate) fn record_head_acceptance(record: &mut Value, head: &str) -> bool {
    let review = &record["review"];
    let seat_runs = if let Some(comparisons) = review["review_comparisons"].as_array() {
        let mut seen = std::collections::BTreeSet::new();
        comparisons
            .iter()
            .map(|seat| {
                let id = seat["run_id"].as_str()?;
                (seat["verdict"] == "ACCEPT"
                    && seat["head"]
                        .as_str()
                        .is_some_and(pg_worker_core::lane_delete::valid_sha)
                    && pg_worker_core::run::record::valid_run_id(id)
                    && seen.insert(id))
                .then(|| id.to_owned())
            })
            .collect::<Option<Vec<_>>>()
            .filter(|ids| !ids.is_empty())
    } else if review["seat_group"].is_string() {
        crate::native_writer_host::review_group::run_ids(review).ok()
    } else {
        review["run_id"]
            .as_str()
            .filter(|id| pg_worker_core::run::record::valid_run_id(id))
            .map(|id| vec![id.to_owned()])
    };
    if let Some(seat_runs) = seat_runs.filter(|_| review["head"] == head) {
        let accepted_at = pg_worker_core::run::finalize::now();
        let mut acceptance = json!({"head":head, "accepted_at":accepted_at, "seat_runs":seat_runs});
        if let (Some(session_id), Some(cwd)) =
            (record["session_id"].as_str(), record["cwd"].as_str())
        {
            acceptance["writer"] = json!({"session_id":session_id, "cwd":cwd});
        }
        let summary = record["reviews"]
            .as_array_mut()
            .unwrap()
            .last_mut()
            .unwrap();
        summary["head_acceptance"] = acceptance;
        return true;
    }
    false
}

/// Parse an independent answer's finding counts and guarded-path statement.
pub(crate) fn seat_evidence(text: &str) -> Value {
    use pg_worker_core::run::chain_record::Counts;
    let mut counts = Counts::default();
    let mut guarded = None;
    for line in pg_worker_core::review_split::unquoted_lines(text) {
        if let Some((severity, _)) = pg_worker_core::review_text::finding_head(line) {
            match severity {
                "HIGH" | "P1" => counts.high += 1,
                "MED" | "P2" => counts.med += 1,
                "LOW" => counts.low += 1,
                _ => {}
            }
        }
        if let Some(sentence) = line
            .strip_prefix("GUARDED PATHS: ")
            .filter(|text| !text.is_empty())
        {
            guarded = Some(pg_worker_core::redact::redact(sentence));
        }
    }
    json!({"findings":counts,"guarded_path_sentence":guarded})
}

/// Resolve the canonical repository before paying for a seat on a local mirror.
pub(crate) fn vote_repository(repo: &std::path::Path) -> Result<String, String> {
    use pg_worker_core::lane_repo;
    let canonical = |name: &str| {
        name.split_once('/').is_some_and(|(owner, repo)| {
            !owner.is_empty() && !repo.is_empty() && !repo.contains('/')
        })
    };
    let origin = lane_repo::destination(repo, "origin")?;
    if !origin.host.is_empty() && canonical(&origin.path) {
        return Ok(origin.path);
    }
    let entries = crate::prompt::repos();
    if let Some(id) = crate::checked_run_result::repository_in(&Value::Null, repo, &entries) {
        if let Some(remote) = lane_repo::parse(&entries[&id].remote) {
            if !remote.host.is_empty() && canonical(&remote.path) {
                return Ok(remote.path);
            }
        }
        if canonical(&id) {
            return Ok(id);
        }
    }
    Err("native review needs a configured owner/name for its vote repository".into())
}

/// Write the vote owned by this review step in the writer's chain directory.
pub(crate) fn save_vote(
    state: &std::path::Path,
    repository: String,
    writer: &Value,
    head: &str,
    result: &Value,
) -> Result<(), String> {
    use pg_worker_core::run::chain_record::{self, Item, Range, Run, Seat, Vote, WaitingSeat};
    let basis = &writer["review_base"];
    let writer_id = writer["run_id"]
        .as_str()
        .ok_or("vote needs its writer run id")?;
    let item_keys = writer["item_keys"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_else(|| std::slice::from_ref(&writer["item_key"]));
    let items = item_keys
        .iter()
        .filter_map(|key| key.as_str())
        .map(|key| Item {
            key: key.into(),
            revision: writer["item_revisions"][key].as_u64(),
        })
        .collect();
    let run = Run {
        batch_id: writer["pick_id"].as_str().unwrap_or(writer_id).into(),
        writer_run_id: writer_id.into(),
        repository,
        items,
    };
    let range = |row: &Value| Range {
        base: row["comparison_base"]
            .as_str()
            .or_else(|| basis["diff_base"].as_str())
            .unwrap_or_default()
            .into(),
        head: row["comparison_head"]
            .as_str()
            .or_else(|| row["head"].as_str())
            .unwrap_or(head)
            .into(),
    };
    let mut seats = Vec::new();
    let mut waiting = Vec::new();
    let mut pending = vec![result];
    while let Some(row) = pending.pop() {
        if let Some(incomplete) = row.get("incomplete_review") {
            pending.push(incomplete);
        }
        let nested = row["review_comparisons"]
            .as_array()
            .or_else(|| row["seats"].as_array());
        if let Some(rows) = nested {
            pending.extend(rows.iter().rev());
        } else if let (Some(computer), Some(id), Some(family), Some(verdict)) = (
            row["host"].as_str(),
            row["run_id"].as_str(),
            row["reader_family"].as_str(),
            row["verdict"].as_str(),
        ) {
            if matches!(verdict, "ACCEPT" | "REQUEST_CHANGES") {
                let evidence = &row["vote_evidence"];
                seats.push(Seat {
                    computer: computer.into(),
                    run_id: id.into(),
                    served_family: family.into(),
                    range: range(row),
                    verdict: verdict.into(),
                    findings: serde_json::from_value(evidence["findings"].clone())
                        .unwrap_or_default(),
                    guarded_path_sentence: evidence["guarded_path_sentence"]
                        .as_str()
                        .map(str::to_owned),
                });
            }
        }
        if matches!(
            row["status"].as_str(),
            Some("deferred_to_batch_seat" | "base_stale")
        ) {
            let next_try = row["next_try"]
                .as_f64()
                .and_then(|seconds| {
                    chrono::DateTime::from_timestamp_millis((seconds * 1000.0) as i64)
                })
                .unwrap_or_else(|| chrono::Utc::now() + chrono::Duration::minutes(1));
            waiting.push(WaitingSeat {
                range: range(row),
                position: row["position"].as_u64().unwrap_or(1) as u8,
                reason: pg_worker_core::redact::redact(
                    row["reason"]
                        .as_str()
                        .unwrap_or("waiting for an admitted reader"),
                ),
                next_try,
            });
        }
    }
    let (status, reason) = match result["verdict"].as_str() {
        Some("ACCEPT") if waiting.is_empty() && !seats.is_empty() => ("accepted", None),
        Some("REQUEST_CHANGES") => (
            "request_changes",
            Some("reviewer findings require a disposition"),
        ),
        _ if !waiting.is_empty() => ("waiting", Some(waiting[0].reason.as_str())),
        _ => (
            "refused",
            Some(
                result["reason"]
                    .as_str()
                    .unwrap_or("a complete vote is unavailable"),
            ),
        ),
    };
    let status = status.to_owned();
    let reason = reason.map(pg_worker_core::redact::redact);
    chain_record::write(
        state,
        run,
        status,
        reason,
        Vote {
            exact_head: head.into(),
            basis: basis.clone(),
            seats,
            waiting,
        },
    )
    .map_err(|error| format!("write chain vote: {error}"))
}
