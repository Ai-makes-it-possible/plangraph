//! Sort the watched preview of reconcile-merged into routing proposals, refusals and duties.
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

/// Build the batch: a missing deployment is a duty with its own count, not a refusal to close.
pub(super) fn batch(report: &Value, count: u64, alert: bool) -> Result<Value, String> {
    let close = report["would_close"]
        .as_array()
        .ok_or("missing close proposals")?;
    let listed = report["listed"]
        .as_array()
        .ok_or("missing refused proposals")?;
    if count != (close.len() + listed.len()) as u64 {
        return Err("merged count does not match the proposal rows".into());
    }
    let undeployed: BTreeSet<&str> = report["deployment_pending"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| row["key"].as_str())
        .collect();
    let mut proposals: Vec<Value> = close
        .iter()
        .map(|row| json!({"action": "CLOSE", "item": row}))
        .collect();
    let mut refusals = BTreeMap::new();
    let mut duties = Vec::new();
    let mut proof_missing = Vec::new();
    for row in listed {
        let reason = row["reason"].as_str().ok_or("missing refusal reason")?;
        if let Some(points) = missing_points(reason) {
            let mut row = row.clone();
            row["state"] = json!("merged, proof missing");
            row["missing_points"] = json!(points);
            proof_missing.push(row);
            continue;
        }
        let tag = tag(reason);
        // The owner's hold on a unit is one way a deployment is missing.
        let held =
            tag == "owner_hold" && row["key"].as_str().is_some_and(|k| undeployed.contains(k));
        if tag == "deploy_pending" || held {
            duties.push(row);
            continue;
        }
        *refusals.entry(tag).or_insert(0usize) += 1;
        let action = match tag {
            "decision_merge_only" => "CLOSE",
            "unmerged_work_or_lanes_unknown" => "SLICE-OPEN",
            "seats_missing" | "owner_hold" => continue,
            _ => "RESCOPE",
        };
        proposals.push(json!({"action": action, "item": row}));
    }
    Ok(
        json!({"merged_not_done": count, "alert": alert, "refusals": refusals,
              "proposals": proposals, "deployment_pending": duties,
              "deployment_pending_count": duties.len(),
              "proof_missing": proof_missing,
              "proof_missing_count": proof_missing.len(),
              "close_proof_shadow": report["close_proof_shadow"],
              // The oversight alarm on overdue merges reads these two from the state file.
              "merged_open": report["merged_open"],
              "merged_open_unread": report["merged_open_unread"],
              // Named for the reader of the hourly report: what was not read, and what moved on.
              "unread_projects": report["unread_projects"],
              "moved_projects": report["moved_projects"]}),
    )
}

/// Get the names carried by an explicit Keeper proof refusal.
pub(super) fn missing_points(reason: &str) -> Option<Vec<&str>> {
    let reason = reason
        .strip_prefix("evidence_unverified: ")
        .unwrap_or(reason);
    let reason = reason
        .split_once(" | ")
        .map_or(reason, |(points, _)| points);
    Some(
        reason
            .strip_prefix("proof_missing: ")?
            .split("; ")
            .collect(),
    )
}

/// Name the kind of a refusal from the Keeper's `code: detail` text.
fn tag(reason: &str) -> &str {
    let (code, detail) = reason.split_once(": ").unwrap_or((reason, ""));
    let tag = detail.split(':').next().unwrap_or_default();
    match code {
        "coverage" | "same_family" | "family_unknown" => "seats_missing",
        "evidence_unverified" if detail.starts_with("NO-WITNESS ") => "seats_missing",
        _ if !tag.is_empty() && tag.bytes().all(|b| b.is_ascii_lowercase() || b == b'_') => tag,
        _ => code,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Missing proofs remain visible in saved pass state without a manual routing proposal.
    #[test]
    fn the_state_file_lists_the_missing_points() {
        let report = json!({
            "would_close": [],
            "listed": [{"key":"demo:GOAL","reason":"proof_missing: Alpha; Beta | watch on node-a until noon"}],
            "close_proof_shadow": [{"key":"demo:TRIAL","state":"would refuse","reason":"proof_missing: Gamma"}],
        });
        let state = batch(&report, 1, false).unwrap();
        assert_eq!(state["proof_missing_count"], 1);
        assert_eq!(state["proof_missing"][0]["key"], "demo:GOAL");
        assert_eq!(
            state["proof_missing"][0]["missing_points"],
            json!(["Alpha", "Beta"])
        );
        assert_eq!(state["refusals"], json!({}));
        assert_eq!(state["proposals"], json!([]));
        assert_eq!(state["close_proof_shadow"][0]["state"], "would refuse");
    }

    /// A hold the deploy scan found is a duty; any other hold stays a refusal.
    #[test]
    fn a_held_deployment_is_a_duty() {
        let report = json!({
            "would_close": [],
            "listed": [
                {"key":"demo:A","reason":"evidence_unverified: owner_hold: reader:pg-feeder.timer"},
                {"key":"demo:B","reason":"evidence_unverified: owner_hold: fixture"},
            ],
            "deployment_pending": [{"key":"demo:A"}],
            "merged_open": [{"key":"demo:A"}],
            "merged_open_unread": ["demo:B"],
            "unread_projects": ["cold"],
            "moved_projects": ["demo"],
        });
        let batch = batch(&report, 2, false).unwrap();
        assert_eq!(batch["merged_open"], report["merged_open"]);
        assert_eq!(batch["unread_projects"], report["unread_projects"]);
        assert_eq!(batch["moved_projects"], report["moved_projects"]);
        assert_eq!(batch["merged_open_unread"], report["merged_open_unread"]);
        assert_eq!(batch["deployment_pending_count"], 1);
        assert_eq!(batch["deployment_pending"][0]["key"], "demo:A");
        assert_eq!(batch["refusals"], json!({"owner_hold":1}));
        assert_eq!(batch["proposals"], json!([]));
    }
}
