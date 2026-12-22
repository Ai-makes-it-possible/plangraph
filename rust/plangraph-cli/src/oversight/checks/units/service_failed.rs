//! One alarm line per failed manifest unit, sent when it starts and daily while it lasts.
use super::{failed_in_scope, monitored, scope_label, Context, Observation, Scope, Severity};
use crate::oversight::finding::Signal;
use crate::oversight::probe::Probe;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

pub(in crate::oversight::checks) const ID: &str = "units.service-failed";
const DAY: i64 = 86_400;
/// No journal lookup of a manager starts after this much of that manager's own lookups; its two
/// commands take 8 s each at most.
const JOURNAL_LIMIT: Duration = Duration::from_secs(8);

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
    let failing: Vec<_> = units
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
    // A delivery is forgotten once its unit is seen recovered.
    reminded.retain(|name, _| {
        let unit = name.strip_prefix("unread/").unwrap_or(name);
        !problems.is_empty() || failing.iter().any(|(key, ..)| key == unit)
    });
    let causes = causes(ctx.probe, &failing);
    let mut signals = Vec::new();
    for (key, label, name, _) in &failing {
        let cause = causes.get(key);
        // A delivered cause keeps its daily rhythm; a line never given its cause has its own, so
        // that the cause still goes out once read.
        let cadence = match cause {
            None if !reminded.contains_key(key) => format!("unread/{key}"),
            _ => key.clone(),
        };
        let line = cause.map_or("journal not read", String::as_str);
        let mut signal = Signal::new(key, Severity::Urgent, &format!("{name} failed: {line}"));
        signal.remind = due(&mut reminded, &cadence, ctx.now);
        signal.evidence = json!({"unit": name, "scope": label});
        signals.push(signal);
    }
    Ok(Observation {
        blind: (!problems.is_empty()).then(|| problems.join("; ")),
        complete: problems.is_empty(),
        signals,
        data: json!(reminded),
    })
}

/// Read the causes of each manager's failed units beside the other's.
fn causes(probe: &dyn Probe, failing: &[(String, &str, &str, Scope)]) -> BTreeMap<String, String> {
    std::thread::scope(|threads| {
        let managers = [Scope::User, Scope::System].map(|manager| {
            threads.spawn(move || {
                let began = Instant::now();
                failing
                    .iter()
                    .filter(|(.., scope)| *scope == manager)
                    .take_while(|_| began.elapsed() < JOURNAL_LIMIT)
                    .filter_map(|(key, _, name, scope)| {
                        Some((key.clone(), last_error(probe, *scope, name)?))
                    })
                    .collect::<Vec<_>>()
            })
        });
        managers
            .into_iter()
            .flat_map(|manager| manager.join().unwrap_or_default())
            .collect()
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
