//! One alarm line per failed manifest unit, sent when it starts and daily while it lasts.
use super::{failed_in_scope, monitored, scope_label, Context, Observation, Scope, Severity};
use crate::oversight::finding::Signal;
use crate::oversight::probe::Probe;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

pub(in crate::oversight::checks) const ID: &str = "units.service-failed";
const DAY: i64 = 86_400;
/// The two commands that read one unit's cause end within this.
const JOURNAL_LIMIT: Duration = Duration::from_secs(8);

/// A failed unit: its subject, manager name, unit name and manager.
type Failing<'a> = (String, &'static str, &'a str, Scope);

/// When each unit's lines went out, kept as long as its finding.
#[derive(Default, Deserialize, Serialize)]
struct Reminders {
    sent: BTreeMap<String, i64>,
    /// Complete readings in a row without the unit.
    absent: BTreeMap<String, u32>,
}

impl Reminders {
    /// Forget a unit after as many complete readings without it as close its finding.
    fn pass(&mut self, failing: &[Failing<'_>], complete: bool, clear_after: u32) {
        let units: BTreeSet<String> = self
            .sent
            .keys()
            .map(|name| name.strip_prefix("unread/").unwrap_or(name).to_owned())
            .collect();
        for unit in units {
            if failing.iter().any(|(key, ..)| *key == unit) {
                self.absent.remove(&unit);
            } else if complete {
                let absent = self.absent.entry(unit.clone()).or_default();
                *absent = absent.saturating_add(1);
                if *absent >= clear_after {
                    self.absent.remove(&unit);
                    self.sent.remove(&format!("unread/{unit}"));
                    self.sent.remove(&unit);
                }
            }
        }
    }
}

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
    let mut reminded = serde_json::from_value::<Option<Reminders>>(ctx.prior.clone())
        .map_err(|_| "invalid unit reminder state")?
        .unwrap_or_default();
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
    reminded.pass(&failing, problems.is_empty(), ctx.check.clear_after);
    let causes = causes(ctx.probe, &failing);
    let mut signals = Vec::new();
    for (key, label, name, _) in &failing {
        let cause = causes.get(key);
        // A delivered cause keeps its daily rhythm; a line never given its cause has its own, so
        // that the cause still goes out once read.
        let cadence = match cause {
            None if !reminded.sent.contains_key(key) => format!("unread/{key}"),
            _ => key.clone(),
        };
        let line = cause.map_or("cause not read", String::as_str);
        let mut signal = Signal::new(key, Severity::Urgent, &format!("{name} failed: {line}"));
        signal.remind = due(&mut reminded.sent, &cadence, ctx.now);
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

/// Read the causes of the failed units beside each other, so that a slow one holds back no other.
fn causes(probe: &dyn Probe, failing: &[Failing<'_>]) -> BTreeMap<String, String> {
    std::thread::scope(|threads| {
        let reads: Vec<_> = failing
            .iter()
            .map(|(key, _, name, scope)| {
                threads.spawn(move || Some((key.clone(), last_error(probe, *scope, name)?)))
            })
            .collect();
        reads
            .into_iter()
            .filter_map(|read| read.join().ok().flatten())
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
    let began = Instant::now();
    let answer = |program, args: &[&str]| {
        let left = JOURNAL_LIMIT.checked_sub(began.elapsed())?;
        let output = probe.run_within(program, args, left).ok()?;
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
