//! Units, routes, the spawner and the feeder that fail every run for a day.
use super::run_failures::{reason, tracks};
use super::{units::journal_runs, Context, Observation, Severity, Signal};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

mod delivery;
pub(super) mod records;

pub(in crate::oversight) const ID: &str = "checks.always-failing";
const DAY: i64 = 86_400;
const MIN_RUNS: usize = 4;
/// The journal is read a quarter beyond the day, so that a failure which began a day ago can be
/// proven: a unit with four runs a day has one in those six hours.
pub(super) const LOOKBACK: i64 = DAY + DAY / 4;
/// The one name of the feeder's ticks, whether the journal or its event file tells of them.
const FEEDER: &str = "pg-feeder.service";
/// A journal run and an event this close together are one tick.
const SAME_TICK: i64 = 5;

/// One finished run of a unit, the spawner, a route or the feeder.
pub(super) struct Run {
    pub unit: String,
    /// The unit that already answers for this run when it fails as a whole.
    pub also: Option<String>,
    pub at: i64,
    /// The cause of a failed run; `None` for a successful one.
    pub failed: Option<String>,
    /// The normalized recorded reason. It may quote a child, so it only picks the owning item
    /// and is never stored or shown.
    declared: Option<String>,
}

impl Run {
    pub(super) fn new(unit: impl Into<String>, at: i64, failed: Option<&str>) -> Self {
        Self {
            unit: unit.into(),
            also: None,
            at,
            failed: failed.map(reason),
            declared: None,
        }
    }

    pub(super) fn declaring(mut self, recorded: Option<&str>) -> Self {
        self.declared = recorded.map(reason);
        self
    }

    #[cfg(test)]
    fn failed(unit: &str, at: i64, cause: &str) -> Self {
        Self::new(unit, at, Some(cause))
    }
}

/// An open group of one unit and cause, kept until a run of the unit succeeds.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub(super) struct Group {
    unit: String,
    cause: String,
    count: u64,
    since: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    item: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ended: Option<i64>,
}

type Groups = BTreeMap<String, Group>;

/// The Keeper reads and writes of this check. It has no way to define an item.
pub(super) trait Incidents {
    fn items(&mut self) -> Result<Vec<Value>, String>;
    fn incident(&mut self, key: &str, text: &str) -> Result<(), String>;
}

/// Causes that differ only in their numbers are one cause. A run records an exit code that
/// the attempts of its legs may lack, so its presence does not count either.
fn grouping(cause: &str) -> String {
    let cause = cause.split(", exit code ").next().unwrap_or(cause);
    cause
        .chars()
        .filter(|c| !c.is_ascii_digit())
        .collect::<String>()
}

fn subject(unit: &str, cause: &str) -> String {
    let hash = format!("{:x}", Sha256::digest(grouping(cause).as_bytes()));
    format!("{unit}:{}", &hash[..12])
}

/// End the groups whose unit succeeded and open one where every run of the last day failed.
pub(super) fn advance(
    mut groups: Groups,
    runs: &[Run],
    stopped: &BTreeSet<String>,
    now: i64,
) -> Groups {
    let mut units = BTreeMap::<&str, Vec<&Run>>::new();
    for run in runs {
        units.entry(&run.unit).or_default().push(run);
    }
    for rows in units.values_mut() {
        rows.sort_by_key(|run| run.at);
    }
    for group in groups.values_mut().filter(|group| group.ended.is_none()) {
        let Some(rows) = units.get(group.unit.as_str()) else {
            continue;
        };
        let success = rows
            .iter()
            .find(|run| run.failed.is_none() && run.at >= group.since);
        group.ended = success.map(|run| run.at);
        let key = grouping(&group.cause);
        let window = rows
            .iter()
            .filter(|run| run.at > now - DAY)
            .filter(|run| run.failed.as_deref().map(grouping).as_ref() == Some(&key))
            .count() as u64;
        if group.ended.is_none() && rows.iter().any(|run| run.at > now - DAY) {
            group.count = window;
        }
    }
    // Units first: a route is reported only where no unit that carries its runs is open.
    let mut order: Vec<_> = units.iter().collect();
    order.sort_by_key(|(_, rows)| rows.iter().any(|run| run.also.is_some()));
    for (unit, rows) in order {
        let window: Vec<_> = rows
            .iter()
            .filter(|run| run.at > now - DAY)
            .copied()
            .collect();
        let start = rows
            .iter()
            .rev()
            .take_while(|run| run.failed.is_some())
            .last();
        let Some(start) = start.filter(|start| start.at <= now - DAY) else {
            continue;
        };
        let all_failed = window.iter().all(|run| run.failed.is_some());
        if stopped.contains(*unit) || window.len() < MIN_RUNS || !all_failed {
            continue;
        }
        let mut causes = BTreeMap::<String, Vec<&Run>>::new();
        for run in &window {
            if let Some(cause) = run.failed.as_deref() {
                causes.entry(grouping(cause)).or_default().push(run);
            }
        }
        for (key, failed) in causes {
            let open = |name: &str| {
                groups.values().any(|group| {
                    group.unit == name && group.ended.is_none() && grouping(&group.cause) == key
                })
            };
            let carried = failed
                .iter()
                .all(|run| run.also.as_deref().is_some_and(open));
            let Some(cause) = failed.last().and_then(|run| run.failed.clone()) else {
                continue;
            };
            let subject = subject(unit, &cause);
            // An ended group under this subject still owes its note; the new one follows it.
            if open(unit) || carried || groups.contains_key(&subject) {
                continue;
            }
            groups.insert(
                subject,
                Group {
                    unit: (*unit).to_owned(),
                    cause,
                    count: failed.len() as u64,
                    since: start.at,
                    item: None,
                    ended: None,
                },
            );
        }
    }
    groups
}

