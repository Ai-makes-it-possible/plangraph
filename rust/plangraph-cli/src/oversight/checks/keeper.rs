use super::{Context, Observation};
use crate::oversight::finding::{Severity, Signal};
use serde_json::{json, Value};

// Health publishes PostgreSQL's applied migration, so compare against that
// backend's migration ledger. SQLite's logical version uses separate numbering.
const POSTGRES_SCHEMA: &str = include_str!("../../../../../src/plangraph/keeper/schema_pg.py");

/// Read the last PostgreSQL migration from the compiled ledger.
pub(super) fn schema_version() -> Result<u64, String> {
    POSTGRES_SCHEMA
        .split_once("MIGRATIONS = (")
        .and_then(|(_, tail)| tail.split_once("\nLATEST = "))
        .and_then(|(ledger, _)| ledger.rsplit_once("Migration("))
        .and_then(|(_, last)| last.split_once(','))
        .and_then(|(version, _)| version.trim().parse().ok())
        .ok_or_else(|| "compiled keeper schema has no version".into())
}

/// Check the keeper endpoint and preserve its failure streak.
pub(super) fn evaluate(ctx: &Context<'_>) -> Result<Observation, String> {
    let body = ctx.probe.http_get("v1/health", false);
    let response_succeeded = body.is_ok();
    let prior = ctx.prior.as_i64().unwrap_or_default();
    let (signals, failures) = health(body, prior, ctx.check.limit, schema_version()?)?;
    Ok(Observation {
        blind: None,
        complete: response_succeeded || !signals.is_empty(),
        signals,
        data: json!(failures),
    })
}

/// Turn a keeper response or consecutive failures into a finding.
pub(super) fn health(
    body: Result<Vec<u8>, String>,
    prior: i64,
    limit: i64,
    expected: u64,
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
                let actually = body["schema_version"]
                    .as_u64()
                    .filter(|&version| version > 0)
                    .ok_or("keeper health omits its applied schema version")?;
                if actually == expected {
                    return Ok((Vec::new(), 0));
                }
                let mut signal = Signal::new(
                    "schema-mismatch",
                    Severity::Urgent,
                    "keeper health reports a schema version different from this CLI",
                );
                signal.evidence = json!({"expected": expected, "actual": actually});
                signal
            }
        },
    };
    Ok((vec![finding], 0))
}
