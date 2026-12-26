//! One alarm line per failed manifest unit, sent when it starts and daily while it lasts.
use super::{
    failed_in_scope, monitored, properties, result_cause, scope_label, Context, Observation, Scope,
    Severity,
};
use crate::oversight::finding::{Remind, Signal};
use crate::oversight::probe::Probe;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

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
        let said = cause.map_or("cause not read", |(summary, _, _)| summary.as_str());
        let mut signal = Signal::new(key, Severity::Urgent, &format!("{name} failed: {said}"));
        signal.remind = Some(if cause.is_some_and(|(_, full, _)| *full) {
            Remind::Full
        } else {
            Remind::Partial
        });
        signal.evidence = json!({"unit": name, "scope": label,
            "cause": cause.map(|(_, _, reason)| format!("{name}: {reason}")),
        });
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
fn causes(probe: &dyn Probe, failing: &[Failing<'_>]) -> BTreeMap<String, (String, bool, String)> {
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

/// Read the failed invocation's status and its own last journal error within one read budget.
fn last_result(probe: &dyn Probe, scope: Scope, unit: &str) -> Option<(String, bool, String)> {
    let end = Instant::now() + SHOW_LIMIT;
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
        "--property=InvocationID",
    ];
    let output = probe.run_within("systemctl", &args, SHOW_LIMIT).ok()?;
    let state = properties(&output.stdout)
        .ok()
        .filter(|_| output.code == Some(0))?;
    let field = |name| state.get(name).map(String::as_str);
    let code = field("ExecMainCode");
    let result = result_cause(field("Result"), code, field("ExecMainStatus"));
    let remaining = end.saturating_duration_since(Instant::now());
    let journal = match field("InvocationID") {
        Some("") => Some(None),
        None if field("Result") == Some("trigger-limit-hit") => Some(None),
        Some(id)
            if id.len() == 32
                && id.bytes().all(|byte| byte.is_ascii_hexdigit())
                && !remaining.is_zero() =>
        {
            last_error(probe, scope, unit, id, remaining)
        }
        _ => None,
    };
    let summary = match &journal {
        Some(Some(error)) => format!("{result}; {error}"),
        Some(None) => result.clone(),
        None => format!("{result}; journal not read"),
    };
    Some((summary, journal.is_some(), result))
}

/// Select the last error in a bounded journal tail belonging to exactly this unit invocation.
fn last_error(
    probe: &dyn Probe,
    scope: Scope,
    unit: &str,
    invocation: &str,
    limit: Duration,
) -> Option<Option<String>> {
    let end = Instant::now() + limit;
    if scope == Scope::System {
        let access = probe
            .run_within("journalctl", &super::journal_runs::SYSTEM_ACCESS, limit)
            .ok()?;
        if access.code != Some(0) || access.stdout.trim().is_empty() {
            return None;
        }
    }
    let (manager, field) = match scope {
        Scope::User => ("--user", "_SYSTEMD_USER_UNIT"),
        Scope::System => ("--system", "_SYSTEMD_UNIT"),
    };
    let invocation = format!("_SYSTEMD_INVOCATION_ID={invocation}");
    let program = unit.strip_suffix(".service").unwrap_or(unit);
    let program = format!("{}:", program.strip_prefix("pg-").unwrap_or(program));
    let unit = format!("{field}={unit}");
    let args = [
        manager,
        "--no-pager",
        "--quiet",
        "--output=json",
        "--all",
        "--output-fields=MESSAGE,PRIORITY",
        "--lines=64",
        &invocation,
        &unit,
    ];
    let remaining = end.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return None;
    }
    let output = probe.run_within("journalctl", &args, remaining).ok()?;
    if output.code != Some(0) {
        return None;
    }
    for row in output.stdout.lines().rev() {
        let Ok(row) = serde_json::from_str::<Value>(row) else {
            continue;
        };
        let Some(message) = row["MESSAGE"].as_str() else {
            continue;
        };
        let priority = row["PRIORITY"]
            .as_str()
            .and_then(|value| value.parse::<u8>().ok());
        if let Some(error) = message.lines().rev().find(|line| {
            let trimmed = line.trim_start();
            let lower = trimmed.to_ascii_lowercase();
            priority.is_some_and(|value| value <= 3)
                || trimmed.starts_with(&program)
                || super::journal_runs::own_report(trimmed).is_some()
                || ["fatal:", "panic:"]
                    .iter()
                    .any(|prefix| lower.starts_with(prefix))
        }) {
            let safe = pg_worker_core::redact::redact(error);
            return Some(Some(crate::oversight::finding::one_line(&safe, 120)));
        }
    }
    Some(None)
}

#[cfg(test)]
#[path = "service_failed_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "service_failed_cases_tests.rs"]
mod cases;
