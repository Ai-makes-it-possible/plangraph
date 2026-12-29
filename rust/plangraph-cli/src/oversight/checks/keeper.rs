use super::{Context, Observation};
use crate::oversight::finding::{Severity, Signal};
use serde_json::{json, Value};

/// Check the keeper endpoint and preserve its failure streak.
pub(super) fn evaluate(ctx: &Context<'_>) -> Result<Observation, String> {
    let body = ctx.probe.http_get("v1/health", false);
    let response_succeeded = body.is_ok();
    let prior = ctx.prior.as_i64().unwrap_or_default();
    let (signals, failures) = health(
        body,
        prior,
        ctx.check.limit,
        crate::land::keeper_schema::compiled_version,
    )?;
    Ok(Observation {
        blind: None,
        complete: response_succeeded || !signals.is_empty(),
        signals,
        data: json!(failures),
    })
}

/// Check reachability and status, comparing an applied schema only when the keeper publishes one.
pub(super) fn health(
    body: Result<Vec<u8>, String>,
    prior: i64,
    limit: i64,
    expected: impl FnOnce() -> Result<u32, String>,
) -> Result<(Vec<Signal>, i64), String> {
    let finding = match body {
        Err(_) => {
            let streak = prior.saturating_add(1);
            let signals = if streak >= limit {
                let mut signal = Signal::new(
                    "unreachable",
                    Severity::Urgent,
                    "keeper health endpoint is unreachable",
                );
                signal.evidence = json!({"streak": streak});
                vec![signal]
            } else {
                vec![]
            };
            return Ok((signals, streak));
        }
        Ok(body) => match serde_json::from_slice::<Value>(&body) {
            Err(_) => Signal::new(
                "invalid-json",
                Severity::Urgent,
                "keeper health returned invalid JSON",
            ),
            Ok(body) if body["status"] != "ok" => Signal::new(
                "invalid-status",
                Severity::Urgent,
                "keeper health returned an unexpected status",
            ),
            Ok(body) => {
                let Some(version) = body.get("schema_version") else {
                    return Ok((Vec::new(), 0));
                };
                let actually = version
                    .as_u64()
                    .filter(|&version| version > 0)
                    .ok_or("keeper health omits its applied schema version")?;
                let expected = expected()?;
                let latest = if expected == crate::keeper_deployment_schema::VERSION {
                    crate::keeper_deployment_schema::LATEST
                } else {
                    expected
                };
                if (u64::from(expected)..=u64::from(latest)).contains(&actually) {
                    return Ok((Vec::new(), 0));
                }
                let mut signal = Signal::new(
                    "schema-mismatch",
                    Severity::Urgent,
                    "keeper health reports a schema version outside this CLI's supported range",
                );
                signal.evidence =
                    json!({"expected": expected, "latest": latest, "actual": actually});
                signal
            }
        },
    };
    Ok((vec![finding], 0))
}
