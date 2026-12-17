//! Native writer review routing delegates to the host spawner before opening a seat.
use super::Host;
use pg_worker_core::batch_steps::{ReviewRouteCause, ReviewRouteKind, ReviewRouteStage};
use serde_json::{json, Value};
use std::{path::Path, process::Command, time::Duration};

/// The read-only preview either permits dispatch or explains the unseated head.
pub(super) enum ReviewPreflight {
    Ready,
    Deferred(ReviewRouteCause),
}

/// Carry a cause over the native driver's existing review envelope.
pub(super) fn deferred(head: &str, cause: ReviewRouteCause) -> Value {
    json!({"status":crate::native_writer::REVIEW_DEFERRED,"head":head,"cause":cause})
}

/// Read a structured refusal from the invoked command's stdout.
pub(super) fn refusal(payload: &Value, stage: ReviewRouteStage) -> Option<ReviewRouteCause> {
    let cause: ReviewRouteCause = serde_json::from_value(payload["cause"].clone()).ok()?;
    (payload["status"] == "review_route_refusal" && cause.stage == stage && cause.valid())
        .then_some(cause)
}

/// Preserve redacted transport diagnostics without deriving policy from them.
pub(super) fn infrastructure(
    stage: ReviewRouteStage,
    reason: &str,
    diagnostic: &str,
) -> ReviewRouteCause {
    let mut cause = ReviewRouteCause::new(ReviewRouteKind::RoutingInfrastructure, stage, reason);
    if !diagnostic.is_empty() {
        let diagnostic = pg_worker_core::redact::redact(diagnostic);
        cause
            .reasons
            .push(json!({"diagnostic":diagnostic.chars().take(400).collect::<String>()}));
    }
    cause
}

impl Host {
    /// Preview eligible seats without reserving one, preserving structured refusal data.
    pub(super) fn review_preflight(
        &self,
        mut command: Command,
        clone: &Path,
        card: &Value,
        families: &[String],
    ) -> ReviewPreflight {
        let stage = ReviewRouteStage::RoutePreview;
        let defer = |reason, diagnostic: &str| {
            ReviewPreflight::Deferred(infrastructure(stage, reason, diagnostic))
        };
        command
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
            .current_dir(clone);
        let (exit, stdout, stderr) =
            match crate::adapter::run_command(command, Duration::from_secs(60)) {
                Ok(result) => result,
                Err(error) => {
                    return defer(
                        "route_preview_transport_failed",
                        &error.into_error_data().message,
                    )
                }
            };
        let plan = serde_json::from_slice::<Value>(&stdout);
        if let Ok(payload) = &plan {
            if let Some(cause) = refusal(payload, stage) {
                return ReviewPreflight::Deferred(cause);
            }
        }
        if exit != 0 {
            return defer(
                "route_preview_command_failed",
                &format!("exit {exit}: {stderr}"),
            );
        }
        let mut plan = match plan {
            Ok(plan) if plan["legs"].is_array() => plan,
            Ok(_) => {
                return defer(
                    "route_preview_invalid_output",
                    "route preview did not report legs",
                )
            }
            Err(error) => return defer("route_preview_invalid_output", &error.to_string()),
        };
        if let Err(error) = crate::lab::guard_route(&self.lab, Some(&self.repo), &mut plan) {
            let mut cause =
                ReviewRouteCause::new(ReviewRouteKind::Policy, stage, "lab_route_denied");
            cause
                .reasons
                .push(json!({"diagnostic":error.into_error_data().message}));
            return ReviewPreflight::Deferred(cause);
        }
        let legs = plan["legs"].as_array().expect("validated route legs");
        if !legs.is_empty() || plan["placement"]["overflow_remote"] == true {
            return ReviewPreflight::Ready;
        }
        let Some(skipped) = plan["skipped"]
            .as_array()
            .filter(|reasons| !reasons.is_empty())
        else {
            return defer(
                "route_preview_invalid_output",
                "empty route has no per-leg causes",
            );
        };
        let mut cause =
            ReviewRouteCause::new(ReviewRouteKind::Policy, stage, "no_eligible_review_route");
        if let Some(reset) = skipped.iter().find_map(quota_reset) {
            cause.kind = ReviewRouteKind::Quota;
            cause.reason = "review_quota_limited".into();
            cause.reset_at = Some(reset);
        }
        cause.reasons.clone_from(skipped);
        ReviewPreflight::Deferred(cause)
    }
}

/// Require both a planner limit reason and its structured reset evidence.
fn quota_reset(skip: &Value) -> Option<serde_json::Number> {
    let reason = skip["reason"].as_str()?;
    let limited = reason == "limited"
        || reason.starts_with("limited_until ")
        || reason.starts_with("quota_until ");
    let reset = skip["evidence"]["reset_at"].as_number()?;
    (limited && reset.as_f64().is_some_and(|epoch| epoch > 0.0)).then(|| reset.clone())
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
