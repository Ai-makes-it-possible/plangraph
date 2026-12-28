//! Native writer review routing delegates to the host spawner before opening a seat.
use super::Host;
use serde_json::{json, Value};
use std::{path::Path, process::Command};

/// The route reason shared by sensitive cards and cards that request a pair.
fn requires_pair(plan: &Value) -> bool {
    plan["reasons"].as_array().is_some_and(|reasons| {
        reasons
            .iter()
            .any(|reason| reason == "required_review_pair")
    })
}

impl Host {
    /// A structured empty route is eligible for deferral. Command and admission
    /// failures still enter the normal no-verdict retry path.
    pub(super) fn review_preflight(
        &self,
        command: impl Fn() -> Command,
        clone: &Path,
        card: &mut Value,
        families: &[String],
        head: &str,
    ) -> Result<Option<Value>, String> {
        let route = |card: &Value| {
            let output = command()
                .args(&self.review_cli[1..])
                .arg("--state")
                .arg(&self.state)
                .args(["route", "--card", &card.to_string(), "--role", "review"])
                .args(
                    families
                        .iter()
                        .flat_map(|family| ["--exclude-family", family]),
                )
                .arg("--json")
                .current_dir(clone)
                .output()
                .map_err(|error| error.to_string())?;
            let plan = serde_json::from_slice::<Value>(&output.stdout);
            // The route CLI returns 2 with a structured preview when some legs
            // remain but they cannot fill both independent seats.
            let pair_shortage = output.status.code() == Some(2)
                && card["batch_review"] == true
                && plan.as_ref().is_ok_and(|plan| {
                    requires_pair(plan)
                        && plan["error"] == "two distinct review families unavailable"
                });
            if !output.status.success() && !pair_shortage {
                return Err(format!(
                    "command failed ({}):\nstdout: {}\nstderr: {}",
                    output.status,
                    String::from_utf8_lossy(&output.stdout).trim(),
                    String::from_utf8_lossy(&output.stderr).trim()
                ));
            }
            plan.map_err(|error| format!("review route preview unreadable: {error}"))
        };
        let mut plan = route(card)?;
        if card["batch_review"] == true
            && card["required_review_pair"] != true
            && requires_pair(&plan)
        {
            card["required_review_pair"] = json!(true);
            plan = route(card)?;
        }
        if self.lab.private(Some(&self.repo)) {
            crate::lab::guard_route(&self.lab, Some(&self.repo), &mut plan)
                .map_err(|error| error.into_error_data().message.into_owned())?;
        }
        let legs = plan["legs"]
            .as_array()
            .ok_or("review route preview did not report legs")?;
        if plan["placement"]["overflow_remote"] == true {
            return Ok(None);
        }
        if card["batch_review"] == true && card["required_review_pair"] == true {
            let seats = plan["review_seats"]
                .as_array()
                .ok_or("review route preview did not report the required seats")?;
            if seats.len() < 2 {
                return Err(pg_spawnd::step_runner::BATCH_REVIEW_PAIR_REQUIRED.into());
            }
        }
        if !legs.is_empty() {
            return Ok(None);
        }
        let causes = plan["skipped"].as_array().map_or(&[][..], Vec::as_slice);
        if causes.is_empty() && card["batch_review"] != true {
            return Err("empty review route has no per-leg causes".into());
        }
        let mut result = json!({"status":"deferred_to_batch_seat","head":head,"causes":causes});
        if card["batch_review"] == true {
            let reasons = causes
                .iter()
                .filter_map(|cause| cause["reason"].as_str())
                .collect::<Vec<_>>()
                .join(", ");
            result["reason"] = json!(if reasons.is_empty() {
                "no eligible review seat".into()
            } else {
                pg_worker_core::redact::redact(&reasons)
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ")
            });
        }
        Ok(Some(result))
    }
}
/// Optional card pin with the same audited reason bar as other explicit legs.
pub(super) fn review_override(card: &Value) -> Result<Option<(String, String)>, String> {
    let (leg, reason) = (&card["review_leg"], &card["review_override_reason"]);
    if leg.is_null() && reason.is_null() {
        return Ok(None);
    }
    let leg = leg
        .as_str()
        .filter(|leg| {
            leg.starts_with(|c: char| c.is_ascii_alphanumeric())
                && leg
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"-._".contains(&c))
        })
        .ok_or("review_leg_invalid: expected a registered leg ID")?;
    let reason = reason
        .as_str()
        .map(str::trim)
        .filter(|reason| reason.chars().count() >= 10)
        .ok_or("review_leg_needs_reason: card.review_override_reason must contain at least 10 characters")?;
    Ok(Some((leg.into(), reason.into())))
}
