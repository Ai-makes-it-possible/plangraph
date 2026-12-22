//! One alarm line per failed manifest unit, sent when it starts and daily while it lasts.
use super::{failed_in_scope, monitored, scope_label, Context, Observation, Scope, Severity};
use crate::oversight::finding::Signal;
use crate::oversight::probe::Probe;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

pub(in crate::oversight::checks) const ID: &str = "units.service-failed";
const DAY: i64 = 86_400;
/// No lookup starts after this: its two commands of 8 s each still end within the runner deadline.
const JOURNAL_BUDGET: Duration = Duration::from_secs(10);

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
    let started = Instant::now();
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
    let mut signals = Vec::new();
    for unit in &units {
        let label = scope_label(unit.scope);
        let Some(&scope) = failed.get(&(label, unit.name.clone())) else {
            continue;
        };
        let key = format!("{label}/{}", unit.name);
        let cause = (started.elapsed() < JOURNAL_BUDGET)
            .then(|| last_error(ctx.probe, scope, &unit.name))
            .flatten();
        // A line without its cause has its own daily cadence: the cause still goes out once read.
        let cadence = match cause {
            Some(_) => key.clone(),
            None => format!("unread/{key}"),
        };
        let line = cause.unwrap_or_else(|| "journal not read".into());
        let mut signal = Signal::new(
            &key,
            Severity::Urgent,
            &format!("{} failed: {line}", unit.name),
        );
        signal.remind = due(&mut reminded, &cadence, ctx.now);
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

/// The last line of the failed invocation, the program's own before systemd's; `None` when
/// systemd or the journal did not answer. Other invocations say nothing about this failure.
fn last_error(probe: &dyn Probe, scope: Scope, unit: &str) -> Option<String> {
    let manager = match scope {
        Scope::User => "--user",
        Scope::System => "--system",
    };
    let answer = |program, args: &[&str]| {
        let output = probe.run(program, args).ok()?;
        (output.code == Some(0)).then_some(output.stdout)
    };
    let show = [manager, "show", unit, "--property=InvocationID", "--value"];
    let id = answer("systemctl", &show)?.trim().to_owned();
    // Zeros stand for a unit that never ran.
    let ran = id.len() == 32
        && id.bytes().all(|b| b.is_ascii_hexdigit())
        && id.bytes().any(|b| b != b'0');
    if !ran {
        return Some("no invocation recorded".into());
    }
    let [own, system, user] = [
        "_SYSTEMD_INVOCATION_ID",
        "INVOCATION_ID",
        "USER_INVOCATION_ID",
    ]
    .map(|field| format!("{field}={id}"));
    let args = [
        manager,
        &own,
        "+",
        &system,
        "+",
        &user,
        "-n",
        "30",
        "--output=json",
        "--output-fields=MESSAGE,SYSLOG_IDENTIFIER",
        "--no-pager",
    ];
    let rows: Vec<(bool, String)> = answer("journalctl", &args)?
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter_map(|row| {
            let message = row["MESSAGE"].as_str()?.to_owned();
            Some((row["SYSLOG_IDENTIFIER"] != "systemd", message))
        })
        .collect();
    let line = rows.iter().rev().find(|(own, _)| *own).or(rows.last());
    Some(line.map_or_else(
        || "no journal line".into(),
        |(_, message)| pg_worker_core::redact::redact(message),
    ))
}

#[cfg(test)]
#[path = "service_failed_tests.rs"]
mod tests;
