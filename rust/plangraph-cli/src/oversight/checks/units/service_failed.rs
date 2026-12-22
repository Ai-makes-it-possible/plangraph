//! One alarm line per failed manifest unit, sent when it starts and daily while it lasts.
use super::{failed_in_scope, monitored, scope_label, Context, Observation, Scope, Severity};
use crate::oversight::finding::Signal;
use crate::oversight::probe::Probe;
use serde_json::{json, Value};
use std::collections::BTreeMap;

pub(in crate::oversight::checks) const ID: &str = "units.service-failed";
const DAY: i64 = 86_400;

/// Report every unit of `deploy/manifest.toml` that systemd holds as failed on this host.
pub(in crate::oversight::checks) fn evaluate(ctx: &Context<'_>) -> Result<Observation, String> {
    let (units, mut problems) = monitored(ctx)?;
    let mut failed = BTreeMap::new();
    for scope in [Scope::User, Scope::System] {
        match failed_in_scope(ctx.probe, scope) {
            Ok(names) => failed.extend(
                names
                    .into_iter()
                    .map(|name| ((scope_label(scope), name), scope)),
            ),
            Err(error) => problems.push(format!("{}: {error}", scope_label(scope))),
        }
    }
    let mut reminded: BTreeMap<String, i64> =
        serde_json::from_value::<Option<_>>(ctx.prior.clone())
            .map_err(|_| "invalid unit reminder state")?
            .unwrap_or_default();
    reminded.retain(|_, at| ctx.now.saturating_sub(*at) < DAY);
    let mut signals = Vec::new();
    for unit in &units {
        let label = scope_label(unit.scope);
        let Some(&scope) = failed.get(&(label, unit.name.clone())) else {
            continue;
        };
        let key = format!("{label}/{}", unit.name);
        let line = last_error(ctx.probe, scope, &unit.name);
        let mut signal = Signal::new(
            &key,
            Severity::Urgent,
            &format!("{} failed: {line}", unit.name),
        );
        signal.remind = !reminded.contains_key(&key);
        signal.evidence = json!({"unit": unit.name, "scope": label});
        reminded.entry(key).or_insert(ctx.now);
        signals.push(signal);
    }
    Ok(Observation {
        blind: (!problems.is_empty()).then(|| problems.join("; ")),
        complete: problems.is_empty(),
        signals,
        data: json!(reminded),
    })
}

/// The unit's own last journal line, or systemd's when the program wrote none.
fn last_error(probe: &dyn Probe, scope: Scope, unit: &str) -> String {
    let manager = match scope {
        Scope::User => "--user",
        Scope::System => "--system",
    };
    let output = probe.run(
        "journalctl",
        &[
            manager,
            "-u",
            unit,
            "-n",
            "30",
            "--output=json",
            "--output-fields=MESSAGE,SYSLOG_IDENTIFIER",
            "--no-pager",
        ],
    );
    let Ok(output) = output else {
        return "journal unreadable".into();
    };
    let rows: Vec<(bool, String)> = output
        .stdout
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter_map(|row| {
            let message = row["MESSAGE"].as_str()?.to_owned();
            Some((row["SYSLOG_IDENTIFIER"] != "systemd", message))
        })
        .collect();
    rows.iter()
        .rev()
        .find(|(own, _)| *own)
        .or(rows.last())
        .map_or_else(
            || "no journal line".into(),
            |(_, message)| pg_worker_core::redact::redact(message),
        )
}

#[cfg(test)]
#[path = "service_failed_tests.rs"]
mod tests;
