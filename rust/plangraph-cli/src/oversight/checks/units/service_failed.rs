//! One alarm line per failed manifest unit, sent when it starts and daily while it lasts.
use super::{failed_in_scope, monitored, scope_label, Context, Observation, Scope, Severity};
use crate::oversight::finding::Signal;
use crate::oversight::probe::Probe;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

pub(in crate::oversight::checks) const ID: &str = "units.service-failed";
const DAY: i64 = 86_400;
/// Time for journal lines, so that many failed units still report within the runner deadline.
const JOURNAL_BUDGET: Duration = Duration::from_secs(12);

/// Whether an open condition is due for its start or daily reminder; record it when it is.
pub(in crate::oversight::checks) fn due(
    reminded: &mut BTreeMap<String, i64>,
    key: &str,
    now: i64,
) -> bool {
    let due = reminded
        .get(key)
        .is_none_or(|at| now.saturating_sub(*at) >= DAY);
    if due {
        reminded.insert(key.to_owned(), now);
    }
    due
}

/// Report every unit of `deploy/manifest.toml` that systemd holds as failed on this host.
pub(in crate::oversight::checks) fn evaluate(ctx: &Context<'_>) -> Result<Observation, String> {
    let (units, mut problems) = monitored(ctx, &[".timer", ".service", ".socket"])?;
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
    let started = Instant::now();
    let mut signals = Vec::new();
    for unit in &units {
        let label = scope_label(unit.scope);
        let Some(&scope) = failed.get(&(label, unit.name.clone())) else {
            continue;
        };
        let key = format!("{label}/{}", unit.name);
        let line = if started.elapsed() < JOURNAL_BUDGET {
            last_error(ctx.probe, scope, &unit.name)
        } else {
            "journal not read in time".into()
        };
        let mut signal = Signal::new(
            &key,
            Severity::Urgent,
            &format!("{} failed: {line}", unit.name),
        );
        signal.remind = due(&mut reminded, &key, ctx.now);
        signal.evidence = json!({"unit": unit.name, "scope": label});
        signals.push(signal);
    }
    Ok(Observation {
        blind: (!problems.is_empty()).then(|| problems.join("; ")),
        complete: problems.is_empty(),
        signals,
        data: json!(reminded),
    })
}

/// The last line of the failed invocation, the program's own before systemd's. Earlier
/// invocations are excluded: their output says nothing about this failure.
fn last_error(probe: &dyn Probe, scope: Scope, unit: &str) -> String {
    let manager = match scope {
        Scope::User => "--user",
        Scope::System => "--system",
    };
    let show = [manager, "show", unit, "--property=InvocationID", "--value"];
    let invocation = probe
        .run("systemctl", &show)
        .ok()
        .filter(|output| output.code == Some(0))
        .map(|output| output.stdout.trim().to_owned())
        .filter(|id| id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()));
    let matches = invocation.as_ref().map(|id| {
        [
            "_SYSTEMD_INVOCATION_ID",
            "INVOCATION_ID",
            "USER_INVOCATION_ID",
        ]
        .map(|field| format!("{field}={id}"))
    });
    // Without an invocation only the newest line is known to belong to the failure.
    let mut args = vec![manager];
    match &matches {
        Some([own, system, user]) => args.extend([own, "+", system, "+", user, "-n", "30"]),
        None => args.extend(["-u", unit, "-n", "1"]),
    }
    args.extend([
        "--output=json",
        "--output-fields=MESSAGE,SYSLOG_IDENTIFIER",
        "--no-pager",
    ]);
    let Ok(output) = probe.run("journalctl", &args) else {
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
