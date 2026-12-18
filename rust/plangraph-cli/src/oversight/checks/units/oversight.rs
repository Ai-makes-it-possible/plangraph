//! Keeper oversight unit health, observed by the independent minutely watcher.
use super::{failed, late, show, Context, Observation, Scope, Severity, Unit};
use serde_json::Value;
use std::collections::BTreeMap;

/// Alert on the keeper's scheduled oversight unit without depending on its execution.
pub(in crate::oversight::checks) fn oversight_health(
    ctx: &Context<'_>,
) -> Result<Observation, String> {
    const TIMER: &str = "plangraph-oversight-check.timer";
    const SERVICE: &str = "plangraph-oversight-check.service";
    let timer = Unit {
        name: TIMER.into(),
        scope: Scope::User,
        period: ctx.config.timer_periods().get(TIMER).copied(),
        expected: true,
    };
    let service = Unit {
        name: SERVICE.into(),
        scope: Scope::User,
        period: None,
        expected: false,
    };
    let mut signals = late(
        ctx.check,
        ctx.host,
        &timer,
        &show(ctx.probe, &timer)?,
        ctx.now,
    )?;
    signals.extend(failed(
        ctx.check,
        ctx.host,
        &service,
        &show(ctx.probe, &service)?,
        &mut BTreeMap::new(),
    )?);
    for signal in &mut signals {
        signal.key = None;
        signal.severity = Severity::Urgent;
    }
    Ok(Observation {
        blind: None,
        signals,
        data: Value::Null,
        complete: true,
    })
}
