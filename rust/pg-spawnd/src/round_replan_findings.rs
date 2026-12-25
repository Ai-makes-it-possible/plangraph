//! Read the latest validated review findings for a replan.
use crate::errors::ToolError;
use serde_json::json;
use std::path::Path;

/// The confirmed findings of the latest validated review round of `item` on `pr`, verbatim,
/// `<SEVERITY> <text>`. The rounds are the admission's own history (voided and refused attempts
/// left out); a round whose verdict is missing or invalid is skipped for the one before it.
pub(crate) fn last_round_findings(
    state: &Path,
    item: &str,
    pr: Option<&str>,
) -> Result<Vec<String>, ToolError> {
    Ok(recent_review_findings(state, item, pr, 1)?
        .pop()
        .unwrap_or_default())
}

/// Return up to `limit` validated review rounds in chronological order.
pub(super) fn recent_review_findings(
    state: &Path,
    item: &str,
    pr: Option<&str>,
    limit: usize,
) -> Result<Vec<Vec<String>>, ToolError> {
    let history = crate::round_progress::round_history(state, item)?;
    let pr_value = json!(pr);
    let mut rounds: Vec<_> = history
        .iter()
        .rev()
        .filter(|record| record["round_pr"] == pr_value)
        .filter_map(|record| review_findings(state, record, &pr_value))
        .take(limit)
        .collect();
    rounds.reverse();
    Ok(rounds)
}

/// Decode one review using the ledger's saved native output or its validated exact verdict.
fn review_findings(
    state: &Path,
    record: &serde_json::Value,
    pr: &serde_json::Value,
) -> Option<Vec<String>> {
    if record["native_round"] == true {
        return (record["round_cause"] == "review_finding").then(|| {
            record["round_output"]
                .as_str()
                .unwrap_or_default()
                .lines()
                .filter(|line| crate::pre_review::finding_description(line).is_some())
                .map(str::to_owned)
                .collect()
        });
    }
    let run = record["run_id"].as_str()?;
    let dir = pg_worker_core::run::record::run_dir(state, run).ok()?;
    let snapshot = dir.join("round-verdict.json");
    let verdict = if snapshot.exists() {
        crate::round_progress::read_json(&snapshot).ok()?["verdict"].clone()
    } else {
        crate::round_progress::read_json(Path::new(record["round_verdict_file"].as_str()?)).ok()?
    };
    let item = crate::round_progress::recorded_item(record)?;
    crate::round_progress::summarize(&verdict, run, item, pr).ok()?;
    Some(
        verdict["findings"]
            .as_array()?
            .iter()
            .filter(|finding| finding["confirmed"] == true)
            .filter_map(|finding| {
                Some(format!(
                    "{} {}",
                    finding["severity"].as_str()?,
                    finding["text"].as_str()?
                ))
            })
            .collect(),
    )
}