fn signal(subject: &str, group: &Group, host: &str, owner: Option<&Option<String>>) -> Signal {
    let mut signal = Signal::new(
        subject,
        Severity::Warn,
        &format!(
            "{} on {host} failed every run for 24 h; {} runs with cause: {}",
            group.unit, group.count, group.cause
        ),
    );
    signal.window_count = Some(group.count);
    signal.evidence = json!({"host":host, "unit":group.unit, "cause":group.cause,
        "count":group.count, "since":group.since, "item":group.item});
    if let Some(owner) = owner {
        signal.evidence["current_item"] = json!(owner);
    }
    signal
}

/// Observe the records of the last 30 hours and tell the owning items what began and ended.
pub(super) fn evaluate_with(
    ctx: &Context<'_>,
    keeper: &mut dyn Incidents,
    units: journal_runs::Read,
) -> Result<Observation, String> {
    let prior = serde_json::from_value::<Option<Groups>>(ctx.prior.clone())
        .map_err(|_| "invalid always-failing state")?
        .unwrap_or_default();
    let mut runs = units.runs;
    let mut gaps = units.problems;
    // A source that was only partly read proves no unbroken failure, so it opens nothing.
    let mut muted = units.stopped;
    muted.extend(units.partial);
    let (spawned, gap, unread) = records::spawner(ctx);
    if unread {
        muted.extend(spawned.iter().map(|run| run.unit.clone()));
    }
    runs.extend(spawned);
    gaps.extend(gap);
    let (mut ticks, gap) = records::feeder(ctx);
    if gap.is_some() {
        muted.insert(FEEDER.to_owned());
    }
    gaps.extend(gap);
    ticks.retain(|tick| {
        !runs
            .iter()
            .any(|run| run.unit == tick.unit && (run.at - tick.at).abs() <= SAME_TICK)
    });
    runs.extend(ticks);
    let mut groups = advance(prior, &runs, &muted, ctx.now);
    // Only a read without gaps proves that no run of the last day is left to count.
    if gaps.is_empty() {
        for group in groups.values_mut().filter(|group| group.ended.is_none()) {
            let recent = |run: &Run| run.unit == group.unit && run.at > ctx.now - DAY;
            if !runs.iter().any(recent) {
                group.count = 0;
            }
        }
    }
    let succeeded = |unit: &str| {
        let latest = runs
            .iter()
            .filter(|run| run.unit == unit)
            .max_by_key(|run| run.at)?;
        latest.failed.is_none().then_some(latest.at)
    };
    let owners = match delivery::deliver(keeper, &mut groups, &runs, ctx.host, &succeeded) {
        Ok(delivered) => {
            gaps.extend(delivered.failures);
            delivered.active
        }
        Err(error) => {
            gaps.push(error);
            BTreeMap::new()
        }
    };
    Ok(Observation {
        signals: groups
            .iter()
            .filter(|(_, group)| group.ended.is_none())
            .map(|(subject, group)| signal(subject, group, ctx.host, owners.get(subject)))
            .collect(),
        data: serde_json::to_value(&groups).map_err(|e| e.to_string())?,
        // An open group stays in the state until a success, so a missing signal is proven.
        complete: true,
        blind: (!gaps.is_empty()).then(|| gaps.join(" | ")),
    })
}

/// Read the unit journals beside the records and deliver through the Keeper.
pub(super) fn evaluate(ctx: &Context<'_>) -> Result<Observation, String> {
    let units = journal_runs::read(ctx)?;
    evaluate_with(ctx, &mut delivery::Live(ctx.env), units)
}

#[cfg(test)]
#[path = "always_failing_tests.rs"]
mod tests;

#[cfg(test)]
mod runner_tests;
