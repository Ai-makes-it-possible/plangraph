//! Observe overdue retirements and operator orders that have yet to start.
use super::{Context, Observation};
use crate::keeper_events::Client;
use crate::oversight::finding::{Severity, Signal};
use chrono::{DateTime, Utc};
use pg_worker_core::retired::{self, Overdue};
use pg_worker_core::retired_orders::{self, Order};
use serde_json::{json, Value};
use std::{fs, path::Path};

pub(super) const ID: &str = "retirement.overdue";

/// Read tracked code and the keeper snapshot, then send distinct findings to attended-impl.
pub(super) fn evaluate(ctx: &Context<'_>) -> Result<Observation, String> {
    let repo = ctx
        .env
        .get("PG_ALPHA_REPO")
        .map_or(Path::new("."), Path::new);
    let time = DateTime::<Utc>::from_timestamp(ctx.now, 0).ok_or("invalid oversight clock")?;
    Ok(assemble(
        retired::overdue(repo, "HEAD", time.date_naive()),
        || ordered_work(ctx),
    ))
}

/// Combine the retirement count and independently issued operator orders.
fn assemble(
    retiring: Result<Vec<Overdue>, String>,
    ordered: impl FnOnce() -> Result<Vec<Signal>, String>,
) -> Observation {
    let mut errors = Vec::new();
    let mut signals: Vec<_> = match retiring {
        Ok(rows) => rows.into_iter().map(retired_signal).collect(),
        Err(error) => {
            errors.push(format!("retired source: {error}"));
            Vec::new()
        }
    };
    match ordered() {
        Ok(orders) => signals.extend(orders),
        Err(error) => errors.push(format!("operator orders: {error}")),
    }
    Observation {
        data: json!(signals.len()),
        signals,
        complete: errors.is_empty(),
        blind: (!errors.is_empty()).then(|| errors.join(". ")),
    }
}

/// Consult operator authority independently of the source-code retirement counts.
fn ordered_work(ctx: &Context<'_>) -> Result<Vec<Signal>, String> {
    use crate::decision_ledger::{self, Source};
    let directions = match decision_ledger::source(ctx.home, ctx.env)? {
        Source::Keeper => decision_ledger::read_document(ctx.home, ctx.env)?,
        Source::Log => {
            let path = ctx
                .env
                .get("PG_OVERSIGHT_DECISIONS_LOG")
                .ok_or("PG_OVERSIGHT_DECISIONS_LOG required")?;
            fs::read_to_string(path)
                .map_err(|error| format!("cannot read operator decision log: {}", error.kind()))?
        }
    };
    let snapshot: Value = Client::new(ctx.env)?.get("v1/snapshot?open=1&blocks=items,activity")?;
    Ok(retired_orders::unstarted(&snapshot, &directions, ctx.now)?
        .into_iter()
        .map(order_signal)
        .collect())
}

fn retired_signal(row: Overdue) -> Signal {
    let count: usize = row.paths.values().sum();
    let mut signal = Signal::new(
        &format!("retired:{}", row.name),
        Severity::Warn,
        &format!(
            "{} ({}) has {count} retired match(es) after seven days",
            row.name, row.decision
        ),
    );
    signal.evidence = json!({"decision": row.decision, "paths": row.paths, "count": count});
    signal
}

fn order_signal(order: Order) -> Signal {
    let mut signal = Signal::new(
        &format!("ordered:{}", order.key),
        Severity::Warn,
        &format!(
            "{} has no running work 48 hours after operator decision {}",
            order.key, order.decision
        ),
    );
    signal.evidence =
        json!({"item": order.key, "decision": order.decision, "ordered_at": order.ordered_at});
    signal
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A missing or broken retirement checkout leaves proven operator orders visible.
    #[test]
    fn review_followup_retirement_error_preserves_operator_orders() {
        let finding = Signal::new("ordered:fixture", Severity::Warn, "order has not started");
        let observed = assemble(Err("checkout unavailable".into()), || Ok(vec![finding]));
        assert_eq!(observed.signals.len(), 1);
        assert_eq!(observed.signals[0].subject, "ordered:fixture");
        assert!(!observed.complete);
        assert!(observed.blind.unwrap().contains("checkout unavailable"));
    }

    /// A local operator order cannot enter the result when Keeper supplies the decisions.
    #[test]
    fn keeper_orders_take_precedence_over_the_log_override() {
        use crate::{
            decision_ledger::tests::with_replies,
            oversight::{
                config::{Config, BUILTIN},
                probe_fake::FakeProbe,
            },
        };

        let root = tempfile::tempdir().unwrap();
        let log = root.path().join("decisions.md");
        let header = "| id | project | decision | by | why |\n|---|---|---|---|---|\n";
        fs::write(
            &log,
            format!("{header}| D-42 | demo | Old order. | operator | |\n"),
        )
        .unwrap();
        let config = Config::parse(BUILTIN).unwrap();
        let check = config.check.iter().find(|check| check.id == ID).unwrap();
        let ledger = format!("{header}| D-43 | demo | Current order. | operator | |\n");
        let item = |key, id| {
            json!({
                "key":key,"state":"ready","evidence":[{
                    "kind":"decision","verified":true,"ref":{"id":id},"at":"2026-01-01T00:00:00Z"
                }]
            })
        };
        with_replies(
            root.path(),
            &[
                (
                    "GET /v1/decision_document",
                    json!({
                        "source":"keeper","partial":false,"withheld":0,"document":ledger
                    }),
                ),
                (
                    "GET /v1/snapshot?open=1&blocks=items,activity",
                    json!({
                        "items":[item("demo:OLD", "D-42"), item("demo:CURRENT", "D-43")],"activity":[]
                    }),
                ),
            ],
            |env| {
                let mut env = env.clone();
                env.insert(
                    "PG_OVERSIGHT_DECISIONS_LOG".into(),
                    log.display().to_string(),
                );
                let orders = ordered_work(&Context {
                    check,
                    config: &config,
                    probe: &FakeProbe::default(),
                    env: &env,
                    home: root.path(),
                    host: "fixture",
                    roles: &Default::default(),
                    prior: Value::Null,
                    now: 1_767_484_800,
                    heartbeat_age: None,
                })
                .unwrap();
                assert_eq!(orders.len(), 1);
                assert_eq!(orders[0].subject, "ordered:demo:CURRENT");
            },
        );
    }
}
