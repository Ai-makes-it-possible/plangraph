//! Accumulate paged close results and render their operator-facing lines.
use super::Outcome;
use serde_json::{json, Value};
use std::{collections::BTreeMap, fmt::Write as _};

#[derive(Default)]
pub(super) struct ClosePass {
    pub(super) text: String,
    pub(super) merged_not_done: u64,
    pub(super) closed_any: bool,
    pub(super) scan_errors: BTreeMap<String, String>,
    pub(super) deployment_text: String,
    pub(super) deployment_count: Option<usize>,
}

impl ClosePass {
    pub(super) fn collect(
        &mut self,
        require_seats: Option<bool>,
        apply: bool,
        project: Option<&str>,
        mut page: impl FnMut(Value) -> Result<Value, String>,
    ) -> Result<(), String> {
        let mut body = json!({"apply": apply});
        if let Some(require_seats) = require_seats {
            body["require_seats"] = json!(require_seats);
        }
        if let Some(project) = project {
            body["project"] = json!(project);
        }
        loop {
            let result = page(body.clone())?;
            self.merged_not_done += result["merged_not_done"]
                .as_u64()
                .ok_or("keeper reply has no merged_not_done count")?;
            if let Some(errors) = result["scan_errors"].as_object() {
                for (repo, reason) in errors {
                    let reason = reason.as_str().ok_or("keeper scan error is not text")?;
                    self.scan_errors
                        .insert(repo.clone(), reason.replace(['\n', '\t'], " "));
                }
            }
            page_text(&mut self.text, &result);
            self.closed_any |= result["closed"]
                .as_array()
                .is_some_and(|rows| !rows.is_empty());
            if let Some(deployments) = result["deployment_pending"].as_array() {
                *self.deployment_count.get_or_insert(0) += deployments.len();
                for row in deployments {
                    deployment_text(&mut self.deployment_text, row);
                }
            }
            let Some(after) = result["next_after"].as_str() else {
                return if result["next_after"].is_null() {
                    Ok(())
                } else {
                    Err("keeper continuation is not an item key".into())
                };
            };
            if after.is_empty() || body["after"].as_str().is_some_and(|prior| after <= prior) {
                return Err("keeper continuation did not advance".into());
            }
            body["after"] = json!(after);
        }
    }

    pub(super) fn finish(mut self, deployment_only: bool) -> Outcome {
        if deployment_only {
            self.text.clear();
        }
        self.text.push_str(&self.deployment_text);
        if let Some(count) = self.deployment_count {
            let _ = writeln!(self.text, "merged-not-live\t{count}");
        }
        for (repo, reason) in self.scan_errors {
            let _ = writeln!(self.text, "scan-error\t{repo}\t{reason}");
        }
        let merged_not_done = self.merged_not_done;
        if !deployment_only {
            let _ = writeln!(self.text, "merged-not-done\t{merged_not_done}");
        }
        Outcome {
            text: self.text,
            merged_not_done,
        }
    }
}

/// Render the item-level reason of a deployment row.
pub(super) fn deployment_text(text: &mut String, row: &Value) {
    let age = row["age_hours"]
        .as_u64()
        .map_or_else(|| "?".into(), |n| format!("{n}h"));
    let label = match row["reason"].as_str() {
        None | Some("deploy_pending") => "deployment-pending",
        Some(reason) => reason,
    };
    let missing = row["missing"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>()
        .join(",");
    let _ = writeln!(
        text,
        "{label}\t{}\t{age}\t{missing}",
        row["key"].as_str().unwrap_or("?")
    );
}

pub(super) fn part_text(text: &mut String, row: &Value) {
    let _ = writeln!(
        text,
        "merged-part\t{}\t{}\t{}",
        row["key"].as_str().unwrap_or("?"),
        row["pr"],
        row["merge_sha"].as_str().unwrap_or("?")
    );
}

fn page_text(text: &mut String, result: &Value) {
    let rows = |name: &str| result[name].as_array().into_iter().flatten();
    for (label, name) in [("closed", "closed"), ("would-close", "would_close")] {
        for row in rows(name) {
            let heads: Vec<&str> = row["prs"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|p| p["head"].as_str())
                .collect();
            let _ = writeln!(
                text,
                "{label}\t{}\t{}{}",
                row["key"].as_str().unwrap_or("?"),
                heads.join(","),
                flagged(&row["flags"])
            );
        }
    }
    for row in rows("parts") {
        part_text(text, row);
    }
    for row in rows("listed") {
        let _ = writeln!(
            text,
            "listed\t{}\t{}\t{}",
            row["key"].as_str().unwrap_or("?"),
            row["state"].as_str().unwrap_or("?"),
            row["reason"]
                .as_str()
                .unwrap_or("?")
                .replace(['\n', '\t'], " ")
        );
    }
}

/// `\tFLAGGED name: run ids; ...` for the flags a close stored (`seats_missing`), else nothing.
fn flagged(flags: &Value) -> String {
    let Some(flags) = flags.as_object().filter(|f| !f.is_empty()) else {
        return String::new();
    };
    let parts: Vec<String> = flags
        .iter()
        .map(|(name, flag)| {
            let runs: Vec<&str> = flag["run_ids"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            if runs.is_empty() {
                name.clone()
            } else {
                format!("{name}: {}", runs.join(","))
            }
        })
        .collect();
    format!("\tFLAGGED {}", parts.join("; "))
}
