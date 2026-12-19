//! Native writer review routing delegates to the host spawner before opening a seat.
use super::Host;
use serde_json::{json, Value};
use std::{
    path::Path,
    process::{Command, Output},
};

impl Host {
    /// A structured empty route is eligible for deferral. Command and admission
    /// failures still enter the normal no-verdict retry path.
    pub(super) fn review_preflight(
        &self,
        command: &mut Command,
        clone: &Path,
        card: &Value,
        families: &[String],
        head: &str,
    ) -> Result<Option<Value>, String> {
        let output = command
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
        let mut plan = review_plan(output)?;
        if self.lab.private(Some(&self.repo)) {
            crate::lab::guard_route(&self.lab, Some(&self.repo), &mut plan)
                .map_err(|error| error.into_error_data().message.into_owned())?;
        }
        let legs = plan["legs"]
            .as_array()
            .ok_or("review route preview did not report legs")?;
        if !legs.is_empty() || plan["placement"]["overflow_remote"] == true {
            return Ok(None);
        }
        let causes = plan["skipped"]
            .as_array()
            .filter(|causes| !causes.is_empty())
            .ok_or("empty review route has no per-leg causes")?;
        Ok(Some(
            json!({"status":"deferred_to_batch_seat","head":head,"causes":causes}),
        ))
    }
}

fn review_plan(output: Output) -> Result<Value, String> {
    let plan = serde_json::from_slice::<Value>(&output.stdout);
    if output.status.success() {
        return plan.map_err(|error| format!("review route preview unreadable: {error}"));
    }
    if output.status.code() == Some(2) {
        if let Ok(plan) = plan {
            if plan["error"] == crate::dispatch_catalog::NO_ELIGIBLE_LEG
                && plan["legs"].as_array().is_some_and(Vec::is_empty)
                && plan["skipped"]
                    .as_array()
                    .is_some_and(|rows| !rows.is_empty())
            {
                return Ok(plan);
            }
        }
    }
    Err(format!(
        "command failed ({}):\nstdout: {}\nstderr: {}",
        output.status,
        String::from_utf8_lossy(&output.stdout).trim(),
        String::from_utf8_lossy(&output.stderr).trim()
    ))
}

#[cfg(all(test, unix))]
#[test]
fn projected_route_refusal_keeps_the_native_review_deferral_evidence() {
    use std::{os::unix::process::ExitStatusExt, process::ExitStatus};
    let plan = json!({
        "error":crate::dispatch_catalog::NO_ELIGIBLE_LEG, "legs":[],
        "skipped":[{"leg":"fixture","code":"gateway_transport_disabled"}],
    });
    let output = |status, plan: &Value| Output {
        status: ExitStatus::from_raw(status << 8),
        stdout: serde_json::to_vec(plan).unwrap(),
        stderr: b"fixture diagnostic".to_vec(),
    };
    assert_eq!(review_plan(output(2, &plan)).unwrap(), plan);
    assert!(review_plan(output(1, &plan))
        .unwrap_err()
        .contains("fixture diagnostic"));
    assert!(review_plan(output(2, &json!({"error":"adapter refused"}))).is_err());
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
