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
    let history = crate::round_progress::round_history(state, item)?;
    let pr_value = json!(pr);
    for record in history.iter().rev().filter(|r| r["round_pr"] == pr_value) {
        if record["native_round"] == true {
            if record["round_cause"] == "review_finding" {
                return Ok(record["round_output"]
                    .as_str()
                    .unwrap_or("")
                    .lines()
                    .filter(|line| crate::pre_review::finding_description(line).is_some())
                    .map(str::to_owned)
                    .collect());
            }
            continue;
        }
        let run = record["run_id"].as_str().unwrap_or("");
        let Ok(dir) = pg_worker_core::run::record::run_dir(state, run) else {
            continue;
        };
        let snapshot = dir.join("round-verdict.json");
        let verdict = if snapshot.exists() {
            crate::round_progress::read_json(&snapshot).map(|saved| saved["verdict"].clone())
        } else {
            crate::round_progress::read_json(Path::new(
                record["round_verdict_file"].as_str().unwrap_or(""),
            ))
        };
        let Ok(verdict) = verdict else { continue };
        let Some(review_item) = crate::round_progress::recorded_item(record) else {
            continue;
        };
        if crate::round_progress::summarize(&verdict, run, review_item, &pr_value).is_err() {
            continue;
        }
        return Ok(verdict["findings"]
            .as_array()
            .map(|all| {
                all.iter()
                    .filter(|f| f["confirmed"] == true)
                    .filter_map(|f| {
                        Some(format!(
                            "{} {}",
                            f["severity"].as_str()?,
                            f["text"].as_str()?
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default());
    }
    Ok(vec![])
}
