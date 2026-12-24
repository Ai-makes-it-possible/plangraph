//! One alarm line per failed manifest unit, sent when it starts and daily while it lasts.
use super::{
    failed_in_scope, monitored, properties, result_cause, scope_label, Context, Observation, Scope,
    Severity,
};
use crate::oversight::finding::{Remind, Signal};
use crate::oversight::probe::Probe;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::time::Duration;

pub(in crate::oversight::checks) const ID: &str = "units.service-failed";
/// The command that reads one unit's result ends within this.
const SHOW_LIMIT: Duration = Duration::from_secs(8);

/// A failed unit: its subject, manager name, unit name and manager.
type Failing<'a> = (String, &'static str, &'a str, Scope);

/// Report every unit of `deploy/manifest.toml` that systemd holds as failed on this host.
pub(in crate::oversight::checks) fn evaluate(ctx: &Context<'_>) -> Result<Observation, String> {
    // The inventories run beside each other, so that together they cost one command's limit.
    let (monitored, inventories) = std::thread::scope(|threads| {
        let reads = [Scope::User, Scope::System].map(|scope| {
            let probe = ctx.probe;
            (scope, threads.spawn(move || failed_in_scope(probe, scope)))
        });
        let monitored = monitored(ctx, &[".timer", ".service", ".socket"]);
        let panicked = |_| Err("inventory read panicked".to_owned());
        let inventories = reads.map(|(scope, read)| (scope, read.join().unwrap_or_else(panicked)));
        (monitored, inventories)
    });
    let (units, mut problems) = monitored?;
    let mut failed = BTreeMap::new();
    for (scope, names) in inventories {
        match names {
            Ok(names) => failed.extend(
                names
                    .into_iter()
                    .map(|name| ((scope_label(scope), name), scope)),
            ),
            Err(error) => problems.push(format!("{}: {error}", scope_label(scope))),
        }
    }
    let failing: Vec<Failing<'_>> = units
        .iter()
        .filter_map(|unit| {
            let label = scope_label(unit.scope);
            let scope = *failed.get(&(label, unit.name.clone()))?;
            Some((
                format!("{label}/{}", unit.name),
                label,
                unit.name.as_str(),
                scope,
            ))
        })
        .collect();
    let causes = causes(ctx.probe, &failing);
    let mut signals = Vec::new();
    for (key, label, name, _) in &failing {
        let cause = causes.get(key);
        let said = cause.map_or("cause not read", String::as_str);
        let mut signal = Signal::new(key, Severity::Urgent, &format!("{name} failed: {said}"));
        signal.remind = Some(cause.map_or(Remind::Partial, |_| Remind::Full));
        signal.evidence = json!({"unit": name, "scope": label});
        signals.push(signal);
    }
    Ok(Observation {
        blind: (!problems.is_empty()).then(|| problems.join("; ")),
        complete: problems.is_empty(),
        signals,
        data: Value::Null,
    })
}

/// Read the causes of the failed units beside each other, so that a slow one holds back no other.
fn causes(probe: &dyn Probe, failing: &[Failing<'_>]) -> BTreeMap<String, String> {
    std::thread::scope(|threads| {
        let reads: Vec<_> = failing
            .iter()
            .map(|(key, _, name, scope)| {
                threads.spawn(move || Some((key.clone(), last_result(probe, *scope, name)?)))
            })
            .collect();
        reads
            .into_iter()
            .filter_map(|read| read.join().ok().flatten())
            .collect()
    })
}

/// systemd's result and exit status of the failed unit; `None` when systemd did not answer.
fn last_result(probe: &dyn Probe, scope: Scope, unit: &str) -> Option<String> {
    let manager = match scope {
        Scope::User => "--user",
        Scope::System => "--system",
    };
    let args = [
        manager,
        "show",
        unit,
        "--property=Result",
        "--property=ExecMainCode",
        "--property=ExecMainStatus",
    ];
    let output = probe.run_within("systemctl", &args, SHOW_LIMIT).ok()?;
    let state = properties(&output.stdout)
        .ok()
        .filter(|_| output.code == Some(0))?;
    let field = |name| state.get(name).map(String::as_str);
    let code = field("ExecMainCode");
    Some(result_cause(field("Result"), code, field("ExecMainStatus")))
}

#[cfg(test)]
#[path = "service_failed_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "service_failed_cases_tests.rs"]
mod cases;
